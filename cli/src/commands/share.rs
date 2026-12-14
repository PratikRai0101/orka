use super::{
    checkout_of, current_checkout, one_line, project_named, projects, writable, Output, Signed,
};
use crate::api::{Delivery, READ_ONLY};
use crate::apply;
use crate::config;
use crate::error::{may_hold_secret, Error, Result};
use crate::files::{self, Captured};
use crate::git;
use crate::layout::{self, INSTRUCTION_NAMES, SKILL_FOLDERS};
use crate::memory;
use crate::paths::{self, display};
use crate::resources;
use crate::snapshot;
use crate::sources;
use reqwest::Method;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// A file or skill folder read from this machine, in the app's local shape.
#[derive(Debug)]
pub struct Local {
    pub kind: &'static str,
    pub source: String,
    pub logical: String,
    pub title: String,
    pub files: Vec<Captured>,
    /// When a learned memory was last edited, for the service's newest-edit rule.
    pub edited_at: Option<i64>,
}

pub fn share(path: String, project: Option<String>) -> Result<Output> {
    let cwd = std::env::current_dir()
        .map_err(|error| Error::failed(format!("Can't read the current folder: {error}")))?;
    let given = cwd.join(&path);
    // A path that may hold a secret, such as a link, isn't repeated.
    let named = if may_hold_secret(&path) {
        "that file or folder"
    } else {
        &path
    };
    let metadata =
        fs::symlink_metadata(&given).map_err(|_| Error::failed(format!("Can't find {named}.")))?;
    if metadata.file_type().is_symlink() {
        return Err(Error::failed(
            "thencee doesn't share symlinks. Share the file they point to.",
        ));
    }
    let target = paths::canonical(&given)
        .map_err(|error| Error::failed(format!("Can't open {named}: {error}")))?;
    let start = if metadata.is_dir() {
        target.clone()
    } else {
        target.parent().map(Path::to_path_buf).unwrap_or_default()
    };
    // Claude's memory lives outside the checkout, so it belongs to the current one.
    let root = match git::checkout_root(&start, git::canonical_home().as_deref())? {
        Some(_) => checkout_of(&start)?,
        None => current_checkout()?,
    };
    let _checkout = crate::apply::hold(&root)?;
    let link = config::link_for(&root)?;
    let mut signed = Signed::load(link.as_ref().map(|link| link.server.as_str()))?;
    // The stored grant may be older than the connection's, and
    // `THENCEE_TOKEN` has none, so ask the service first.
    signed.refresh()?;
    if writable(&signed.grant) == Some(false) {
        return Err(Error::failed(READ_ONLY));
    }
    let project_id = match (&project, &link) {
        (Some(id), _) => id.clone(),
        (None, Some(link)) => link.project_id.clone(),
        (None, None) => return Err(Error::failed(
            "This checkout isn't linked to a project. Run `thencee link`, or pass --project <id>.",
        )),
    };
    let linked = link
        .as_ref()
        .filter(|link| link.project_id == project_id && link.server == signed.credential.server);
    if project.is_none() && linked.is_none() {
        return Err(Error::failed(
            "This checkout was linked on another server. Run `thencee link` again, or pass --project <id>.",
        ));
    }
    let local = classify(&root, &target, metadata.is_dir())?;

    let available = projects(&signed.api)?;
    let row = available
        .iter()
        .find(|row| row["id"] == project_id.as_str())
        .ok_or_else(|| {
            Error::failed(format!(
                "{} isn't available to this sign-in.",
                project_named(&project_id)
            ))
        })?;
    let source_id = match linked {
        Some(link) => link.source_id.clone(),
        None => sources::matching_source(row, &root, &git::remotes(&root).keys)?
            .and_then(|source| source["id"].as_str().map(str::to_owned)),
    };
    let snapshot = snapshot::fetch(&signed.api, &project_id, signed.saved_session())?;
    let governed = snapshot.governed || row["governed"] == true;
    let here = paths::canonical(&cwd).unwrap_or(cwd);
    let sources = context_sources(
        &root,
        &here,
        (&project_id, governed),
        link.as_ref().map(|link| link.project_id.as_str()),
        &snapshot,
    )?;
    let mut resource = resource(
        &project_id,
        source_id.as_deref(),
        &local,
        &snapshot,
        &sources.ids,
    );
    let resource_id = resource["resourceId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let current = snapshot.get(&resource_id);
    let base = current
        .and_then(|existing| existing["revision"].as_u64())
        .unwrap_or(0);
    let title = resource["title"].as_str().unwrap_or("Untitled").to_owned();
    // For the text: names and titles stay on one line.
    let (shown, project_name) = (
        one_line(&title),
        one_line(row["name"].as_str().unwrap_or("the project")),
    );
    // As the app lists it (`local_resources::normalize`), an item whose files
    // are the shared revision's has nothing to share.
    if current.is_some_and(|shared| shared["deleted"] == false && same_files(shared, &resource)) {
        return Ok(Output::new(
            format!("Already shared; no changes to “{shown}” in {project_name}.\n"),
            json!({
                "status": "already_shared",
                "project": {"id": project_id, "name": row["name"]},
                "resourceId": resource_id,
                "kind": resource["kind"],
                "title": title,
                "baseRevision": base,
            }),
        ));
    }
    // A consumer can't share any kind, so this comes before the grant.
    if row["knowledgeRole"] == "consumer" {
        return Err(consumer(row));
    }
    // The service hides a kind the sign-in's grant leaves out from the
    // project's rules too, so the grant is checked first.
    if let Some(kinds) = signed.grant["kinds"].as_array() {
        let class = policy_class(&resource)?;
        if !kinds.iter().any(|kind| kind == class) {
            return Err(Error::failed(format!(
                "This thencee sign-in can't share {}, because its Hosted MCP connection leaves them out. To share them, reconnect Hosted MCP with them included, ask your assistant for a new ticket, and run `thencee login --ticket <ticket>` again.",
                category_words(&resource)
            )));
        }
    }
    let mode = publication_mode(&signed, row, &resource, &snapshot)?;
    // The service would refuse with only "Resource access denied".
    if matches!(mode.as_deref(), Some("read" | "hidden")) {
        return Err(Error::failed(format!(
            "{} doesn't let you share {}. Ask a project owner for access.",
            one_line(row["name"].as_str().unwrap_or("This project")),
            category_words(&resource)
        )));
    }
    let warnings = sources.missing(&title, governed)?;
    for warning in &warnings {
        let _ = writeln!(io::stderr(), "Note: {}", one_line(warning));
    }
    keep_sources(&mut resource, &snapshot, governed)?;
    let require_approval = mode.as_deref() == Some("suggest");
    let account = signed.account()?.unwrap_or_default();
    let device = signed.device()?;
    let id = resources::change_id(
        &account,
        &signed.credential.server,
        &project_id,
        &resource,
        base,
    );
    let change = resources::change(&id, &project_id, &device, base, &resource);
    let payload_hash = resources::payload_hash(&change, require_approval);

    let api = &signed.api;
    let capabilities = api.get("/v2/projects/capabilities")?;
    if capabilities["selectedSharing"] != 1 {
        return Err(Error::failed(
            "This server doesn't accept one-off shares yet. Update the Orka service first.",
        ));
    }
    register_device(&signed, &device)?;
    for file in &local.files {
        let hash = file.entry["hash"].as_str().ok_or("Missing hash")?;
        api.put_blob(&project_id, hash, file.bytes.clone())?;
    }
    let mut result = if require_approval {
        let request = post(
            &signed,
            row,
            "/v2/governance/action",
            &json!({"action":"submit","input":{"projectId":project_id,"change":change}}),
            &id,
        )?;
        json!({"status":"approval_required","request":request})
    } else {
        post(
            &signed,
            row,
            &selected_path(&capabilities, &change, local.edited_at),
            &change,
            &id,
        )?
    };
    if result["status"] == "approval_required"
        && (require_approval || result["request"]["decisionKind"] != "memory_conflict")
    {
        let request = api
            .post(
                "/v2/governance/action",
                &json!({"action":"requests","input":{"projectId":project_id}}),
            )
            .and_then(|requests| {
                matching_review(&requests, &change, &account)?
                    .cloned()
                    .ok_or_else(|| Error::failed("Could not confirm the current review status."))
            })
            .map_err(|error| {
                Error::failed(format!(
                    "The share was sent, but thencee couldn't read its review status: {} Run the same command again to check; the request ID stays {id}.",
                    error.message
                ))
            })?;
        apply_review_outcome(&mut result, &request)?;
    }
    let status = outcome(&change, &result)?;
    let text = match status.as_str() {
        "published" => format!("Shared “{shown}” with {project_name}.\n"),
        "approval_required" => format!(
            "“{shown}” is waiting for a project owner's review in {project_name}. Request {id}.\n"
        ),
        "conflict" => format!(
            "“{shown}” changed in {project_name} since your copy, so the service kept both versions as a conflict. Resolve it before you count this as an update.\n"
        ),
        "held" => format!(
            "The service kept “{shown}” aside without publishing it, because it disagrees with a newer memory. No owner decision is needed.\n"
        ),
        "rejected" => format!("{project_name} rejected “{shown}”.\n"),
        "review_closed" => format!(
            "The review for “{shown}” is already closed: {}. See Reviews → History in Orka.\n",
            result["request"]["status"].as_str().unwrap_or("closed")
        ),
        other => format!("The service answered “{}” for “{shown}”.\n", one_line(other)),
    };
    Ok(Output::new(
        text,
        json!({
            "status": status,
            "requestId": id,
            "payloadHash": payload_hash,
            "project": {"id": project_id, "name": row["name"]},
            "resourceId": resource_id,
            "kind": resource["kind"],
            "title": title,
            "baseRevision": base,
            "publicationMode": mode,
            "request": result["request"],
            "warnings": warnings,
        }),
    ))
}

/// The resource the service receives, built like the app's catalog-only
/// discovery (`indexer::collect`) and `context_sharing::publication_resource`.
/// `sources` are the shared items an assistant here could read.
pub fn resource(
    project: &str,
    source_id: Option<&str>,
    local: &Local,
    snapshot: &snapshot::Snapshot,
    sources: &[String],
) -> Value {
    let id = snapshot
        .existing_id(local.kind, &local.logical, source_id)
        .unwrap_or_else(|| {
            resources::resource_id(
                &resources::namespace(project, source_id),
                local.kind,
                &local.logical,
            )
        });
    let files: Vec<Value> = local.files.iter().map(|file| file.entry.clone()).collect();
    let mut resource = json!({"resourceId":id,"kind":local.kind,"source":local.source,"logicalPath":local.logical,"title":local.title,"files":files,"deleted":false});
    if let Some(source) = source_id {
        resource["sourceId"] = json!(source);
    }
    // An item isn't its own source, as `governance::capture_as_with_edit_time`
    // has it, unless it's a personal memory, which is shared under a new ID.
    let personal = local.kind == "memory" && local.source != "shared";
    let sources: Vec<&String> = sources
        .iter()
        .filter(|source| personal || **source != id)
        .collect();
    resource["contextSources"] = json!(sources);
    resources::publication_resource(project, &resource)
}

/// The shared items a share names as its sources, and the ones an assistant
/// here may draw on that it can't name.
struct Sources {
    ids: Vec<String>,
    /// Whether this checkout has no record of what thencee pulled here,
    /// though a pull wrote here.
    unrecorded: bool,
    /// Where thencee pulled items that could count and that the project no
    /// longer shows you, as when you can no longer read them.
    unreadable: Vec<String>,
    /// Where thencee pulled items that could count and that the team
    /// deleted.
    deleted: Vec<String>,
}

impl Sources {
    /// What to say about the sources a share of `title` can't name. In a
    /// `governed` project leaving out a source could let more people read
    /// the share, so it stops instead, but for items the team deleted,
    /// which the app leaves out too. Elsewhere every member can read every
    /// item, so it only says so.
    fn missing(&self, title: &str, governed: bool) -> Result<Vec<String>> {
        let title = one_line(title);
        // What they are, and the words that refer to them.
        let named = |paths: &[String]| match paths {
            [path] => (
                format!("the shared item thencee pulled to {path}"),
                "it",
                "a source",
            ),
            _ => (
                format!("the shared items thencee pulled to {}", paths.join(", ")),
                "them",
                "sources",
            ),
        };
        if governed && self.unrecorded {
            return Err(Error::failed(format!(
                "Can't share “{title}”: this checkout has no record of what thencee pulled here, so it can't name the shared items an assistant here may draw on, and leaving them out could let more people read “{title}”. thencee sent nothing. To fix it, pull: it names the files it has no record of writing. Move those and .thencee/ aside, pull again, then share."
            )));
        }
        if governed && !self.unreadable.is_empty() {
            let (what, it, source) = named(&self.unreadable);
            return Err(Error::failed(format!(
                "Can't share “{title}”: you can no longer read {what}, so thencee can't name {it} as {source}, and leaving {it} out could let more people read “{title}”. thencee sent nothing. If “{title}” doesn't draw on {it}, delete what thencee pulled there, pull, then share again."
            )));
        }
        let mut warnings = Vec::new();
        if self.unrecorded {
            warnings.push("This checkout has no record of what thencee pulled here, so the share names none of the shared items an assistant here may draw on. Outside a governed project every member can read every item, so that changes no one's access.".to_owned());
        }
        if !self.unreadable.is_empty() {
            let (what, it, source) = named(&self.unreadable);
            warnings.push(format!(
                "The project no longer shows you {what}, so the share doesn't name {it} as {source}. Outside a governed project every member can read every item, so that changes no one's access."
            ));
        }
        if !self.deleted.is_empty() {
            let (what, it, source) = named(&self.deleted);
            warnings.push(format!(
                "The team deleted {what}, so, as in Orka for Mac, the share doesn't name {it} as {source}."
            ));
        }
        Ok(warnings)
    }
}

/// Whether an item thencee pulled to `path` could count as a source of a
/// share from `cwd`, as far as its place says: a skill, a memory, or an
/// instruction file in `cwd` or a folder above it. Plans don't count.
fn could_count(root: &Path, cwd: &Path, path: &str) -> bool {
    let within = |folder: &str| path.starts_with(&format!("{folder}/"));
    if SKILL_FOLDERS.iter().any(|folder| within(folder)) || within(memory::MEMORY_DIR) {
        return true;
    }
    Path::new(path)
        .file_name()
        .is_some_and(|name| INSTRUCTION_NAMES.iter().any(|known| name == *known))
        && instruction_counts(root, cwd, path)
}

/// Whether the instruction file at `path` counts for an assistant in `cwd`:
/// one in `cwd` or a folder above it, where the app looks for them.
fn instruction_counts(root: &Path, cwd: &Path, path: &str) -> bool {
    memory::discoverable(Path::new(path))
        && files::safe_relative(path).is_ok_and(|path| {
            root.join(path)
                .parent()
                .is_some_and(|folder| cwd.starts_with(folder))
        })
}

/// The shared items the service counts as sources of a share to `project`,
/// so that what you write from restricted items stays restricted. The app
/// adds the items it showed an assistant (`governance::prepare_context`,
/// recorded as `exposedSources` and added in `indexer::scanned_sources`).
/// thencee counts the items here that pulls for `project` wrote or
/// recorded, or staged and you took, by the same rule: current memories
/// nothing supersedes whose scope holds `cwd`, skills, and instruction files
/// in `cwd` or a folder above it. Plans don't count. It also finds the ones
/// it can't name: all of them, when it has no record of what it pulled here,
/// and those the project no longer shows you or that the team deleted. Like
/// the app, which keeps them for each project, it counts none that a pull
/// for another project put here, and, without a record, none for a share to
/// another project than the one the checkout is `linked` to. In a `governed`
/// project it never counts fewer: there it also counts whatever is at a
/// place whose staged copy is gone or changed.
fn context_sources(
    root: &Path,
    cwd: &Path,
    (project, governed): (&str, bool),
    linked: Option<&str>,
    snapshot: &snapshot::Snapshot,
) -> Result<Sources> {
    let record = apply::load(root)?;
    // Every pull writes the memory index and gives the checkout an ID.
    let unrecorded = record.is_none()
        && linked.is_none_or(|linked| linked == project)
        && [memory::INDEX_PATH, apply::CHECKOUT_ID]
            .iter()
            .any(|path| fs::symlink_metadata(root.join(path)).is_ok());
    let pulled = record.unwrap_or_default();
    let mut places: BTreeMap<String, String> = pulled
        .items
        .iter()
        .filter(|(_, id)| pulled.project_of(id) == project)
        .map(|(path, id)| (path.clone(), id.clone()))
        .collect();
    // A staged copy you took since the last pull staged it is the item too,
    // as the next pull records it, and in a governed project, so is what is
    // where a staged copy is gone or changed.
    places.extend(taken(root, &pulled, project, governed));
    let (mut unreadable, mut deleted) = (Vec::new(), Vec::new());
    for (path, id) in &places {
        if !could_count(root, cwd, path) {
            continue;
        }
        match snapshot.get(id) {
            Some(resource) if resource["access"]["mode"] == "hidden" => {
                unreadable.push(path.clone())
            }
            Some(resource) if resource["deleted"] != false => deleted.push(path.clone()),
            Some(_) => {}
            None => unreadable.push(path.clone()),
        }
    }
    let candidates: BTreeSet<&str> = places.values().map(String::as_str).collect();
    let superseded: BTreeSet<&str> = snapshot
        .resources
        .iter()
        .filter(|r| r["kind"] == "memory" && r["deleted"] == false)
        .flat_map(|r| r["memory"]["supersedes"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .collect();
    let mut sources = BTreeSet::new();
    for id in candidates {
        let Some(resource) = snapshot.get(id) else {
            continue;
        };
        if resource["deleted"] != false || resource["access"]["mode"] == "hidden" {
            continue;
        }
        let logical = resource["logicalPath"].as_str().unwrap_or_default();
        let counts = match resource["kind"].as_str() {
            Some("skill") => true,
            Some("memory") => match logical.strip_prefix("instructions/") {
                Some(path) => instruction_counts(root, cwd, path),
                None => {
                    let scope = resource["memory"]["scope"].as_str().unwrap_or("");
                    !superseded.contains(id)
                        && (scope.is_empty()
                            || files::safe_relative(scope)
                                .is_ok_and(|scope| cwd.starts_with(root.join(scope))))
                }
            },
            _ => false,
        };
        if counts {
            sources.insert(id.to_owned());
        }
    }
    Ok(Sources {
        ids: sources.into_iter().collect(),
        unrecorded,
        unreadable,
        deleted,
    })
}

/// The most sources the service takes for one item, counting those it
/// already names (`sourcePermissions`), for every share. The app keeps to
/// it for the sessions it shares (`agent_sessions::MAX_CONTEXT_SOURCES`).
const MAX_CONTEXT_SOURCES: usize = 100;

/// Keeps a share's sources to those the service takes. It refuses a source
/// that names the item being shared, directly or through other items, as a
/// cycle, so thencee names no such source, as far as `snapshot` shows. In a
/// `governed` project a share's sources decide who can read it, and leaving
/// one out could let people who can't read that source read the share, so
/// the share stops instead. Elsewhere every member can read every item, so
/// leaving it out changes no one's access. Nor does the app leave a source
/// out to stay within `MAX_CONTEXT_SOURCES` (`indexer::collect_agent_session`):
/// a share with more stops.
fn keep_sources(resource: &mut Value, snapshot: &snapshot::Snapshot, governed: bool) -> Result<()> {
    let id = resource["resourceId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let title = one_line(resource["title"].as_str().unwrap_or("Untitled"));
    let named = |item: &str| -> Vec<String> {
        snapshot
            .get(item)
            .and_then(|item| item["contextSources"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|source| source.as_str().map(str::to_owned))
            .collect()
    };
    // Whether `source` names the item being shared, directly or through others.
    let cites = |source: &str| {
        let mut next = named(source);
        let mut seen = BTreeSet::new();
        while let Some(item) = next.pop() {
            if item == id {
                return true;
            }
            if seen.insert(item.clone()) {
                next.extend(named(&item));
            }
        }
        false
    };
    let mut sources = Vec::new();
    for source in resource["contextSources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !cites(source) {
            sources.push(source.to_owned());
        } else if governed {
            let other = one_line(
                snapshot
                    .get(source)
                    .and_then(|item| item["title"].as_str())
                    .unwrap_or(source),
            );
            return Err(Error::failed(format!(
                "Can't share “{title}”: “{other}”, which thencee pulled here, names it as a source, directly or through other items. The service refuses such a source, and leaving it out could let people who can't read “{other}” read “{title}”, so thencee sent nothing."
            )));
        }
    }
    let mut all: BTreeSet<String> = named(&id).into_iter().collect();
    all.extend(sources.iter().cloned());
    if all.len() > MAX_CONTEXT_SOURCES {
        return Err(Error::failed(format!(
            "Can't share “{title}”: it would name {} shared items as its sources, and the service takes at most {MAX_CONTEXT_SOURCES}, so thencee sent nothing.",
            all.len()
        )));
    }
    resource["contextSources"] = json!(sources);
    Ok(())
}

/// Where you took a staged copy of an item of `project` that the record of
/// what thencee `pulled` here names, with its item: the place it was staged
/// for, `X` for `X.incoming`, or a skill folder of its name for a skill's
/// copy in `.thencee/incoming/skills/`, now holding every file of the copy as
/// it was staged. In a `governed` project, also each such place that holds
/// anything while its staged copy is gone or changed, as you may have taken
/// it and changed it.
fn taken(
    root: &Path,
    pulled: &apply::State,
    project: &str,
    governed: bool,
) -> BTreeMap<String, String> {
    let ours = |id: &str| pulled.project_of(id) == project;
    let mut places = apply::taken(root, pulled, ours);
    if governed {
        for (path, id) in &pulled.staged_items {
            let Some(hash) = pulled.staged.get(path) else {
                continue;
            };
            if !ours(id) || holds(root, path, hash) {
                continue;
            }
            for (place, _) in layout::taken_places(path) {
                if here(root, &place) {
                    places.entry(place).or_insert_with(|| id.clone());
                }
            }
        }
    }
    places.retain(|place, _| {
        pulled
            .items
            .get(place)
            .is_none_or(|id| pulled.project_of(id) == project)
    });
    places
}

/// Whether something is at `relative` in the checkout.
fn here(root: &Path, relative: &str) -> bool {
    files::safe_relative(relative)
        .is_ok_and(|relative| fs::symlink_metadata(root.join(relative)).is_ok())
}

/// Whether the checkout's file at `relative` is a regular file with `hash`.
fn holds(root: &Path, relative: &str, hash: &str) -> bool {
    let Ok(relative) = files::safe_relative(relative) else {
        return false;
    };
    let path = root.join(relative);
    fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file())
        && fs::read(&path).is_ok_and(|bytes| files::digest(&bytes) == hash)
}

/// Whether two items have the same files: paths, contents and executable bits.
/// A skill's operating-system metadata is no part of it, and no local copy
/// holds it, so a shared revision's is left out.
fn same_files(a: &Value, b: &Value) -> bool {
    let files = |item: &Value| -> BTreeSet<(String, String, bool)> {
        item["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|file| {
                item["kind"] != "skill" || !file["path"].as_str().is_some_and(files::is_os_metadata)
            })
            .map(|file| {
                (
                    file["path"].as_str().unwrap_or_default().to_owned(),
                    file["hash"].as_str().unwrap_or_default().to_owned(),
                    file["executable"] == true,
                )
            })
            .collect()
    };
    let (a, b) = (files(a), files(b));
    !a.is_empty() && a == b
}

/// A kind of item in words, with instruction files apart from other memory,
/// as the project's access rules sort them.
fn category_words(resource: &Value) -> &'static str {
    match resource["kind"].as_str() {
        Some("memory") if resources::protected(resource) => "instruction files",
        Some("memory") => "memories",
        Some("skill") => "skills",
        Some("plan") => "plans",
        _ => "this kind of item",
    }
}

/// The name the service's access rules and a sign-in's grant use for an
/// item's kind, with instruction files apart from other memory.
fn policy_class(resource: &Value) -> Result<&str> {
    if resources::protected(resource) && resource["kind"] == "memory" {
        return Ok("instructions");
    }
    Ok(resource["kind"]
        .as_str()
        .ok_or("Missing resource category")?)
}

/// Mirrors the publication mode in `selective_sharing::preview_from_local_with_progress`
/// and `context_sharing::known_publication_mode`.
fn publication_mode(
    signed: &Signed,
    project: &Value,
    resource: &Value,
    snapshot: &snapshot::Snapshot,
) -> Result<Option<String>> {
    if project["governed"] != true {
        return Ok(None);
    }
    if project["role"] == "owner" {
        return Ok(Some("publish".into()));
    }
    let catalog = signed.api.post(
        "/v2/governance/action",
        &json!({"action":"catalog","input":{"projectId":project["id"]}}),
    )?;
    if catalog["owner"] == true {
        return Ok(Some("publish".into()));
    }
    if let Some(existing) = resource["resourceId"]
        .as_str()
        .and_then(|id| snapshot.get(id))
    {
        return Ok(existing["access"]["mode"].as_str().map(str::to_owned));
    }
    Ok(catalog["access"][policy_class(resource)?]["create"]
        .as_str()
        .map(str::to_owned))
}

/// Mirrors `memory_upload_review::MemoryPush::selected_path` with the app's
/// default setting that the newest edit of a memory wins.
pub fn selected_path(capabilities: &Value, change: &Value, edited_at: Option<i64>) -> String {
    let quiet_hold = capabilities["memoryHold"] == 1;
    let mut path = if quiet_hold {
        "/v2/sharing/selected?memoryDecision=2"
    } else {
        "/v2/sharing/selected?memoryDecision=1"
    }
    .to_owned();
    if let Some(edited_at) = edited_at.filter(|time| *time > 0) {
        if quiet_hold && resources::learned(&change["resource"]) {
            path.push_str("&memoryConflict=newest");
            path.push_str(&format!("&memoryEditedAtMs={edited_at}"));
        }
    }
    path
}

/// Registers this machine as a device of the account, as `sync::send_registration`
/// does, naming it for the platform. The service needs one of its platforms.
pub(super) fn register_device(signed: &Signed, device: &str) -> Result<()> {
    let platform =
        super::login::platform().ok_or_else(|| Error::failed(super::login::UNSUPPORTED))?;
    let os = match platform {
        "macos" => "macOS",
        "windows" => "Windows",
        _ => "Linux",
    };
    let registration = json!({"id":device,"name":format!("thencee on {os}"),"platform":platform});
    signed.api.post("/v2/devices", &registration).map(|_| ())
}

/// Why a consumer can't share. Only the Owner changes an Admin's role.
fn consumer(project: &Value) -> Error {
    let ask = if project["role"] == "admin" {
        "its Owner"
    } else {
        "its Owner or an Admin"
    };
    Error::failed(format!(
        "You're a consumer in {}, so you can pull its shared items but can't share. Ask {ask} to make you a contributor.",
        one_line(project["name"].as_str().unwrap_or("this project"))
    ))
}

/// Posts a change to `project`. A refusal is final and an unsent request
/// changed nothing; when the request may have arrived without an answer,
/// running the command again is safe because the service knows the request ID.
fn post(signed: &Signed, project: &Value, path: &str, body: &Value, id: &str) -> Result<Value> {
    let unconfirmed = |error: Error| {
        Error::failed(format!(
            "{} thencee couldn't confirm the share. It's safe to run the same command again; the request ID stays {id}.",
            error.message
        ))
    };
    match signed.api.send(Method::POST, path, Some(body)) {
        Ok(reply) if (200..300).contains(&reply.status) => Ok(reply.body),
        Ok(reply) if reply.status >= 500 => {
            Err(unconfirmed(crate::api::failure(reply.status, &reply.body)))
        }
        // The role may have changed since the project list was read.
        Ok(reply) if reply.status == 403 && reply.body["code"] == "knowledge_role_consumer" => {
            Err(consumer(project))
        }
        Ok(reply) => Err(crate::api::failure(reply.status, &reply.body)),
        Err((Delivery::Unsent, error)) => Err(Error::failed(format!(
            "{} Nothing was shared.",
            error.message
        ))),
        Err((Delivery::Unconfirmed, error)) => Err(unconfirmed(error)),
    }
}

/// Mirrors `selective_sharing::matching_review`.
fn matching_review<'a>(
    requests: &'a Value,
    change: &Value,
    account: &str,
) -> Result<Option<&'a Value>> {
    Ok(requests
        .as_array()
        .ok_or("Missing project reviews")?
        .iter()
        .find(|request| {
            request["id"] == change["id"]
                && (account.is_empty() || request["author"] == account)
                && request["projectId"] == change["projectId"]
                && request["resourceId"] == change["resource"]["resourceId"]
        }))
}

/// Mirrors `selective_sharing::apply_review_outcome`.
fn apply_review_outcome(result: &mut Value, request: &Value) -> Result<()> {
    result["status"] = match request["status"].as_str() {
        Some("pending") => json!("approval_required"),
        Some("stale" | "approved" | "rejected") => json!("review_closed"),
        _ => return Err(Error::failed("Unrecognized review status")),
    };
    result["request"] = request.clone();
    Ok(())
}

/// The final status, with a memory decision applied as `selective_sharing::complete`
/// and `context_sharing::memory_outcome` read it.
fn outcome(change: &Value, result: &Value) -> Result<String> {
    let status = result["status"]
        .as_str()
        .ok_or("The service didn't say what happened to the share")?;
    let decision = &result["receipt"]["memoryDecision"];
    if decision.is_null() {
        return Ok(status.to_owned());
    }
    let event = &result["receipt"]["event"]["resource"];
    if change["resource"]["kind"] != "memory"
        || decision["requestId"] != change["id"]
        || event["kind"] != "memory"
        || event["projectId"] != change["projectId"]
        || event["resourceId"] != change["resource"]["resourceId"]
    {
        return Err(Error::failed(
            "Memory decision differs from the shared memory",
        ));
    }
    let decided = match decision["status"].as_str() {
        Some("approved") if event["deleted"] != true => "published",
        Some("rejected") => "rejected",
        Some("held") if resources::learned(&change["resource"]) => "held",
        _ => return Err(Error::failed("Invalid terminal memory decision")),
    };
    match (status, decided) {
        ("published", decided)
        | ("rejected", decided @ "rejected")
        | ("held", decided @ "held") => Ok(decided.to_owned()),
        _ => Err(Error::failed("Invalid selected memory decision")),
    }
}

/// Works out what a path is, the way the app's discovery would find it.
pub fn classify(root: &Path, path: &Path, folder: bool) -> Result<Local> {
    if folder {
        return skill(root, path);
    }
    if let Ok(relative) = path.strip_prefix(root) {
        let relative = files::portable_relative(relative)?;
        let name = relative.rsplit('/').next().unwrap_or_default();
        if INSTRUCTION_NAMES.contains(&name) && memory::instruction_path(Path::new(&relative)) {
            return instruction(root, path, &relative);
        }
        for source in ["codex", "claude"] {
            let directory = layout::plan_directory(root, source)?;
            if let Some(inside) = relative.strip_prefix(&format!("{directory}/")) {
                return plan(root, path, source, inside);
            }
        }
    }
    for directory in claude_memory_directories(root)? {
        if let Ok(inside) = path.strip_prefix(&directory) {
            return claude_memory(path, &files::portable_relative(inside)?);
        }
    }
    Err(Error::failed(
        "thencee can share project instruction files (AGENTS.md, AGENTS.override.md, CLAUDE.md), Claude memory files, Codex or Claude plans, and skill folders in .agents/skills or .claude/skills. This path isn't one of them.",
    ))
}

fn skill(root: &Path, path: &Path) -> Result<Local> {
    let parent = path.parent().unwrap_or(root);
    if !SKILL_FOLDERS
        .iter()
        .any(|folder| parent == root.join(folder))
    {
        return Err(Error::failed(
            "Only skill folders in .agents/skills or .claude/skills can be shared.",
        ));
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Unsupported skill folder name")?
        .to_owned();
    files::safe_relative(&name)?;
    if name.starts_with('.') || name.len() > 128 {
        return Err(Error::failed("Invalid skill folder name"));
    }
    let captured = files::directory(path)?;
    // The app shares a skill only when its copies for each tool agree.
    for folder in SKILL_FOLDERS {
        let copy = root.join(folder).join(&name);
        if copy != path && copy.exists() {
            let entries = |files: &[Captured]| -> Vec<Value> {
                files.iter().map(|file| file.entry.clone()).collect()
            };
            if entries(&files::directory(&copy)?) != entries(&captured) {
                return Err(Error::failed(
                    "Local skill copies differ; resolve them before sharing this skill",
                ));
            }
        }
    }
    Ok(Local {
        kind: "skill",
        source: "shared".into(),
        logical: name.clone(),
        title: name,
        files: captured,
        edited_at: None,
    })
}

fn instruction(root: &Path, path: &Path, relative: &str) -> Result<Local> {
    files::check_existing_directory(root, path.parent().ok_or("Missing parent folder")?)?;
    if !git::not_ignored(root, relative)? {
        return Err(Error::failed(format!(
            "Git ignores {relative}, so it isn't a project instruction file."
        )));
    }
    Ok(Local {
        kind: "memory",
        source: "shared".into(),
        logical: format!("instructions/{relative}"),
        title: relative.to_owned(),
        files: vec![files::capture_file(path, "content.md")?],
        edited_at: None,
    })
}

fn plan(root: &Path, path: &Path, source: &str, inside: &str) -> Result<Local> {
    files::check_existing_directory(root, path.parent().ok_or("Missing parent folder")?)?;
    if !inside.to_ascii_lowercase().ends_with(".md") {
        return Err(Error::failed("Plans are Markdown files ending in .md."));
    }
    let bytes = fs::read(path)
        .map_err(|error| Error::failed(format!("Can't read {}: {error}", display(path))))?;
    let entry = resources::plan_content(&bytes)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "Plan is not UTF-8")?;
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Plan");
    Ok(Local {
        kind: "plan",
        source: source.into(),
        logical: format!("{source}/files/{inside}"),
        title: resources::plan_title(text, stem),
        files: vec![Captured { entry, bytes }],
        edited_at: None,
    })
}

fn claude_memory(path: &Path, relative: &str) -> Result<Local> {
    if !relative.ends_with(".md") {
        return Err(Error::failed("Claude memory files end in .md."));
    }
    let before = fs::metadata(path).ok();
    let captured = files::capture_file(path, "content.md")?;
    let after = fs::metadata(path).ok();
    // Mirrors `memory_upload_review::verified_edit_time`: the time counts only
    // when the file didn't change while it was read.
    let edited_at = match (before, after) {
        (Some(before), Some(after))
            if before.len() == after.len()
                && before.modified().ok() == after.modified().ok()
                && after.len() == captured.bytes.len() as u64 =>
        {
            after
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .and_then(|time| i64::try_from(time.as_millis()).ok())
                .filter(|time| *time > 0)
        }
        _ => None,
    };
    Ok(Local {
        kind: "memory",
        source: "claude".into(),
        logical: format!("claude/{relative}"),
        title: relative.to_owned(),
        files: vec![captured],
        edited_at,
    })
}

/// The default places Claude Code keeps memory for a checkout: the native
/// folder (`indexer::ClaudeMemory::resolve` without managed or project
/// settings) and the legacy one (`indexer::legacy_claude_memory`).
pub fn claude_memory_directories(root: &Path) -> Result<Vec<PathBuf>> {
    let root = paths::canonical(root).map_err(|error| error.to_string())?;
    let home = layout::claude_home()?;
    let custom = std::env::var_os("CLAUDE_CONFIG_DIR")
        .and_then(|_| std::env::var_os("CLAUDE_CODE_PROJECT_DIR_NAME"))
        .filter(|name| {
            let path = Path::new(name);
            path.components().count() == 1
                && matches!(
                    path.components().next(),
                    Some(std::path::Component::Normal(_))
                )
        });
    let native = match custom {
        Some(name) => home.join("projects").join(name).join("memory"),
        None => home
            .join("projects")
            .join(claude_project_name(&memory_root(&root), true))
            .join("memory"),
    };
    let legacy_native = root.to_string_lossy().chars().count() > 255;
    let legacy = home
        .join("projects")
        .join(claude_project_name(&root, legacy_native))
        .join("memory");
    Ok(if legacy == native {
        vec![native]
    } else {
        vec![native, legacy]
    })
}

/// Mirrors `indexer::claude_memory_root` for a checkout: the main checkout
/// of a linked worktree, or the checkout itself.
fn memory_root(root: &Path) -> PathBuf {
    git::main_checkout(root).unwrap_or_else(|| root.to_path_buf())
}

/// Mirrors the folder name in `indexer::claude_memory_for`.
pub fn claude_project_name(project: &Path, native_encoding: bool) -> String {
    let path = project.to_string_lossy();
    let mut encoded = if native_encoding {
        path.encode_utf16()
            .map(|c| {
                u8::try_from(c)
                    .ok()
                    .filter(u8::is_ascii_alphanumeric)
                    .map_or('-', char::from)
            })
            .collect::<String>()
    } else {
        path.replace(|c: char| !c.is_ascii_alphanumeric(), "-")
    };
    if native_encoding && encoded.len() > 200 {
        let mut hash = path
            .encode_utf16()
            .fold(0i32, |hash, c| {
                hash.wrapping_mul(31).wrapping_add(i32::from(c))
            })
            .unsigned_abs();
        let mut digits = Vec::new();
        loop {
            digits.push(char::from_digit(hash % 36, 36).expect("base 36 digit"));
            hash /= 36;
            if hash == 0 {
                break;
            }
        }
        encoded.truncate(200);
        encoded.push('-');
        encoded.extend(digits.into_iter().rev());
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::Snapshot;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../tests/fixtures/share-payload.json")).unwrap()
    }

    fn kind(name: &str) -> &'static str {
        match name {
            "memory" => "memory",
            "skill" => "skill",
            _ => "plan",
        }
    }

    /// The payload, its ID and both hashes match what the app's own code
    /// produced for the same items (see the fixture's `generatedFrom`).
    #[test]
    fn payloads_match_the_app() {
        let fixture = fixture();
        let project = fixture["projectId"].as_str().unwrap();
        let source = fixture["sourceId"].as_str();
        for case in fixture["cases"].as_array().unwrap() {
            let shape = &case["local"];
            let files = shape["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| Captured {
                    entry: entry.clone(),
                    bytes: case["contents"][entry["path"].as_str().unwrap()]
                        .as_str()
                        .unwrap()
                        .as_bytes()
                        .to_vec(),
                })
                .collect();
            let local = Local {
                kind: kind(shape["kind"].as_str().unwrap()),
                source: shape["source"].as_str().unwrap().into(),
                logical: shape["logicalPath"].as_str().unwrap().into(),
                title: shape["title"].as_str().unwrap().into(),
                files,
                edited_at: None,
            };
            let existing = case["existingRevision"].as_u64().map(|revision| {
                json!({"resourceId":shape["resourceId"],"kind":shape["kind"],"logicalPath":shape["logicalPath"],"sourceId":source,"revision":revision})
            });
            let snapshot = Snapshot {
                resources: existing.into_iter().collect(),
                governed: false,
                held_memory: Default::default(),
            };
            let sources: Vec<String> =
                serde_json::from_value(case["exposedSources"].clone()).unwrap();
            let resource = resource(project, source, &local, &snapshot, &sources);
            assert_eq!(resource, case["resource"]);
            let base = snapshot
                .get(resource["resourceId"].as_str().unwrap())
                .and_then(|existing| existing["revision"].as_u64())
                .unwrap_or(0);
            let id = resources::change_id(
                fixture["account"].as_str().unwrap(),
                fixture["service"].as_str().unwrap(),
                project,
                &resource,
                base,
            );
            assert_eq!(id, case["changeId"]);
            let change = resources::change(
                &id,
                project,
                fixture["device"].as_str().unwrap(),
                base,
                &resource,
            );
            assert_eq!(change.to_string(), case["change"]);
            assert_eq!(resources::payload_hash(&change, false), case["payloadHash"]);
            assert_eq!(
                resources::payload_hash(&change, true),
                case["approvalPayloadHash"]
            );
        }
    }

    fn git_checkout(root: &Path) {
        let status = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(root)
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// Files on disk are read into the same local shape the app's discovery builds.
    #[test]
    fn files_are_read_like_the_app() {
        crate::testing::with_home(|home| {
            let fixture = fixture();
            let checkout = tempfile::tempdir().unwrap();
            let root = paths::canonical(checkout.path()).unwrap();
            git_checkout(&root);
            let place = |relative: &str, text: &str, executable: bool| {
                let path = root.join(relative);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, text).unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = if executable { 0o755 } else { 0o644 };
                    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
                }
                #[cfg(not(unix))]
                let _ = executable;
            };
            let memory = claude_memory_directories(&root).unwrap()[0].clone();
            assert!(memory.starts_with(home.join(".claude/projects")));
            for case in fixture["cases"].as_array().unwrap() {
                let shape = &case["local"];
                let logical = shape["logicalPath"].as_str().unwrap();
                let contents = &case["contents"];
                let (path, folder) = match shape["kind"].as_str().unwrap() {
                    "skill" => {
                        for file in shape["files"].as_array().unwrap() {
                            let name = file["path"].as_str().unwrap();
                            place(
                                &format!(".claude/skills/{logical}/{name}"),
                                contents[name].as_str().unwrap(),
                                file["executable"] == true,
                            );
                        }
                        (root.join(".claude/skills").join(logical), true)
                    }
                    "plan" => {
                        let source = shape["source"].as_str().unwrap();
                        let relative = logical.strip_prefix(&format!("{source}/files/")).unwrap();
                        let path = format!(".{source}/plans/{relative}");
                        place(&path, contents["content.md"].as_str().unwrap(), false);
                        (root.join(path), false)
                    }
                    _ if shape["source"] == "claude" => {
                        let relative = logical.strip_prefix("claude/").unwrap();
                        fs::create_dir_all(&memory).unwrap();
                        let path = memory.join(relative);
                        fs::write(&path, contents["content.md"].as_str().unwrap()).unwrap();
                        (path, false)
                    }
                    _ => {
                        let relative = logical.strip_prefix("instructions/").unwrap();
                        place(relative, contents["content.md"].as_str().unwrap(), false);
                        (root.join(relative), false)
                    }
                };
                let local = classify(&root, &path, folder).unwrap();
                let entries: Vec<Value> =
                    local.files.iter().map(|file| file.entry.clone()).collect();
                assert_eq!(local.kind, shape["kind"]);
                assert_eq!(local.source, shape["source"].as_str().unwrap());
                assert_eq!(local.logical, logical);
                assert_eq!(local.title, shape["title"].as_str().unwrap());
                if cfg!(unix) {
                    assert_eq!(json!(entries), shape["files"]);
                }
            }
            // A different copy of the skill for the other tool stops the share.
            place(".agents/skills/review/SKILL.md", "Something else\n", false);
            assert!(classify(&root, &root.join(".claude/skills/review"), true)
                .unwrap_err()
                .message
                .contains("copies differ"));
            assert!(classify(&root, &root.join("README.md"), false).is_err());
        });
    }

    /// A source that names the item through others is left out, and items
    /// that name each other but not the item don't stop the walk.
    #[test]
    fn sources_that_name_the_item_are_found_through_others() {
        let item = |id: &str, sources: &[&str]| json!({"resourceId":id,"contextSources":sources});
        let snapshot = Snapshot {
            resources: vec![
                item("a", &["b"]),
                item("b", &["a"]),
                item("c", &["d"]),
                item("d", &["e"]),
                item("e", &["shared"]),
            ],
            governed: false,
            held_memory: Default::default(),
        };
        let mut resource = json!({"resourceId":"shared","contextSources":["a","c","f"]});
        keep_sources(&mut resource, &snapshot, false).unwrap();
        assert_eq!(resource["contextSources"], json!(["a", "f"]));
        let mut resource = json!({"resourceId":"shared","contextSources":["a","c","f"]});
        let error = keep_sources(&mut resource, &snapshot, true).unwrap_err();
        assert!(error.message.contains("“c”"), "{}", error.message);
    }

    /// A pulled item that a share can't name stops a governed share only
    /// where it could count as a source: a skill, a memory, or an instruction
    /// file the app reads in the current folder or one above it.
    #[test]
    fn only_items_that_could_count_are_missed() {
        let root = Path::new("/work/app");
        for (cwd, path, counts) in [
            ("src", ".agents/skills/review", true),
            ("src", ".claude/skills/review", true),
            ("src", ".thencee/memory/resources/a/content.md", true),
            ("src", "AGENTS.md", true),
            ("src", "src/CLAUDE.md", true),
            ("src", "docs/CLAUDE.md", false),
            ("src", "src/vendor/AGENTS.md", false),
            ("src", ".claude/plans/next.md", false),
            ("src", ".thencee/plans/next.md", false),
            // The app doesn't read instruction files in vendored code.
            ("vendor/lib", "AGENTS.md", true),
            ("vendor/lib", "vendor/AGENTS.md", false),
        ] {
            assert_eq!(could_count(root, &root.join(cwd), path), counts, "{path}");
        }
    }

    #[test]
    fn claude_folder_names_match_the_app() {
        assert_eq!(
            claude_project_name(Path::new("/Users/me/code/my_app"), true),
            "-Users-me-code-my-app"
        );
        assert_eq!(
            claude_project_name(Path::new("/Users/me/code/café"), false),
            "-Users-me-code-caf-"
        );
        // UTF-16 units: é is one unit, so one dash either way.
        assert_eq!(
            claude_project_name(Path::new("/Users/me/code/café"), true),
            "-Users-me-code-caf-"
        );
        let long = format!("/{}", "a".repeat(250));
        let name = claude_project_name(Path::new(&long), true);
        assert!(name.starts_with(&format!("-{}", "a".repeat(199))));
        assert_eq!(name.as_bytes()[200], b'-');
    }

    #[test]
    fn memory_paths_add_conflict_rules_only_for_learned_memory() {
        let caps = json!({"memoryHold":1});
        let memory =
            json!({"resource":{"kind":"memory","logicalPath":"knowledge/a.md","deleted":false}});
        assert_eq!(
            selected_path(&caps, &memory, Some(1700000000000)),
            "/v2/sharing/selected?memoryDecision=2&memoryConflict=newest&memoryEditedAtMs=1700000000000"
        );
        let instruction = json!({"resource":{"kind":"memory","logicalPath":"instructions/AGENTS.md","deleted":false}});
        assert_eq!(
            selected_path(&caps, &instruction, Some(1)),
            "/v2/sharing/selected?memoryDecision=2"
        );
        assert_eq!(
            selected_path(&json!({}), &memory, Some(1)),
            "/v2/sharing/selected?memoryDecision=1"
        );
    }

    #[test]
    fn reviews_map_to_outcomes() {
        let mut result = json!({"status":"approval_required"});
        apply_review_outcome(&mut result, &json!({"status":"stale"})).unwrap();
        assert_eq!(result["status"], "review_closed");
        assert!(apply_review_outcome(&mut result, &json!({"status":"odd"})).is_err());
        let change = json!({"id":"c","projectId":"p","resource":{"kind":"memory","resourceId":"r","logicalPath":"knowledge/r.md","deleted":false}});
        let held = json!({"status":"held","receipt":{"memoryDecision":{"requestId":"c","status":"held"},"event":{"resource":{"kind":"memory","projectId":"p","resourceId":"r"}}}});
        assert_eq!(outcome(&change, &held).unwrap(), "held");
        let approved = json!({"status":"published","receipt":{"memoryDecision":{"requestId":"c","status":"approved"},"event":{"resource":{"kind":"memory","projectId":"p","resourceId":"r"}}}});
        assert_eq!(outcome(&change, &approved).unwrap(), "published");
        assert_eq!(
            outcome(&change, &json!({"status":"conflict"})).unwrap(),
            "conflict"
        );
    }

    /// A skill that an older app shared with Finder's metadata is the same
    /// skill as its local copy, which never holds it.
    #[test]
    fn shared_skills_are_compared_without_operating_system_metadata() {
        let file = |path: &str, hash: &str| json!({"path":path,"hash":hash,"executable":false});
        let local = json!({"kind":"skill","files":[file("SKILL.md","a")]});
        let shared = json!({"kind":"skill","files":[
            file(".DS_Store","b"), file("SKILL.md","a"), file("__MACOSX/._SKILL.md","c"),
        ]});
        assert!(same_files(&shared, &local));
        let edited = json!({"kind":"skill","files":[file(".DS_Store","b"), file("SKILL.md","d")]});
        assert!(!same_files(&edited, &local));
        // Only metadata is nothing to compare.
        let metadata = json!({"kind":"skill","files":[file(".DS_Store","b")]});
        assert!(!same_files(&metadata, &json!({"kind":"skill","files":[]})));
    }
}
