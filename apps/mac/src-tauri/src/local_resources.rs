use crate::{
    context_sharing,
    db::{self, Result},
    governance, history, indexer, native, projects, sources, worktrees,
};
use history::SessionReadError;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek},
    path::{Path, PathBuf},
};
use uuid::Uuid;

fn shared(db: &Connection, id: &str) -> Result<Option<Value>> {
    Ok(
        db::rows(db, "SELECT value FROM resources WHERE id=?", &[&id])?
            .into_iter()
            .next(),
    )
}

fn origin_key(
    project: &Value,
    kind: &str,
    provider: &str,
    logical: &str,
    native_id: Option<&str>,
) -> Result<String> {
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let identity = json!({"sourceId":project["sourceId"],"kind":kind,"provider":provider,"nativeId":native_id,"logicalPath":if native_id.is_some(){None}else{Some(logical)}});
    Ok(format!(
        "localResourceOrigin:{project_id}:{}",
        db::digest(identity.to_string().as_bytes())
    ))
}

pub fn origin(
    db: &Connection,
    project: &Value,
    kind: &str,
    provider: &str,
    logical: &str,
    native_id: Option<&str>,
) -> Result<Value> {
    db::get(
        db,
        &origin_key(project, kind, provider, logical, native_id)?,
    )
}

pub fn remember_origin(
    db: &Connection,
    project: &Value,
    resource: &Value,
    binding: &Value,
) -> Result<()> {
    if !matches!(
        resource["kind"].as_str(),
        Some("memory" | "session" | "plan")
    ) || !resource["owner"].is_string()
    {
        return Ok(());
    }
    let id = resource["resourceId"].as_str().ok_or("Missing resource")?;
    let mut scope = project.clone();
    scope["sourceId"] = resource["sourceId"].clone();
    if let Some(source) = sources::for_resource(project, resource) {
        scope = source;
    }
    let key = origin_key(
        &scope,
        resource["kind"].as_str().ok_or("Missing category")?,
        resource["source"].as_str().ok_or("Missing provider")?,
        resource["logicalPath"]
            .as_str()
            .ok_or("Missing resource path")?,
        binding["nativeId"].as_str(),
    )?;
    db::set(
        db,
        &key,
        &json!({"resourceId":id,"owner":resource["owner"],"projectId":project["id"],"sourceId":resource["sourceId"],"nativeId":binding["nativeId"],"path":scope["path"],"folderIdentity":scope["folderIdentity"]}),
    )?;
    let Some(mut entry) = db::rows(db, "SELECT value FROM local_resources WHERE id=?", &[&id])?
        .into_iter()
        .next()
    else {
        return Ok(());
    };
    entry["owner"] = resource["owner"].clone();
    entry["nativeId"] = binding["nativeId"].clone();
    entry["paths"] = binding["paths"].clone();
    entry["path"] = project["path"].clone();
    entry["folderIdentity"] = project["folderIdentity"].clone();
    db::upsert(
        db,
        "local_resources",
        id,
        project["id"].as_str().ok_or("Missing project")?,
        &entry,
    )
}

/// Whether the shared revision already holds the agent's session as this Mac
/// last sent it, whichever revision or Mac published it. A compact snapshot
/// never has the session's own files, so the binding keeps both manifests: the
/// session's in `lastSeenHash` and the snapshot's in `writeGuard`.
fn shared_snapshot_is_current(db: &Connection, shared: &Value, entry: &Value) -> Result<bool> {
    if shared["kind"] != "session" || !crate::agent_sessions::snapshot_source(&shared["source"]) {
        return Ok(false);
    }
    let binding = indexer::binding(db, shared["resourceId"].as_str().ok_or("Missing resource")?)?;
    Ok(binding["nativeId"].is_string()
        && binding["nativeId"] == entry["nativeId"]
        && binding["lastSeenHash"] == indexer::manifest_hash(&entry["resource"]["files"])
        && binding["writeGuard"] == indexer::manifest_hash(&shared["files"]))
}

fn normalize(db: &Connection, project: &Value, entry: &Value) -> Result<Option<Value>> {
    let input = &entry["resource"];
    let Some(source) = sources::for_resource(project, input) else {
        return Ok(None);
    };
    if entry["path"] != source["path"] || entry["folderIdentity"] != source["folderIdentity"] {
        return Ok(None);
    }
    let id = input["resourceId"].as_str().ok_or("Missing resource")?;
    let user = db::get(db, "user")?;
    if !user.is_string() {
        return Err("Sign in required".into());
    }
    let published = match shared(db, id)? {
        Some(resource) => Some(resource),
        None if input["kind"] == "memory" && input["source"] != "shared" => shared(
            db,
            &context_sharing::publication_id(
                db,
                project["id"].as_str().ok_or("Missing project")?,
                input,
            )?,
        )?
        .filter(|resource| resource["owner"] == user),
        None => None,
    };
    let mut resource = if let Some(resource) = published.filter(|r| r["deleted"] != true) {
        // A local skill never holds the operating-system metadata that the
        // shared revision may.
        let shared_files = if input["kind"] == "skill" {
            crate::packages::skill_files(&resource["files"])
        } else {
            resource["files"].clone()
        };
        if resource["owner"] != user
            || input["oversizedLocalSession"].is_null()
                && (shared_files == input["files"]
                    || shared_snapshot_is_current(db, &resource, entry)?)
        {
            return Ok(Some(resource));
        }
        let mut resource = resource;
        resource["localChanges"] = json!(true);
        resource["sharedRevision"] = resource["revision"].clone();
        resource
    } else {
        if entry["owner"].is_string() && entry["owner"] != user {
            return Ok(None);
        }
        let mut resource = input.clone();
        resource["projectId"] = project["id"].clone();
        resource["revision"] = json!(0);
        resource["owner"] = user.clone();
        resource["local"] = json!(true);
        resource
    };
    resource["files"] = input["files"].clone();
    if let Some(fields) = resource.as_object_mut() {
        fields.remove("sessionFormat");
    }
    if input["nativeSession"] == true {
        resource["nativeSession"] = json!(true);
    }
    if !input["oversizedLocalSession"].is_null() {
        resource["oversizedLocalSession"] = input["oversizedLocalSession"].clone();
        resource["title"] = input["title"].clone();
    }
    resource["hash"] = json!(indexer::manifest_hash(&input["files"]));
    resource["updatedBy"] = user;
    resource["updatedAt"] = entry["updatedAt"]
        .as_str()
        .or(entry["discoveredAt"].as_str())
        .map_or(json!(db::now()), |value| json!(value));
    resource["paths"] = entry["paths"].clone();
    resource["nativeId"] = entry["nativeId"].clone();
    Ok(Some(resource))
}

fn entries(db: &Connection, project: &Value, kind: &str) -> Result<Vec<Value>> {
    let id = project["id"].as_str().ok_or("Missing project")?;
    let mut entries = db::rows(db, "SELECT value FROM local_resources WHERE project=? AND json_extract(value,'$.resource.kind')=?", &[&id,&kind])?;
    for draft in db::rows(db,"SELECT value FROM drafts WHERE project=? AND json_extract(value,'$.resource.kind')=? AND json_extract(value,'$.status') IN ('local','proposed') ORDER BY rowid DESC",&[&id,&kind])? {
        if entries.iter().any(|entry| entry["resource"]["resourceId"] == draft["resource"]["resourceId"]) {
            continue;
        }
        let Some(source) = sources::for_resource(project, &draft["resource"]) else { continue };
        let mut entry = draft;
        entry["owner"] = entry["resource"]["owner"].clone();
        entry["path"] = source["path"].clone();
        entry["folderIdentity"] = source["folderIdentity"].clone();
        entry["updatedAt"] = entry["updatedAt"].as_str().or(entry["createdAt"].as_str()).map_or(Value::Null, |value| json!(value));
        entries.push(entry);
    }
    Ok(entries)
}

pub fn catalog(db: &Connection, project: &Value, kind: &str) -> Result<Value> {
    if !matches!(kind, "memory" | "session" | "plan") {
        return Err("Choose memories, sessions, or plans".into());
    }
    let errors = indexer::discover_library(db, project, kind)?;
    read_catalog(db, project, kind, errors, true)
}

pub(crate) fn cached_catalog(db: &Connection, project: &Value, kind: &str) -> Result<Value> {
    read_catalog(db, project, kind, Vec::new(), false)
}

fn read_catalog(
    db: &Connection,
    project: &Value,
    kind: &str,
    errors: Vec<String>,
    remember_origins: bool,
) -> Result<Value> {
    if !matches!(kind, "memory" | "session" | "plan") {
        return Err("Choose memories, sessions, or plans".into());
    }
    let mut resources = BTreeMap::new();
    let mut native_sessions = BTreeMap::new();
    let mut native_forks = Vec::new();
    for mut entry in entries(db, project, kind)? {
        if let Some(mut resource) = normalize(db, project, &entry)? {
            if remember_origins && resource["revision"].as_u64().unwrap_or(0) > 0 {
                entry["owner"] = resource["owner"].clone();
                let mut native = entry["resource"].clone();
                native["owner"] = resource["owner"].clone();
                remember_origin(db, project, &native, &entry)?;
                let local_id = entry["resource"]["resourceId"]
                    .as_str()
                    .ok_or("Missing resource")?;
                if !db::rows(
                    db,
                    "SELECT value FROM local_resources WHERE id=?",
                    &[&local_id],
                )?
                .is_empty()
                {
                    db::upsert(
                        db,
                        "local_resources",
                        local_id,
                        project["id"].as_str().ok_or("Missing project")?,
                        &entry,
                    )?;
                }
            }
            if resource["kind"] == "session" {
                let id = resource["resourceId"].as_str().ok_or("Missing session")?;
                let mut fork = crate::session_forks::info(db, id)?;
                if fork.is_null() {
                    let parts = resource["logicalPath"]
                        .as_str()
                        .unwrap_or("")
                        .split('/')
                        .collect::<Vec<_>>();
                    if parts.len() == 5
                        && parts[1] == "forks"
                        && Uuid::parse_str(parts[2]).is_ok()
                        && Uuid::parse_str(parts[4]).is_ok()
                        && ["desktop", "terminal", "warp", "iterm2"].contains(&parts[3])
                    {
                        fork = json!({"parentId":parts[2],"nativeId":entry["nativeId"],"destination":parts[3],"createdAt":resource["updatedAt"]});
                    }
                }
                if let Some(native_id) = entry["nativeId"].as_str() {
                    let scope = (
                        resource["sourceId"].as_str().unwrap_or("").to_owned(),
                        resource["source"].as_str().unwrap_or("").to_owned(),
                        resource["owner"].as_str().unwrap_or("").to_owned(),
                    );
                    native_sessions
                        .entry((scope.clone(), native_id.to_owned()))
                        .and_modify(|known| *known = None)
                        .or_insert(Some(id.to_owned()));
                    if let Some(parent) = entry["nativeParentId"].as_str() {
                        native_forks.push((id.to_owned(), (scope, parent.to_owned())));
                    }
                }
                if !fork.is_null() {
                    resource["fork"] = fork;
                }
            }
            if let Some(object) = resource.as_object_mut() {
                object.remove("paths");
                object.remove("nativeId");
            }
            resources.insert(
                resource["resourceId"]
                    .as_str()
                    .ok_or("Missing resource")?
                    .to_owned(),
                resource,
            );
        }
    }
    for (child, parent_key) in native_forks {
        if let Some(Some(parent)) = native_sessions.get(&parent_key) {
            if child != *parent {
                if let Some(resource) = resources.get_mut(&child) {
                    resource["nativeForkParentId"] = json!(parent);
                }
            }
        }
    }
    let resources = resources.into_values().collect::<Vec<_>>();
    Ok(json!({"resources":resources,"errors":errors}))
}

pub async fn local_resource_catalog(
    project_id: String,
    kind: String,
    account_id: String,
    service_origin: String,
    refresh: Option<bool>,
) -> Result<Value> {
    tokio::task::spawn_blocking(move || {
        let refresh = refresh.unwrap_or(true);
        let lock = if refresh { projects::try_lock()? } else { None };
        let db = db::open()?;
        let tx = db
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        if db::get(&tx, "user")? != account_id
            || db::get(&tx, "config")?["apiUrl"]
                .as_str()
                .map(|value| value.trim_end_matches('/'))
                != Some(service_origin.trim_end_matches('/'))
        {
            return Err("Account or service changed. Open the collection again.".into());
        }
        let project = governance::project(&tx, &project_id)?;
        if lock.is_some() {
            tx.commit().map_err(|error| error.to_string())?;
            catalog(&db, &project, &kind)
        } else {
            let mut catalog = read_catalog(&tx, &project, &kind, Vec::new(), false)?;
            catalog["refreshPending"] = json!(refresh);
            Ok(catalog)
        }
    })
    .await
    .map_err(|error| error.to_string())?
}

fn local_entry(db: &Connection, id: &str) -> Result<Option<(Value, Value)>> {
    let published = shared(db, id)?;
    let direct = db::rows(db, "SELECT value FROM local_resources WHERE id=?", &[&id])?
        .into_iter()
        .next();
    let project_id = direct
        .as_ref()
        .and_then(|entry| {
            entry["projectId"]
                .as_str()
                .or(entry["resource"]["projectId"].as_str())
        })
        .or_else(|| {
            published
                .as_ref()
                .and_then(|resource| resource["projectId"].as_str())
        });
    let project_id = match project_id {
        Some(id) => id.to_owned(),
        None => db::rows(db,"SELECT json_object('projectId',project) FROM local_resources WHERE id=? UNION ALL SELECT json_object('projectId',project) FROM drafts WHERE json_extract(value,'$.resource.resourceId')=? LIMIT 1",&[&id,&id])?.first().and_then(|entry| entry["projectId"].as_str()).ok_or("Resource unavailable")?.to_owned(),
    };
    let project = governance::project(db, &project_id)?;
    if let Some(entry) = direct.filter(|entry| {
        matches!(
            entry["resource"]["kind"].as_str(),
            Some("memory" | "session" | "plan")
        )
    }) {
        return Ok(Some((project, entry)));
    }
    let user = db::get(db, "user")?;
    let owns_publication = published
        .as_ref()
        .is_some_and(|resource| resource["owner"] == user);
    for kind in ["memory", "session", "plan"] {
        for entry in entries(db, &project, kind)? {
            if entry["resource"]["resourceId"] == id
                || (entry["resource"]["kind"] == "memory"
                    && entry["resource"]["source"] != "shared"
                    && owns_publication
                    && context_sharing::publication_id(db, &project_id, &entry["resource"])? == id)
            {
                return Ok(Some((project, entry)));
            }
        }
    }
    Ok(None)
}

pub(crate) fn discovered_skill(
    db: &Connection,
    project: &Value,
    id: &str,
) -> Result<Option<Value>> {
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let entry = db::rows(
        db,
        "SELECT value FROM local_resources WHERE id=? AND project=? AND json_extract(value,'$.resource.kind')='skill'",
        &[&id, &project_id],
    )?
    .into_iter()
    .next();
    match entry {
        Some(entry) => normalize(db, project, &entry),
        None => Ok(None),
    }
}

pub fn resource(db: &Connection, id: &str) -> Result<Value> {
    if let Some((project, entry)) = local_entry(db, id)? {
        if let Some(mut resource) = normalize(db, &project, &entry)? {
            if resource["owner"] == db::get(db, "user")? {
                resource["paths"] = entry["paths"].clone();
                resource["nativeId"] = entry["nativeId"].clone();
            }
            return Ok(resource);
        }
    }
    let resource = governance::resource(db, id)?;
    governance::project(db, resource["projectId"].as_str().ok_or("Missing project")?)?;
    Ok(resource)
}

fn session_home(tool: &str) -> Result<PathBuf> {
    match tool {
        "codex" => native::codex_home(),
        "claude" => Ok(native::claude_home()?.join("projects")),
        "pi" => crate::pi_sessions::directory(),
        "opencode" => crate::opencode_sessions::directory(),
        "antigravity" => crate::antigravity_sessions::directory(),
        _ => Err("Unsupported session provider".into()),
    }
}

fn codex_home_location(home: &Path, path: &Path) -> Result<(PathBuf, PathBuf)> {
    let relative = path
        .strip_prefix(home)
        .map_err(|_| "Item path is outside its source")?;
    let home = home.canonicalize().map_err(history::native_read_error)?;
    let path = home.join(relative);
    Ok((home, path))
}

struct LocalSession<'a> {
    tool: &'a str,
    id: &'a str,
    path: PathBuf,
    size: usize,
    records: Vec<Value>,
    stamp: Option<crate::scan_cache::FileStamp>,
    scope: Option<PathBuf>,
    codex: Option<history::CodexSegmentIndex>,
    require_catalog_match: bool,
}

struct LocalSessionLocation<'a> {
    source: Value,
    tool: &'a str,
    id: &'a str,
    path: PathBuf,
    canonical: PathBuf,
    codex: Option<history::CodexSegmentIndex>,
    require_catalog_match: bool,
}

/// Resolve the provider path beneath the configured native home. Codex may
/// have moved the transcript to its archive since discovery.
fn resolve_session_location<'a>(
    project: &Value,
    entry: &'a Value,
    allow_catalog_snapshot: bool,
) -> std::result::Result<LocalSessionLocation<'a>, SessionReadError> {
    let resource = &entry["resource"];
    let source =
        sources::for_resource(project, resource).ok_or("Connect this session's repository")?;
    if entry["path"] != source["path"] || entry["folderIdentity"] != source["folderIdentity"] {
        return Err(
            "The session's repository connection changed. Open the collection again.".into(),
        );
    }
    sources::validate(&source).map_err(|error| {
        if error == sources::SOURCE_UNAVAILABLE {
            SessionReadError::Unavailable(error)
        } else {
            SessionReadError::Rejected(error)
        }
    })?;
    let tool = resource["source"]
        .as_str()
        .ok_or("Missing session provider")?;
    let id = entry["nativeId"]
        .as_str()
        .ok_or("Missing native session identity")?;
    let path = Path::new(
        entry["paths"][0]
            .as_str()
            .ok_or("Native session unavailable")?,
    );
    let home = session_home(tool)?;
    let (home, path) = if tool == "codex" {
        codex_home_location(&home, path)?
    } else {
        (home, path.to_path_buf())
    };
    if !std::fs::symlink_metadata(&home)
        .map_err(history::native_read_error)?
        .is_dir()
    {
        return Err("Symlinked item locations are unavailable".into());
    }
    let mut codex = (tool == "codex").then(|| history::CodexSegmentIndex::new(&home));
    let (path, require_catalog_match) = match &mut codex {
        Some(index) if allow_catalog_snapshot => index.catalog_read_path(&path, id)?,
        Some(index) => (index.current_path(&path, id)?, false),
        None => (path, false),
    };
    if !history::is_session(&path)
        || tool == "claude" && path.file_stem().and_then(|stem| stem.to_str()) != Some(id)
        || tool == "codex"
            && !["sessions", "archived_sessions"]
                .iter()
                .any(|dir| path.starts_with(home.join(dir)))
    {
        return Err("The session's native identity changed. Open the collection again.".into());
    }
    let canonical = crate::resource_commands::canonical_path(&home, &path)?;
    Ok(LocalSessionLocation {
        source,
        tool,
        id,
        path,
        canonical,
        codex,
        require_catalog_match,
    })
}

fn session_checkout(
    db: &Connection,
    source: &Value,
    tool: &str,
    id: &str,
    cwd: &Path,
) -> std::result::Result<worktrees::SessionCheckout, SessionReadError> {
    let root = source["path"]
        .as_str()
        .map(Path::new)
        .ok_or("Connect this session's repository")?;
    let worktrees_home = worktrees::home()?;
    let sources = worktrees::session_sources(db, source)?;
    let resolved =
        worktrees::SessionScope::new(db, source, root, &sources, &worktrees_home)?.read_only();
    resolved
        .for_session(tool, id, cwd)?
        .ok_or_else(|| "The session is no longer in this repository.".into())
}

/// Resolve catalog history using the same native identity and source routing
/// as discovery.
fn resolve_session<'a>(
    db: &Connection,
    project: &Value,
    entry: &'a Value,
    allow_catalog_snapshot: bool,
) -> std::result::Result<LocalSession<'a>, SessionReadError> {
    let LocalSessionLocation {
        source,
        tool,
        id,
        path,
        codex,
        require_catalog_match,
        ..
    } = resolve_session_location(project, entry, allow_catalog_snapshot)?;
    let stamp = crate::scan_cache::FileStamp::of(&path);
    let bytes = history::read_session(&path)?;
    let records = native::complete_records(&bytes).map_err(SessionReadError::Unavailable)?;
    let actual = history::session_identity(tool, &records)?;
    if actual != id || tool == "codex" && !history::eligible_codex_session(db, id, &records)? {
        return Err("The session's native identity changed. Open the collection again.".into());
    }
    let cwd = native::session_cwd(tool, &records).map_err(SessionReadError::Unavailable)?;
    let checkout = session_checkout(db, &source, tool, id, &cwd)?;
    crate::session_translation::format(tool, &records).map_err(SessionReadError::Unavailable)?;
    Ok(LocalSession {
        tool,
        id,
        path,
        size: bytes.len(),
        records,
        stamp,
        scope: (!checkout.historical).then_some(checkout.scope),
        codex,
        require_catalog_match,
    })
}

pub(crate) struct OversizedTranscriptSource {
    pub(crate) path: PathBuf,
    pub(crate) file: File,
    pub(crate) stamp: crate::scan_cache::FileStamp,
    pub(crate) tool: String,
    pub(crate) native_id: String,
}

fn claude_dialogue_metadata(record: &Value) -> bool {
    matches!(record["type"].as_str(), Some("user" | "assistant"))
        && record["cwd"].is_string()
        && record["sessionId"].is_string()
}

/// Claude can put its first attributable message after a large tool record.
/// Search a fixed prefix while retaining at most one record at a time.
fn late_claude_dialogue(file: &mut File) -> Result<Option<Value>> {
    const SCAN_LIMIT: u64 = 32 * 1024 * 1024;
    // Match the original transcript reader's per-record visibility limit.
    const RECORD_LIMIT: u64 = 16 * 1024 * 1024;
    file.rewind().map_err(history::native_read_error)?;
    let mut input = BufReader::new(file.take(SCAN_LIMIT));
    let mut line = Vec::new();
    loop {
        line.clear();
        let bytes = (&mut input)
            .take(RECORD_LIMIT)
            .read_until(b'\n', &mut line)
            .map_err(history::native_read_error)?;
        if !line.ends_with(b"\n") {
            if bytes as u64 == RECORD_LIMIT {
                input
                    .skip_until(b'\n')
                    .map_err(history::native_read_error)?;
                continue;
            }
            return Ok(None);
        }
        if line == b"\n" {
            continue;
        }
        let record: Value = serde_json::from_slice(&line)
            .map_err(|_| "Unknown or corrupt native transcript; source preserved")?;
        if claude_dialogue_metadata(&record) {
            return Ok(Some(record));
        }
    }
}

/// Read only complete records in the discovery budget, using the descriptor
/// the reader will keep open. Refuse a file changed while checking its header.
pub(crate) fn oversized_transcript_prefix(
    path: &Path,
    stamp: &crate::scan_cache::FileStamp,
    tool: &str,
) -> Result<(File, Vec<Value>)> {
    use crate::scan_cache::FileStamp;
    let mut file = history::session_file(path)?;
    let descriptor_stamp = |file: &File| {
        file.metadata()
            .ok()
            .and_then(|metadata| FileStamp::from_metadata(&metadata))
    };
    let changed = "The original transcript changed. Refresh Sessions and reopen it.";
    if descriptor_stamp(&file).as_ref() != Some(stamp) {
        return Err(changed.into());
    }
    let mut records = {
        let mut prefix = Vec::new();
        history::decoded_reader(path, &mut file)?
            .take(history::MAX_ATTRIBUTION_PREFIX)
            .read_to_end(&mut prefix)
            .map_err(history::native_read_error)?;
        native::complete_records(&prefix)?
    };
    if tool == "claude" && !records.iter().any(claude_dialogue_metadata) {
        let dialogue = late_claude_dialogue(&mut file)?
            .ok_or("Missing attributable Claude dialogue in the transcript prefix")?;
        records.push(dialogue);
    }
    if descriptor_stamp(&file).as_ref() != Some(stamp)
        || FileStamp::of(path).as_ref() != Some(stamp)
    {
        return Err(changed.into());
    }
    file.rewind().map_err(history::native_read_error)?;
    Ok((file, records))
}

pub(crate) fn open_oversized_transcript(
    db: &Connection,
    resource: &Value,
) -> Result<OversizedTranscriptSource> {
    use crate::scan_cache::FileStamp;
    let resource_id = resource["resourceId"].as_str().ok_or("Missing session")?;
    let missing = "The original transcript is no longer available in Sessions.";
    let (project, entry) = local_entry(db, resource_id)?.ok_or(missing)?;
    let current = normalize(db, &project, &entry)?.ok_or(missing)?;
    if current["kind"] != "session"
        || current["deleted"] == true
        || current["owner"] != db::get(db, "user")?
        || current["owner"] != resource["owner"]
        || current["projectId"] != resource["projectId"]
        || current["sourceId"] != resource["sourceId"]
        || current["source"] != resource["source"]
        || current["access"]["mode"] == "hidden"
        || current["oversizedLocalSession"].is_null()
    {
        return Err(missing.into());
    }
    let location = resolve_session_location(&project, &entry, false)?;
    let LocalSessionLocation {
        source,
        tool,
        id,
        canonical: path,
        ..
    } = location;
    if path.extension().is_some_and(|ext| ext == "zst") {
        return Err("oversized_transcript_compressed".into());
    }
    if path.extension().is_none_or(|ext| ext != "jsonl") {
        return Err("This transcript format cannot be streamed from its original file.".into());
    }
    let observed = &entry["oversizedSessionSource"];
    let known =
        serde_json::from_value::<FileStamp>(observed["stamp"].clone()).map_err(|_| missing)?;
    let stamp = FileStamp::of(&path).ok_or(missing)?;
    if stamp.device != known.device
        || stamp.inode != known.inode
        || stamp != known && stamp.length <= known.length
        || stamp.length <= history::MAX_FILE
    {
        return Err("The original transcript changed. Refresh Sessions and reopen it.".into());
    }
    let (file, records) = oversized_transcript_prefix(&path, &stamp, tool)?;
    if history::session_identity(tool, &records)? != id
        || tool == "codex" && !history::eligible_codex_session(db, id, &records)?
    {
        return Err("The session's native identity changed. Open the collection again.".into());
    }
    let cwd = native::session_cwd(tool, &records)?;
    if observed["cwd"].as_str().map(Path::new) != Some(cwd.as_path()) {
        return Err(
            "The session's native working directory changed. Open the collection again.".into(),
        );
    }
    session_checkout(db, &source, tool, id, &cwd)?;
    crate::session_translation::format(tool, &records)?;
    if tool == "codex" && !records[0]["payload"]["history_base"].is_null() {
        return Err("oversized_transcript_inherited".into());
    }
    Ok(OversizedTranscriptSource {
        path,
        file,
        stamp,
        tool: tool.to_owned(),
        native_id: id.to_owned(),
    })
}

/// A published session can match its last local manifest after its original
/// grows. Check the original before preparing a handoff from that stale view.
pub(crate) fn has_oversized_native_session(db: &Connection, resource: &Value) -> Result<bool> {
    use crate::scan_cache::FileStamp;
    if resource["kind"] != "session" || resource["owner"] != db::get(db, "user")? {
        return Ok(false);
    }
    if !resource["oversizedLocalSession"].is_null() {
        return Ok(true);
    }
    let id = resource["resourceId"].as_str().ok_or("Missing session")?;
    let (project, entry) = match local_entry(db, id)? {
        Some((project, entry)) if entry["resource"]["nativeSession"] == true => (project, entry),
        _ => {
            let binding = indexer::binding(db, id)?;
            let base = &binding["base"];
            if !binding["nativeId"].is_string()
                || base["kind"] != "session"
                || base["owner"] != resource["owner"]
                || base["projectId"] != resource["projectId"]
                || base["sourceId"] != resource["sourceId"]
                || base["source"] != resource["source"]
            {
                return Ok(false);
            }
            let project =
                governance::project(db, resource["projectId"].as_str().ok_or("Missing project")?)?;
            let Some(source) = sources::for_resource(&project, resource) else {
                return Ok(false);
            };
            (
                project,
                json!({"resource":resource,"owner":base["owner"],"paths":binding["paths"],"nativeId":binding["nativeId"],"path":source["path"],"folderIdentity":source["folderIdentity"]}),
            )
        }
    };
    if project["id"] != resource["projectId"]
        || entry["owner"].is_string() && entry["owner"] != resource["owner"]
    {
        return Ok(false);
    }
    let Ok(location) = resolve_session_location(&project, &entry, false) else {
        return Ok(false);
    };
    let path = &location.canonical;
    let Some(stamp) = FileStamp::of(path) else {
        return Ok(false);
    };
    if path.extension().is_some_and(|ext| ext == "zst") {
        if unchanged_session_manifest(db, resource).unwrap_or(false) {
            return Ok(false);
        }
        // A compressed native file can exceed the limit even when physically
        // small. Stop at the boundary and discard decoded bytes as we go.
        let mut decoded = history::reader(path)?.take(history::MAX_FILE + 1);
        let length = std::io::copy(&mut decoded, &mut std::io::sink())
            .map_err(history::native_read_error)?;
        if FileStamp::of(path).as_ref() != Some(&stamp) {
            return Err("The original transcript changed. Refresh Sessions and reopen it.".into());
        }
        if length <= history::MAX_FILE {
            return Ok(false);
        }
    } else if stamp.length <= history::MAX_FILE {
        return Ok(false);
    }
    let tool = location.tool;
    let (_, records) = oversized_transcript_prefix(path, &stamp, tool)?;
    let native_id = location.id;
    if history::session_identity(tool, &records)? != native_id
        || tool == "codex" && !history::eligible_codex_session(db, native_id, &records)?
    {
        return Err("The session's native identity changed. Open the collection again.".into());
    }
    let cwd = native::session_cwd(tool, &records)?;
    session_checkout(db, &location.source, tool, native_id, &cwd)?;
    Ok(true)
}

pub(crate) fn live_session(
    db: &Connection,
    project: &Value,
    entry: &Value,
) -> std::result::Result<history::SessionSnapshot, SessionReadError> {
    if !entry["resource"]["oversizedLocalSession"].is_null() {
        return Err(SessionReadError::Rejected(
            history::SESSION_SIZE_ERROR.into(),
        ));
    }
    let session = resolve_session(db, project, entry, true)?;
    let snapshot = history::session_snapshot(
        session.tool,
        &session.path,
        session.size,
        session.records,
        session.stamp,
        session.scope.as_deref(),
        session.codex.as_ref(),
    )?;
    if session.require_catalog_match
        && entry["resource"]["files"] != json!(snapshot.content.manifest())
    {
        return Err(history::NATIVE_READ_UNAVAILABLE.into());
    }
    Ok(snapshot)
}

pub(crate) fn reading_session(
    db: &Connection,
    resource: &Value,
) -> std::result::Result<history::SessionSnapshot, SessionReadError> {
    let id = resource["resourceId"].as_str().ok_or("Missing session")?;
    let (project, entry) = local_entry(db, id)?.ok_or("Native session unavailable")?;
    if entry["resource"]["nativeSession"] != true || resource["owner"] != db::get(db, "user")? {
        return Err("Native session unavailable".into());
    }
    live_session(db, &project, &entry)
}

pub(crate) fn export_session(
    db: &Connection,
    project: &Value,
    resource: &Value,
) -> Result<Option<history::SessionSnapshot>> {
    if resource["owner"] != db::get(db, "user")? {
        return Ok(None);
    }
    let id = resource["resourceId"].as_str().ok_or("Missing session")?;
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let entry = db::rows(
        db,
        "SELECT value FROM local_resources WHERE id=? AND project=?",
        &[&id, &project_id],
    )?
    .into_iter()
    .next()
    .ok_or("The session catalog changed. Try exporting again.")?;
    if entry["resource"]["nativeSession"] != true {
        return Err("The session catalog changed. Try exporting again.".into());
    }
    if !entry["resource"]["oversizedLocalSession"].is_null() {
        return Ok(None);
    }
    match live_session(db, project, &entry) {
        Ok(snapshot) => Ok(Some(snapshot)),
        Err(SessionReadError::Unavailable(_)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn unchanged_session_manifest(db: &Connection, resource: &Value) -> Result<bool> {
    Ok(unchanged_session_file(db, resource)?.is_some())
}

pub(crate) struct DiscoveredSessionFile {
    pub(crate) path: PathBuf,
    pub(crate) stamp: crate::scan_cache::FileStamp,
    pub(crate) raw_hash: Option<String>,
}

pub(crate) fn unchanged_session_file(
    db: &Connection,
    resource: &Value,
) -> Result<Option<DiscoveredSessionFile>> {
    use crate::scan_cache::{self, FileStamp};
    let id = resource["resourceId"].as_str().ok_or("Missing session")?;
    let Some((project, entry)) = local_entry(db, id)? else {
        return Ok(None);
    };
    if entry["resource"]["nativeSession"] != true || resource["owner"] != db::get(db, "user")? {
        return Ok(None);
    }
    let Some(source) = sources::for_resource(&project, &entry["resource"]) else {
        return Ok(None);
    };
    sources::validate(&source)?;
    if entry["path"] != source["path"] || entry["folderIdentity"] != source["folderIdentity"] {
        return Ok(None);
    }
    let Some(root) = source["path"].as_str().map(Path::new) else {
        return Ok(None);
    };
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let tool = resource["source"]
        .as_str()
        .ok_or("Missing session provider")?;
    let Some(path) = entry["paths"][0].as_str().map(Path::new) else {
        return Ok(None);
    };
    let home = session_home(tool)?;
    if tool == "codex" {
        let (canonical_home, canonical_path) = codex_home_location(&home, path)?;
        crate::resource_commands::canonical_path(&canonical_home, &canonical_path)?;
    } else {
        crate::resource_commands::canonical_path(&home, path)?;
    }
    let Some(stamp) = FileStamp::of(path) else {
        return Ok(None);
    };
    let key = scan_cache::session_key(&source, &root, tool, path);
    let Some(known) = scan_cache::load_session(db, &key)? else {
        return Ok(None);
    };
    if entry["nativeId"] != known.id
        || (tool == "claude" && path.file_stem().and_then(|name| name.to_str()) != Some(&known.id))
        || resource["files"] != json!(known.files)
        || !known.stamps_match(path, &stamp)
    {
        return Ok(None);
    }
    let worktrees_home = worktrees::home()?;
    let sources = worktrees::session_sources(db, &source)?;
    let resolved =
        worktrees::SessionScope::new(db, &source, &root, &sources, &worktrees_home)?.read_only();
    let Some(checkout) = resolved.for_session(tool, &known.id, &known.cwd)? else {
        return Ok(None);
    };
    if resolved.cache_scope()? != known.topology {
        return Ok(None);
    }
    if tool == "codex" {
        if !crate::codex_import::attempts(db)?.is_empty() {
            return Ok(None);
        }
        let index = history::CodexSegmentIndex::new(&home);
        if index.current_path(path, &known.id)? != path || !known.ancestors_match(&index, &checkout)
        {
            return Ok(None);
        }
    }
    Ok(Some(DiscoveredSessionFile {
        path: path.to_path_buf(),
        stamp,
        raw_hash: known.raw_hash,
    }))
}

pub(crate) struct LocalLaunchFolder {
    pub path: PathBuf,
    pub context_path: PathBuf,
}

/// The folder an own native session's CLI resumes from, while that folder
/// still routes to the session's source: the connected folder, a folder inside
/// it or a registered Git worktree. Otherwise the session's own checkout.
/// Copies and teammate sessions have no such folder; Orka writes them for the
/// connected folder.
pub(crate) fn launch_folder(
    db: &Connection,
    resource: &Value,
    snapshot_records: Option<&[Value]>,
) -> Result<Option<LocalLaunchFolder>> {
    if resource["kind"] != "session" || resource["owner"] != db::get(db, "user")? {
        return Ok(None);
    }
    let id = resource["resourceId"].as_str().ok_or("Missing resource")?;
    let Some((project, entry)) = local_entry(db, id)? else {
        return Ok(None);
    };
    if entry["resource"]["nativeSession"] != true {
        return Ok(None);
    }
    let session = resolve_session(db, &project, &entry, false)?;
    // A removed worktree only keeps its attribution; its folder is gone.
    let Some(checkout) = session.scope else {
        return Ok(None);
    };
    let source = sources::for_resource(&project, &entry["resource"])
        .ok_or("Connect this session's repository")?;
    let root = Path::new(source["path"].as_str().ok_or("Missing source")?);
    let sources = worktrees::session_sources(db, &source)?;
    let worktrees_home = worktrees::home()?;
    let routes =
        worktrees::SessionScope::new(db, &source, root, &sources, &worktrees_home)?.read_only();
    let records = snapshot_records.unwrap_or(&session.records);
    let preferred =
        crate::session_translation::resume_cwd(session.tool, records).and_then(|folder| {
            let route = routes.checkout_scope(&folder)?;
            if !folder.is_dir() || route.historical {
                return None;
            }
            let context_path = folder
                .strip_prefix(&route.scope)
                .map_or_else(|_| root.to_path_buf(), |relative| root.join(relative));
            Some(LocalLaunchFolder {
                path: folder.components().collect(),
                context_path,
            })
        });
    Ok(preferred.or_else(|| {
        checkout.is_dir().then(|| LocalLaunchFolder {
            path: checkout.components().collect(),
            context_path: root.to_path_buf(),
        })
    }))
}

pub fn native_binding(db: &Connection, resource: &Value) -> Result<Option<Value>> {
    if resource["kind"] != "session" || resource["owner"] != db::get(db, "user")? {
        return Ok(None);
    }
    let id = resource["resourceId"].as_str().ok_or("Missing resource")?;
    let Some((project, entry)) = local_entry(db, id)? else {
        return Ok(None);
    };
    if entry["resource"]["nativeSession"] == true {
        let session = resolve_session(db, &project, &entry, false)?;
        return Ok(Some(
            json!({"base":resource,"nativeId":session.id,"paths":[session.path]}),
        ));
    }
    let source =
        sources::for_resource(&project, resource).ok_or("Connect this session's repository")?;
    sources::validate(&source)?;
    let Some(native_id) = entry["nativeId"].as_str() else {
        return Ok(None);
    };
    let path = Path::new(
        entry["paths"][0]
            .as_str()
            .ok_or("Native session unavailable")?,
    );
    let home = if resource["source"] == "codex" {
        crate::native::codex_home()?
    } else if resource["source"] == "pi" {
        crate::pi_sessions::directory()?
    } else if resource["source"] == "opencode" {
        crate::opencode_sessions::directory()?
    } else if resource["source"] == "antigravity" {
        crate::antigravity_sessions::directory()?
    } else {
        crate::native::claude_home()?
    };
    if !path
        .canonicalize()
        .map_err(|e| e.to_string())?
        .starts_with(home.canonicalize().map_err(|e| e.to_string())?)
    {
        return Err("This session uses a different native home. Open the collection again.".into());
    }
    let bytes = if resource["source"] == "codex"
        || crate::agent_sessions::snapshot_source(&resource["source"])
    {
        crate::history::read_session(path)?
    } else {
        std::fs::read(path).map_err(|e| e.to_string())?
    };
    let records = crate::native::complete_records(&bytes)?;
    let (actual, cwd, _) = crate::native::session_info(
        resource["source"].as_str().ok_or("Missing provider")?,
        &records,
    )?;
    if actual != native_id
        || !cwd.starts_with(Path::new(source["path"].as_str().ok_or("Missing source")?))
    {
        return Err("The session's native identity changed. Open the collection again.".into());
    }
    Ok(Some(
        json!({"base":resource,"nativeId":native_id,"paths":entry["paths"]}),
    ))
}
