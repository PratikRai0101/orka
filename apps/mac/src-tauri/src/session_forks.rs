use crate::{
    db::{self, Result},
    indexer,
};
use rusqlite::Connection;
use serde_json::{json, Value};

pub(crate) fn native_parent<'a>(tool: &str, id: &str, records: &'a [Value]) -> Option<&'a str> {
    let parent = match tool {
        "codex" => records.first()?["payload"]["forked_from_id"].as_str()?,
        "claude" => claude_parent(id, records)?,
        _ => return None,
    };
    (parent != id && uuid::Uuid::parse_str(parent).is_ok()).then_some(parent)
}

fn claude_parent<'a>(id: &str, records: &'a [Value]) -> Option<&'a str> {
    let own_records = records.iter().filter(|record| record["sessionId"] == id);
    let inherited_parent = own_records
        .clone()
        .filter(|record| record["type"] == "assistant")
        .map_while(|record| {
            record["forkedFrom"]["sessionId"]
                .as_str()
                .or_else(|| record["requestSessionId"].as_str())
                .filter(|origin| *origin != id)
        })
        .last();
    if inherited_parent.is_some() {
        return inherited_parent;
    }
    let mut parents = own_records.filter_map(|record| record["forkedFrom"]["sessionId"].as_str());
    let parent = parents.next()?;
    parents.all(|other| other == parent).then_some(parent)
}

pub fn info(db: &Connection, id: &str) -> Result<Value> {
    let local = db::get(db, &format!("sessionFork:{id}"))?;
    if !local.is_null() {
        return Ok(local);
    }
    let Ok(resource) = crate::governance::resource(db, id) else {
        return Ok(Value::Null);
    };
    let Some(path) = resource["logicalPath"].as_str() else {
        return Ok(Value::Null);
    };
    let parts: Vec<_> = path.split('/').collect();
    if resource["kind"] != "session"
        || parts.len() != 5
        || parts[0] != resource["source"].as_str().unwrap_or("")
        || parts[1] != "forks"
        || uuid::Uuid::parse_str(parts[2]).is_err()
        || uuid::Uuid::parse_str(parts[4]).is_err()
        || !["desktop", "terminal", "warp", "iterm2"].contains(&parts[3])
    {
        return Ok(Value::Null);
    }
    let binding = indexer::binding(db, id)?;
    Ok(
        json!({"parentId":parts[2],"nativeId":binding["nativeId"],"projectId":resource["projectId"],"destination":parts[3],"createdAt":resource["updatedAt"]}),
    )
}

pub fn annotate(db: &Connection, resources: &mut [Value]) -> Result<()> {
    recover_legacy(db, resources)?;
    let projects: std::collections::BTreeSet<_> = resources
        .iter()
        .filter(|resource| resource["kind"] == "session")
        .filter_map(|resource| resource["projectId"].as_str())
        .collect();
    let projects = json!(projects).to_string();
    let mut children = None;
    for resource in resources.iter_mut().filter(|r| r["kind"] == "session") {
        let fork = info(
            db,
            resource["resourceId"].as_str().ok_or("Missing session")?,
        )?;
        if !fork.is_null() {
            resource["fork"] = fork;
            continue;
        }
        let child_id = match resumable_itself(db, resource)? {
            Some(child) => Some(child["resourceId"].clone()),
            None => {
                let query = ChildQuery::of(db, resource)?;
                if query.matches_like_literally() {
                    if children.is_none() {
                        children = Some(ForkChildren::load(db, &query.user, &projects)?);
                    }
                    children
                        .as_ref()
                        .and_then(|all| all.newest(&query))
                        .cloned()
                } else {
                    query.run(db)?.map(|child| child["resourceId"].clone())
                }
            }
        };
        if let Some(child_id) = child_id {
            resource["localForkId"] = child_id;
        }
    }
    Ok(())
}

const CHILD_ORDER: &str = "coalesce(json_extract(meta.value,'$.createdAt'),json_extract(resources.value,'$.updatedAt')) DESC, resources.id DESC";
const CHILD_FROM: &str = "FROM resources LEFT JOIN meta ON meta.key='sessionFork:'||resources.id LEFT JOIN bindings ON bindings.id=resources.id";
const CHILD_LOCAL: &str = "(meta.value IS NOT NULL OR json_extract(bindings.value,'$.nativeId') IS NOT NULL) AND json_extract(resources.value,'$.owner')=?1 AND json_extract(resources.value,'$.deleted')=0";

struct ChildQuery<'a> {
    project: &'a str,
    id: &'a str,
    source: &'a str,
    source_id: &'a str,
    user: String,
}

impl<'a> ChildQuery<'a> {
    fn of(db: &Connection, resource: &'a Value) -> Result<Self> {
        let id = resource["resourceId"].as_str().ok_or("Missing session")?;
        let project = resource["projectId"].as_str().ok_or("Missing project")?;
        let source = resource["source"].as_str().ok_or("Missing tool")?;
        let user = db::get(db, "user")?
            .as_str()
            .ok_or("Sign in first")?
            .to_owned();
        let source_id = resource["sourceId"].as_str().unwrap_or("");
        Ok(Self {
            project,
            id,
            source,
            source_id,
            user,
        })
    }

    // LIKE folds ASCII case and treats `%` and `_` as wildcards; the batch only copies the case folding.
    fn matches_like_literally(&self) -> bool {
        ![self.id, self.source]
            .iter()
            .any(|part| part.contains(['%', '_', '/']))
    }

    fn run(&self, db: &Connection) -> Result<Option<Value>> {
        let pattern = format!("{}/forks/{}/%", self.source, self.id);
        let children = db::rows(
            db,
            &format!("SELECT resources.value {CHILD_FROM} WHERE resources.project=?2 AND (json_extract(meta.value,'$.parentId')=?3 OR json_extract(resources.value,'$.logicalPath') LIKE ?4) AND {CHILD_LOCAL} AND json_extract(resources.value,'$.source')=?5 AND coalesce(json_extract(resources.value,'$.sourceId'),'')=?6 ORDER BY {CHILD_ORDER} LIMIT 1"),
            &[&self.user, &self.project, &self.id, &pattern, &self.source, &self.source_id],
        )?;
        Ok(children.into_iter().next())
    }
}

type ChildKey = (String, String, String, String);

struct ForkChildren {
    ids: Vec<Value>,
    by_record: std::collections::HashMap<ChildKey, usize>,
    by_path: std::collections::HashMap<ChildKey, usize>,
}

impl ForkChildren {
    fn load(db: &Connection, user: &str, projects: &str) -> Result<Self> {
        let rows = db::rows(
            db,
            &format!(
                "SELECT json_object(
                'id',json_extract(resources.value,'$.resourceId'),
                'project',resources.project,
                'parent',json_extract(meta.value,'$.parentId'),
                'source',json_extract(resources.value,'$.source'),
                'sourceId',coalesce(json_extract(resources.value,'$.sourceId'),''),
                'path',json_extract(resources.value,'$.logicalPath'))
                {CHILD_FROM} WHERE resources.project IN (SELECT value FROM json_each(?2))
                AND {CHILD_LOCAL} ORDER BY {CHILD_ORDER}"
            ),
            &[&user, &projects],
        )?;
        let mut children = Self {
            ids: Vec::new(),
            by_record: Default::default(),
            by_path: Default::default(),
        };
        for row in rows {
            let (Some(project), Some(source), Some(source_id)) = (
                row["project"].as_str(),
                row["source"].as_str(),
                row["sourceId"].as_str(),
            ) else {
                continue;
            };
            let record = row["parent"].as_str();
            let path = path_parent(row["path"].as_str(), source);
            if record.is_none() && path.is_none() {
                continue;
            }
            let index = children.ids.len();
            let key = |parent: String| {
                (
                    project.to_owned(),
                    source.to_owned(),
                    source_id.to_owned(),
                    parent,
                )
            };
            if let Some(parent) = record {
                children
                    .by_record
                    .entry(key(parent.to_owned()))
                    .or_insert(index);
            }
            if let Some(parent) = path {
                children.by_path.entry(key(parent)).or_insert(index);
            }
            children.ids.push(row["id"].clone());
        }
        Ok(children)
    }

    fn newest(&self, query: &ChildQuery) -> Option<&Value> {
        let key = |parent: String| {
            (
                query.project.to_owned(),
                query.source.to_owned(),
                query.source_id.to_owned(),
                parent,
            )
        };
        let record = self.by_record.get(&key(query.id.to_owned()));
        let path = self.by_path.get(&key(query.id.to_ascii_lowercase()));
        record
            .into_iter()
            .chain(path)
            .min()
            .map(|&index| &self.ids[index])
    }
}

fn path_parent(path: Option<&str>, source: &str) -> Option<String> {
    let path = path?.to_ascii_lowercase();
    let rest = path.strip_prefix(&format!("{}/forks/", source.to_ascii_lowercase()))?;
    let (parent, _) = rest.split_once('/')?;
    Some(parent.to_owned())
}

fn recover_legacy(db: &Connection, resources: &[Value]) -> Result<()> {
    let receipts = db::rows(db, "SELECT json_object('key',key,'receipt',json(value)) FROM meta WHERE key LIKE 'codexImport:%' OR key LIKE 'claudeImport:%'", &[])?;
    if receipts.is_empty() {
        return Ok(());
    }
    let bindings = db::rows(db, "SELECT value FROM bindings", &[])?;
    let user = db::get(db, "user")?;
    for entry in receipts {
        let parts: Vec<_> = entry["key"].as_str().unwrap_or("").split(':').collect();
        if parts.len() != 5
            || resources.iter().any(|r| r["resourceId"] == parts[2])
            || bindings.iter().any(|b| b["base"]["resourceId"] == parts[2])
        {
            continue;
        }
        let tool = if parts[0] == "codexImport" {
            "codex"
        } else {
            "claude"
        };
        let native_id = if tool == "codex" {
            &entry["receipt"]["child"]["id"]
        } else {
            &entry["receipt"]["id"]
        };
        if !native_id.is_string() {
            continue;
        }
        let Some(binding) = bindings.iter().find(|b| {
            b["nativeId"] == *native_id
                && b["base"]["projectId"] == parts[1]
                && b["base"]["source"] == tool
        }) else {
            continue;
        };
        let Some(child) = resources.iter().find(|r| {
            r["resourceId"] == binding["base"]["resourceId"]
                && r["owner"] == user
                && r["deleted"] != true
        }) else {
            continue;
        };
        let id = child["resourceId"].as_str().ok_or("Missing fork")?;
        if !info(db, id)?.is_null() {
            continue;
        }
        let parents: Vec<_> = resources
            .iter()
            .filter(|r| {
                r["resourceId"] != id
                    && r["kind"] == "session"
                    && r["projectId"] == parts[1]
                    && r["source"] == tool
                    && r["sourceId"] == child["sourceId"]
                    && r["deleted"] != true
                    && r["revision"].as_u64().map(|rev| rev.to_string()).as_deref()
                        == Some(parts[3])
                    && db::digest(r["files"].to_string().as_bytes()) == parts[4]
            })
            .collect();
        if parents.len() != 1 {
            continue;
        }
        let parent = parents[0];
        let desktop = crate::history::resource_records(parent).map_or(true, |records| {
            crate::session_launcher::original_desktop(
                crate::session_launcher::Tool::parse(tool).expect("known provider"),
                &records,
            )
        });
        let recovered = json!({"parentId":parent["resourceId"],"projectId":parent["projectId"],"nativeId":native_id,"destination":if desktop { "desktop" } else { "terminal" },"createdAt":child["updatedAt"]});
        // A concurrent fork can record its metadata after the lookup above.
        db.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE meta.value='null'",
            [&format!("sessionFork:{id}"), &recovered.to_string()],
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

pub fn record(
    db: &Connection,
    source: &Value,
    binding: &Value,
    destination: &str,
) -> Result<Value> {
    let native_id = binding["nativeId"]
        .as_str()
        .ok_or("Missing native fork ID")?;
    let project = source["projectId"].as_str().ok_or("Missing project")?;
    let mut resource = binding["base"].clone();
    let id = resource["resourceId"]
        .as_str()
        .ok_or("Missing fork identity")?
        .to_owned();
    if resource["resourceId"] == source["resourceId"] {
        return Err("A fork must have its own resource identity".into());
    }
    for key in ["access", "fork", "nativeSession"] {
        resource.as_object_mut().ok_or("Invalid fork")?.remove(key);
    }
    resource["logicalPath"] = json!(format!(
        "{}/forks/{}/{destination}/{native_id}",
        source["source"].as_str().ok_or("Missing tool")?,
        source["resourceId"].as_str().ok_or("Missing parent")?
    ));
    resource["revision"] = json!(0);
    resource["owner"] = db::get(db, "user")?;
    resource["updatedBy"] = resource["owner"].clone();
    resource["updatedAt"] = json!(db::now());
    resource["hash"] = json!(indexer::manifest_hash(&resource["files"]));
    let tx = if source["source"] == "pi" {
        rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
    } else {
        db.unchecked_transaction()
    }
    .map_err(|e| e.to_string())?;
    let mut saved_binding = binding.clone();
    saved_binding["base"] = resource.clone();
    if source["source"] == "pi" {
        let parent_id = source["resourceId"].as_str().ok_or("Missing parent")?;
        let current = crate::local_resources::resource(&tx, parent_id)?;
        if current["deleted"] == true
            || current["revision"] != source["revision"]
            || current["files"] != source["files"]
            || current["projectId"] != source["projectId"]
        {
            return Err("The Pi session changed or is no longer accessible.".into());
        }
        let parent = indexer::binding(&tx, parent_id)?;
        let origin = if crate::pi_sessions::is_private_copy(&parent) {
            parent["piCopyOrigin"].clone()
        } else if source["revision"].as_u64().is_some_and(|rev| rev > 0)
            || source["sharedRevision"].as_u64().is_some_and(|rev| rev > 0)
        {
            json!(parent_id)
        } else if current["local"] == true {
            Value::Null
        } else {
            return Err("The Pi session no longer has a local or shared origin.".into());
        };
        if let Some(id) = origin.as_str() {
            let shared = crate::governance::resource(&tx, id)?;
            if shared["deleted"] == true
                || shared["projectId"] != project
                || shared["source"] != "pi"
            {
                return Err("The shared Pi session is no longer accessible.".into());
            }
        }
        saved_binding["piCopyOrigin"] = origin;
    } else {
        saved_binding["base"]["files"] = json!([]);
    }
    let fork = json!({"parentId":source["resourceId"],"nativeId":native_id,"projectId":project,"destination":destination,"createdAt":resource["updatedAt"]});
    db::upsert(&tx, "resources", &id, project, &resource)?;
    db::upsert(&tx, "bindings", &id, project, &saved_binding)?;
    db::set(&tx, &format!("sessionFork:{id}"), &fork)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(resource)
}

pub fn resumable(db: &Connection, resource: &Value) -> Result<Option<Value>> {
    if let Some(itself) = resumable_itself(db, resource)? {
        return Ok(Some(itself));
    }
    ChildQuery::of(db, resource)?.run(db)
}

fn resumable_itself(db: &Connection, resource: &Value) -> Result<Option<Value>> {
    if resource["nativeId"].is_string() {
        match crate::local_resources::native_binding(db, resource) {
            Ok(Some(_)) => return Ok(Some(resource.clone())),
            Err(_) if resource["source"] == "pi" => return Ok(Some(resource.clone())),
            Err(error) => return Err(error),
            Ok(None) => (),
        }
    }
    let id = resource["resourceId"].as_str().ok_or("Missing session")?;
    let fork = info(db, id)?;
    if !fork.is_null()
        && resource["owner"] == db::get(db, "user")?
        && (!db::get(db, &format!("sessionFork:{id}"))?.is_null() || binding(db, resource).is_ok())
    {
        return Ok(Some(resource.clone()));
    }
    Ok(None)
}

fn has_native_file(binding: &Value) -> bool {
    binding["paths"].as_array().is_some_and(|paths| {
        paths.iter().any(|path| {
            path.as_str()
                .is_some_and(|p| std::path::Path::new(p).is_file())
        })
    })
}

pub fn binding(db: &Connection, resource: &Value) -> Result<Value> {
    if resource["nativeId"].is_string() {
        if let Some(binding) = crate::local_resources::native_binding(db, resource)? {
            return Ok(binding);
        }
    }
    let id = resource["resourceId"].as_str().ok_or("Missing session")?;
    let mut binding = indexer::binding(db, id)?;
    let native_id = binding["nativeId"].as_str().ok_or(
        "This fork has no native session on this Mac. Choose Fork and open to create another copy.",
    )?.to_owned();
    if resource["source"] == "opencode" {
        if !crate::session_translation::opencode_session_id(&native_id) {
            return Err("Invalid native fork ID".into());
        }
    } else {
        uuid::Uuid::parse_str(&native_id).map_err(|_| "Invalid native fork ID")?;
    }
    if info(db, id)?["nativeId"] != native_id {
        return Err("The fork's native identity changed. Open the session again.".into());
    }
    if resource["source"] == "codex" && !has_native_file(&binding) {
        let fallback = crate::native::codex_home()?
            .join("sessions")
            .join(format!("{native_id}.jsonl"));
        let path = crate::history::current_path(&fallback, &native_id)?;
        if path.is_file() {
            binding["paths"] = json!([path]);
        }
    }
    let paths = binding["paths"]
        .as_array()
        .ok_or("Native fork files unavailable. Choose Fork and open to create another copy.")?;
    if !has_native_file(&binding) {
        return Err(
            "Native fork files unavailable. Choose Fork and open to create another copy.".into(),
        );
    }
    let home = if resource["source"] == "codex" {
        crate::native::codex_home()?
    } else if resource["source"] == "pi" {
        crate::pi_sessions::copy_directory()?
    } else if resource["source"] == "opencode" {
        crate::opencode_sessions::directory()?
    } else {
        crate::native::claude_home()?
    };
    let home = home.canonicalize().map_err(|_| {
        "This fork uses a different native home. Choose Fork and open to create another copy."
    })?;
    if !paths
        .iter()
        .filter_map(Value::as_str)
        .any(|path| std::fs::canonicalize(path).is_ok_and(|path| path.starts_with(&home)))
    {
        return Err(
            "This fork uses a different native home. Choose Fork and open to create another copy."
                .into(),
        );
    }
    Ok(binding)
}

pub fn current_resource(db: &Connection, resource: &Value) -> Result<Value> {
    reading_resource(db, resource)?.persist()
}

pub(crate) fn reading_resource(
    db: &Connection,
    resource: &Value,
) -> Result<crate::history::SessionRead> {
    use crate::history::{SessionContent, SessionRead};
    if resource["nativeSession"] == true {
        if resource["oversizedLocalSession"].is_object() {
            return Err(crate::history::SESSION_SIZE_ERROR.into());
        }
        return match crate::local_resources::reading_session(db, resource) {
            Ok(snapshot) => Ok(SessionRead::from_snapshot(resource.clone(), snapshot)),
            Err(crate::history::SessionReadError::Unavailable(ref error))
                if error != crate::history::SESSION_SIZE_ERROR
                    && resource["files"].as_array().is_some_and(|files| {
                        !files.is_empty()
                            && db::BlobStore::current().is_ok_and(|blobs| blobs.all_present(files))
                    }) =>
            {
                Ok(SessionRead::stored(resource.clone()))
            }
            Err(error) => Err(error.into()),
        };
    }
    if resource["kind"] != "session"
        || info(
            db,
            resource["resourceId"].as_str().ok_or("Missing session")?,
        )?
        .is_null()
    {
        return Ok(SessionRead::stored(resource.clone()));
    }
    let mut binding = indexer::binding(
        db,
        resource["resourceId"].as_str().ok_or("Missing session")?,
    )?;
    if crate::pi_sessions::is_private_copy(&binding) {
        let bytes = crate::pi_sessions::copy_snapshot_bytes(&binding, resource, &db::blob_read)?;
        return Ok(SessionRead::live(
            resource.clone(),
            SessionContent::single(bytes),
        ));
    }
    if resource["source"] == "codex" && !has_native_file(&binding) {
        if let Ok(resolved) = self::binding(db, resource) {
            binding = resolved;
        }
    }
    let path = binding["paths"]
        .as_array()
        .and_then(|paths| paths.last())
        .and_then(Value::as_str);
    let tool = resource["source"].as_str().ok_or("Missing tool")?;
    // Read through the resolved path, and only while it stays in the tool's
    // native home: a replaced parent directory must not redirect the read.
    let Some(path) = path
        .filter(|path| std::path::Path::new(path).is_file())
        .and_then(|path| contained_native_path(tool, std::path::Path::new(path)))
    else {
        // Explicit recovery forks can still use cached history.
        return Ok(SessionRead::stored(resource.clone()));
    };
    let project =
        crate::governance::project(db, resource["projectId"].as_str().ok_or("Missing project")?)?;
    let source = crate::sources::for_resource(&project, resource);
    let root = source
        .as_ref()
        .and_then(|s| s["path"].as_str())
        .map(std::path::Path::new);
    let Ok(content) = crate::history::session_content(tool, &path, root) else {
        return Ok(SessionRead::stored(resource.clone()));
    };
    // A path inside the home can still be replaced by another session's
    // transcript; read live only when it is still this fork.
    let expected = binding["nativeId"].as_str().filter(|id| !id.is_empty());
    if expected.is_some_and(|id| live_identity(tool, &content).as_deref() != Some(id)) {
        return Ok(SessionRead::stored(resource.clone()));
    }
    Ok(SessionRead::live(resource.clone(), content))
}

/// The native session ID of a live read's own transcript, not its ancestors'.
fn live_identity(tool: &str, content: &crate::history::SessionContent) -> Option<String> {
    let file = content
        .manifest()
        .into_iter()
        .find(|file| file["path"] == "session.jsonl")?;
    let bytes = content.read(file["hash"].as_str()?).ok()?;
    let records = crate::native::complete_records(&bytes).ok()?;
    crate::history::session_identity(tool, &records)
        .ok()
        .map(str::to_owned)
}

/// The canonical form of a fork's native file when it resolves inside the
/// tool's own native session home.
fn contained_native_path(tool: &str, path: &std::path::Path) -> Option<std::path::PathBuf> {
    let homes = match tool {
        "codex" => vec![crate::native::codex_home().ok()?],
        "claude" => vec![crate::native::claude_home().ok()?],
        "pi" => vec![
            crate::pi_sessions::directory().ok()?,
            crate::pi_sessions::copy_directory().ok()?,
        ],
        _ => return None,
    };
    let path = path.canonicalize().ok()?;
    homes
        .iter()
        .filter_map(|home| home.canonicalize().ok())
        .any(|home| path.starts_with(home))
        .then_some(path)
}

pub fn handoff(
    db: &Connection,
    resource: &Value,
    tool: &str,
    destination: &str,
    path: &std::path::Path,
    context_sources: &[Value],
) -> Result<()> {
    db::set(
        db,
        &format!(
            "sessionForkHandoff:{}",
            db::digest(path.to_string_lossy().as_bytes())
        ),
        &json!({"projectId":resource["projectId"],"sourceId":resource["sourceId"],"parentId":resource["resourceId"],"tool":tool,"destination":destination,"path":path,"contextSources":context_sources}),
    )
}

fn mentions(value: &Value, path: &str) -> bool {
    match value {
        Value::String(text) => text.contains(path),
        Value::Array(values) => values.iter().any(|v| mentions(v, path)),
        Value::Object(values) => values.values().any(|v| mentions(v, path)),
        _ => false,
    }
}

fn scoped_handoffs(db: &Connection, project: &Value) -> Result<Vec<Value>> {
    db::rows(
        db,
        "SELECT value FROM meta WHERE key LIKE 'sessionForkHandoff:%' AND json_extract(value,'$.projectId')=? AND json_extract(value,'$.sourceId') IS ?",
        &[&project["id"].as_str(), &project["sourceId"].as_str()],
    )
}

/// Handoffs in this project that could start a session of `tool`.
fn handoffs(db: &Connection, project: &Value, tool: &str) -> Result<Vec<Value>> {
    let mut handoffs = scoped_handoffs(db, project)?;
    handoffs.retain(|handoff| handoff["tool"] == tool);
    Ok(handoffs)
}

/// Whether a handoff in this project could have started a session of `tool`.
pub fn handoffs_into(db: &Connection, project: &Value, tool: &str) -> Result<bool> {
    Ok(!handoffs(db, project, tool)?.is_empty())
}

pub fn handoff_origin(
    db: &Connection,
    project: &Value,
    tool: &str,
    records: &[Value],
) -> Result<Option<Value>> {
    Ok(handoffs(db, project, tool)?.into_iter().find(|handoff| {
        handoff["path"]
            .as_str()
            .is_some_and(|path| records.iter().any(|record| mentions(record, path)))
    }))
}

/// Recover the original access references from the exact records being
/// shared. This also covers native tools that Orka only scans for its local
/// catalog, without relying on a provider's native ID or an automatic sync.
pub(crate) fn inherit_handoff_sources(
    db: &Connection,
    project: &Value,
    resource: &mut Value,
    records: &[Value],
) -> Result<()> {
    let mut sources = resource["contextSources"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    for handoff in scoped_handoffs(db, project)? {
        let path = handoff["path"].as_str().ok_or("Invalid handoff path")?;
        let redacted = crate::session_redaction::SessionRedactor::text(path);
        if !records.iter().any(|record| {
            mentions(record, path) || (redacted != path && mentions(record, &redacted))
        }) {
            continue;
        }
        let inherited = match handoff["contextSources"].as_array() {
            Some(sources) => sources.clone(),
            _ => {
                // Older receipts kept the references in the revocation record.
                let parent = handoff["parentId"]
                    .as_str()
                    .ok_or("Missing handoff source")?;
                let tracked = db::get(
                    db,
                    &format!(
                        "handoff:{project_id}:{parent}:{}",
                        db::digest(path.as_bytes())
                    ),
                )?;
                let mut sources = tracked["sources"]
                    .as_array()
                    .cloned()
                    .unwrap_or_else(|| vec![json!(parent)]);
                if crate::native::unpublished_native_session(&tracked["resource"]) {
                    sources.retain(|source| source != parent);
                }
                sources
            }
        };
        for source in inherited {
            if source != resource["resourceId"] && !sources.contains(&source) {
                sources.push(source);
            }
        }
    }
    resource["contextSources"] = json!(sources);
    Ok(())
}
