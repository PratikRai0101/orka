//! Delivers the signed-in account's Only me memories and skills to each
//! machine it signs in on, so an item saved on one machine reaches the
//! assistants on the others.
//!
//! A complete listing of the account's items drives delivery, and each write
//! checks the account first. A memory joins its project's prompt context with
//! the Only me label, and stays out of the checkout. A skill installs into
//! the project's checkout as a Team skill does, under the script rule: a
//! version whose scripts this machine hasn't approved waits, and the previous
//! one stays. Delivery stops while the account keeps assistants and thencee
//! from reading its Only me items, and what the listing no longer holds leaves
//! again. It removes only the copies it installed that nobody changed since.
//! A record of the copies in each folder, kept where Git never carries it,
//! keeps every account and profile on the machine from sharing them with its
//! team.
//!
//! The team wins a collision. An item the team holds under the same ID, a
//! skill whose folder a Team skill uses, and a folder delivery didn't install,
//! such as the skill on the machine that saved it, stay as they are.

use super::{check_account, ACCOUNT_CHANGED, ITEMS, SETTINGS};
use crate::{
    db::{self, Result},
    git_artifacts::{self, Excludes, ProtectionError},
    indexer, memory_context,
    onboarding::discovery,
    packages, projects, sources, sync,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::Connection;
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

/// A project's delivered memories, under `{MEMORIES}:{project}`.
const MEMORIES: &str = "only-me-memories";
/// The most memories, newest first, and the largest one a project receives.
const MEMORY_ITEMS: usize = 128;
const MEMORY_BYTES: usize = 64 * 1024;
/// The skill copies delivery installed on this machine, for every account of
/// the profile, so a sync of another account removes them too.
const SKILLS: &str = "only-me-skills.json";
const SKILLS_LOCK: &str = "only-me-skills.lock";
/// How records of delivered copies name this profile.
const PROFILE: &str = "only-me-profile";
const SKILL_FOLDERS: [&str; 2] = [".agents/skills", ".claude/skills"];
/// Each folder delivery installs skills into has a record of the copies
/// there, for every profile on this machine: a profile without them in its
/// ledger, such as thencee's engine, leaves them out of Team sharing too. A
/// checkout keeps it in its Git directory, which Git never carries, and a
/// folder outside Git in `.orka/only-me`. A folder that becomes a checkout
/// keeps the record it had until the next write moves it into the Git
/// directory, and every profile reads both meanwhile. Each copy, by its folder
/// relative to the checkout or folder, names its item and the profile that
/// installed it.
const GIT_RECORD: &str = "info/orka-only-me.json";
const RECORD: &str = ".orka/only-me";
const RECORD_FILE: &str = "copies.json";
/// A folder whose record can't be read keeps every skill there out of Team
/// sharing, gets no copy, and keeps its record as it is: rewriting it would
/// lose the copies other profiles recorded. The error goes on to say where the
/// record is.
pub(crate) const UNREADABLE_RECORD: &str =
    "Thencee can’t read its record of the Only me skills in this folder, so it holds back the skills there.";

/// `UNREADABLE_RECORD` for the record at `location`: its file, or the `.git`
/// of a checkout whose Git folder can't be found.
fn unreadable(location: &Path) -> String {
    format!(
        "{UNREADABLE_RECORD} The record is in {}.",
        location.display()
    )
}

/// A skill that failed to arrive, as `{project}:{FAILED}:{item}:{title}` in
/// errors. The Sync panel heads the row with the title.
const FAILED: &str = "only-me-skill";
/// The account's skills whose version with scripts this machine doesn't
/// install yet, as nothing approves scripts in Only me skills. The Sync panel
/// notes them, and they are no sync issue.
const HELD: &str = "only-me-held";
/// How Hosted MCP labels an Only me block in project context.
pub(crate) const LABEL: &str = "Only me: visible only to you. Don't quote it into Team items.";

fn scope(owner: &str, origin: &str) -> Value {
    json!([owner, origin.trim_end_matches('/')])
}

/// The account and service `db` belongs to, as delivery records them.
fn signed_in(db: &Connection) -> Result<Value> {
    let (user, config) = (db::get(db, "user")?, db::get(db, "config")?);
    Ok(match (user.as_str(), config["apiUrl"].as_str()) {
        (Some(owner), Some(origin)) => scope(owner, origin),
        _ => Value::Null,
    })
}

/// Whether the service refused this sign-in its Only me items, as it does for
/// thencee while the account pauses their use.
pub(crate) fn refused(error: &str) -> bool {
    sync::SyncError(error).status() == Some(403)
}

/// The account's Only me memories delivered to a project, for its prompt
/// context. Each is labelled `onlyMe`.
pub(crate) fn memories(db: &Connection, project: &Value) -> Result<Vec<memory_context::Entry>> {
    let id = project["id"].as_str().ok_or("Missing project")?;
    let delivered = db::get(db, &format!("{MEMORIES}:{id}"))?;
    if delivered.is_null() || delivered["scope"] != signed_in(db)? {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for item in delivered["items"].as_array().into_iter().flatten() {
        let (Some(item_id), Some(text)) = (item["id"].as_str(), item["text"].as_str()) else {
            continue;
        };
        if team_holds(db, id, item_id)? {
            continue;
        }
        entries.push(memory_context::Entry {
            resource: json!({
                "resourceId":item_id,"kind":"memory","title":item["title"],
                "revision":item["revision"],"onlyMe":true,
                "files":[{"hash":db::digest(text.as_bytes())}],
            }),
            text: text.to_owned(),
            fingerprint: String::new(),
        });
    }
    Ok(entries)
}

fn team_holds(db: &Connection, project: &str, id: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM resources WHERE project=?1 AND id=?2
            AND coalesce(json_extract(value,'$.deleted'),0)=0)",
        rusqlite::params![project, id],
        |row| row.get(0),
    )
    .map_err(|error| error.to_string())
}

/// Brings this machine in line with a complete listing of the account's Only
/// me items. A sign-in the service refuses them gets none.
pub(crate) async fn deliver(owner: &str, origin: &str, items: &[Value]) -> Result<()> {
    match deliver_listed(owner, origin, items).await {
        Err(error) if refused(&error) => withdraw(owner, origin),
        result => result,
    }
}

async fn deliver_listed(owner: &str, origin: &str, items: &[Value]) -> Result<()> {
    let projects = projects_here(&check_account(owner, origin)?)?;
    let listed: Vec<&Value> = items
        .iter()
        .filter(|item| {
            matches!(item["kind"].as_str(), Some("memory" | "skill"))
                && item["projectId"]
                    .as_str()
                    .is_some_and(|id| projects.contains_key(id))
        })
        .collect();
    if listed.is_empty() {
        return withdraw(owner, origin);
    }
    // Assistants and thencee use Only me items only while the account allows it.
    let asked = db::now();
    let settings = sync::api_at(owner, origin, "GET", SETTINGS, None).await?;
    if settings["allowMcpRead"] != true {
        return withdraw(owner, origin);
    }
    // Reads were allowed again since this Mac paused them. A pause recorded
    // since the sync asked stays, in the same statement.
    check_account(owner, origin)?
        .execute(
            "DELETE FROM meta WHERE key=?1 AND json_extract(value,'$')<?2",
            [PAUSED, asked.as_str()],
        )
        .map_err(|error| error.to_string())?;
    let memories = deliver_memories(owner, origin, &projects, &listed, &asked).await;
    if paused_since(&check_account(owner, origin)?, &asked)? {
        return memories;
    }
    // A memory that fails to arrive holds back no skill.
    let original = read_ledger()?;
    let mut ledger = original.clone();
    let delivered = deliver_skills(owner, origin, &projects, &listed, &mut ledger).await;
    // An account that signed out since took its copies away, and the ledger
    // stays as that left it.
    let _held = hold()?;
    check_account(owner, origin)?;
    write_ledger(&original, &ledger)?;
    delivered.and(memories)
}

/// The active projects delivery reaches. A thencee engine reaches its own.
fn projects_here(db: &Connection) -> Result<BTreeMap<String, Value>> {
    let own = crate::host::get().standalone_project();
    Ok(db::rows(
        db,
        &format!("SELECT value FROM projects WHERE {}", projects::ACTIVE),
        &[],
    )?
    .into_iter()
    .filter_map(|project| Some((project["id"].as_str()?.to_owned(), project)))
    .filter(|(id, _)| own.is_none_or(|own| own == id))
    .collect())
}

/// The connected folders of the projects delivery reaches. A change to them
/// has the account's items listed again, so a folder connected since the last
/// listing gets its skills at the next sync.
pub(crate) fn folders(db: &Connection) -> Result<Value> {
    let mut folders: Vec<Value> = projects_here(db)?
        .values()
        .flat_map(sources::views)
        .filter(|view| view["path"].is_string())
        .map(|view| json!([view["id"], view["sourceId"], view["path"]]))
        .collect();
    folders.sort_by_key(Value::to_string);
    Ok(json!(folders))
}

async fn deliver_memories(
    owner: &str,
    origin: &str,
    projects: &BTreeMap<String, Value>,
    listed: &[&Value],
    asked: &str,
) -> Result<()> {
    let scope = scope(owner, origin);
    let mut delivered = BTreeMap::new();
    for project in projects.keys() {
        let previous = db::get(
            &check_account(owner, origin)?,
            &format!("{MEMORIES}:{project}"),
        )?;
        let known: BTreeMap<&str, &Value> = if previous["scope"] == scope {
            previous["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| Some((item["id"].as_str()?, item)))
                .collect()
        } else {
            BTreeMap::new()
        };
        let mut items = Vec::new();
        // The listing is newest first.
        for item in listed
            .iter()
            .filter(|item| item["kind"] == "memory" && item["projectId"] == project.as_str())
            .take(MEMORY_ITEMS)
        {
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            match known.get(id) {
                Some(known) if known["revision"] == item["revision"] => {
                    items.push((*known).clone());
                }
                _ => items.extend(read_memory(owner, origin, project, id).await?),
            }
        }
        if !items.is_empty() {
            delivered.insert(project.clone(), items);
        }
    }
    // An account change waits until the memories are stored and then clears
    // them, or goes first, and they aren't stored.
    let _held = hold()?;
    let db = check_account(owner, origin)?;
    let tx = db
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    clear_memories(&tx)?;
    if paused_since(&tx, asked)? {
        return tx.commit().map_err(|error| error.to_string());
    }
    for (project, items) in delivered {
        db::set(
            &tx,
            &format!("{MEMORIES}:{project}"),
            &json!({"scope":scope,"items":items}),
        )?;
    }
    tx.commit().map_err(|error| error.to_string())
}

/// A listed item in full, or `None` when the service no longer has it.
async fn read(owner: &str, origin: &str, id: &str) -> Result<Option<Value>> {
    if uuid::Uuid::parse_str(id).is_err() {
        return Ok(None);
    }
    match sync::api_at(owner, origin, "GET", &format!("{ITEMS}/{id}"), None).await {
        Ok(item) => Ok(Some(item)),
        Err(error) if sync::SyncError(&error).status() == Some(404) => Ok(None),
        Err(error) => Err(error),
    }
}

/// A listed memory in full, or `None` when the service no longer has it or
/// it is too large to deliver.
async fn read_memory(owner: &str, origin: &str, project: &str, id: &str) -> Result<Option<Value>> {
    let Some(item) = read(owner, origin, id).await? else {
        return Ok(None);
    };
    Ok(item["content"]["text"]
        .as_str()
        .filter(|text| {
            item["id"] == id
                && item["kind"] == "memory"
                && item["projectId"] == project
                && text.len() <= MEMORY_BYTES
        })
        .map(|text| json!({"id":id,"title":item["title"],"revision":item["revision"],"text":text})))
}

/// When this Mac last paused the account's Only me reads.
const PAUSED: &str = "only-me-paused";

/// Records this Mac pausing or resuming the account's Only me reads. A pause
/// takes delivered memories out of prompts at once, and a sync that asked for
/// the setting before it delivers nothing more.
pub(crate) fn set_paused(db: &Connection, paused: bool) -> Result<()> {
    if !paused {
        return db::set(db, PAUSED, &Value::Null);
    }
    let tx = db
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    db::set(&tx, PAUSED, &json!(db::now()))?;
    clear_memories(&tx)?;
    tx.commit().map_err(|error| error.to_string())
}

/// Whether this Mac paused the account's reads since a sync `asked` for the
/// setting.
fn paused_since(db: &Connection, asked: &str) -> Result<bool> {
    Ok(db::get(db, PAUSED)?
        .as_str()
        .is_some_and(|paused| paused >= asked))
}

fn clear_memories(db: &Connection) -> Result<()> {
    db.execute(
        "DELETE FROM meta WHERE key LIKE ?1",
        [format!("{MEMORIES}:%")],
    )
    .map(drop)
    .map_err(|error| error.to_string())
}

fn clear_failures(db: &Connection) -> Result<()> {
    db.execute(
        "DELETE FROM errors WHERE source LIKE ?1",
        [format!("%:{FAILED}:%")],
    )
    .map_err(|error| error.to_string())?;
    db::set(db, HELD, &Value::Null)
}

/// The account's skills this machine holds back, each with its project and
/// whether an earlier version stays installed.
pub(crate) fn held(db: &Connection) -> Result<Value> {
    let held = db::get(db, HELD)?;
    if held.is_null() || held["scope"] != signed_in(db)? {
        return Ok(json!([]));
    }
    Ok(held["items"].clone())
}

/// The skill title in a source that records a failed delivery.
pub(crate) fn failed_skill(source: &str) -> Option<&str> {
    let (_, item) = source.split_once(&format!(":{FAILED}:"))?;
    item.split_once(':').map(|(_, title)| title)
}

/// Why a listed skill didn't arrive, as a person reads it.
fn didnt_arrive(error: &str) -> String {
    if let Some(location) = error.strip_prefix(UNREADABLE_RECORD) {
        return format!("Thencee can’t read its record of the Only me skills in this folder, so it doesn’t install this one.{location}");
    }
    match error {
        "Skill exceeds size limits" => "This Only me skill is larger than Thencee can install.",
        "Skill is missing SKILL.md" => {
            "This Only me skill has no SKILL.md, so Thencee can’t install it."
        }
        error if error == packages::env_file_error() => {
            "This Only me skill holds a secrets file, which Thencee doesn’t install."
        }
        _ => "Thencee couldn’t install this Only me skill on this Mac.",
    }
    .to_owned()
}

/// Installs the listed skills, and removes the copies delivery installed that
/// the account no longer keeps here. A skill that fails to arrive, or whose
/// scripts wait for approval, keeps what it had and says so until a later
/// listing delivers it.
async fn deliver_skills(
    owner: &str,
    origin: &str,
    projects: &BTreeMap<String, Value>,
    listed: &[&Value],
    ledger: &mut Map<String, Value>,
) -> Result<()> {
    let scope = scope(owner, origin);
    let mut kept = BTreeSet::new();
    let mut held = Vec::new();
    let mut failures = Vec::new();
    for item in listed.iter().filter(|item| item["kind"] == "skill") {
        let (Some(id), Some(project)) = (
            item["id"].as_str(),
            item["projectId"].as_str().and_then(|id| projects.get(id)),
        ) else {
            continue;
        };
        let source = format!(
            "{}:{FAILED}:{id}:{}",
            project["id"].as_str().unwrap_or_default(),
            item["title"].as_str().unwrap_or_default()
        );
        match deliver_skill(owner, origin, &scope, project, item, ledger).await {
            Ok(true) => {
                kept.insert(id.to_owned());
                if let Some(entry) = ledger.get(id).filter(|entry| entry["held"].is_object()) {
                    held.push(json!({
                        "projectId":project["id"],"id":id,"title":item["title"],
                        "installed":entry["revision"].is_u64(),
                    }));
                }
            }
            Ok(false) => {}
            Err(error)
                if sync::temporary_service_failure(&error)
                    || sync::signed_out(&error)
                    || refused(&error)
                    || error == ACCOUNT_CHANGED
                    || error == crate::host::CHECKOUT_CHANGED =>
            {
                return Err(error);
            }
            Err(error) => {
                if ledger.contains_key(id) {
                    kept.insert(id.to_owned());
                }
                eprintln!("Thencee Only me delivery: {error}");
                failures.push((source, didnt_arrive(&error)));
            }
        }
    }
    crate::host::get().check_checkout()?;
    let lock = hold()?;
    let db = check_account(owner, origin)?;
    let swept = sweep(&db, &scope, &kept, ledger);
    exclude_copies(ledger);
    drop(lock);
    clear_failures(&db)?;
    for (source, error) in failures {
        sync::record_result(&db, &source, Err(error))?;
    }
    if !held.is_empty() {
        db::set(&db, HELD, &json!({"scope":scope,"items":held}))?;
    }
    swept
}

/// Delivers one listed skill, and returns whether this machine keeps the copy
/// delivery has for it.
async fn deliver_skill(
    owner: &str,
    origin: &str,
    scope: &Value,
    project: &Value,
    item: &Value,
    ledger: &mut Map<String, Value>,
) -> Result<bool> {
    let id = item["id"].as_str().ok_or("Missing Only me item")?;
    let (Some(listed), Some((view, name))) = (item["revision"].as_u64(), placement(project, item))
    else {
        return Ok(false);
    };
    let project_id = view["id"].as_str().ok_or("Missing project")?;
    let root = PathBuf::from(view["path"].as_str().ok_or("Connect a folder")?);
    let paths: Vec<PathBuf> = SKILL_FOLDERS
        .iter()
        .map(|folder| root.join(folder).join(&name))
        .collect();
    let entry = match ledger.get(id) {
        // Another account's copy stays until that copy is removed.
        Some(entry) if entry["scope"] != *scope => return Ok(false),
        Some(entry) => entry.clone(),
        None => json!({}),
    };
    let db = check_account(owner, origin)?;
    if team_claims(&db, &view, id, &name, &paths)? {
        return Ok(false);
    }
    let ours = |path: &PathBuf| {
        entry["paths"]
            .as_array()
            .is_some_and(|known| known.contains(&json!(path)))
    };
    // A folder delivery didn't install stays as it is.
    let taken = || {
        paths
            .iter()
            .any(|path| !ours(path) && fs::symlink_metadata(path).is_ok())
    };
    if taken() {
        return Ok(ledger.contains_key(id));
    }
    if entry["revision"] == listed {
        return Ok(true);
    }
    // A held version stays held until this machine approves its scripts.
    if let Some(fingerprint) = entry["held"]["fingerprint"].as_str() {
        if entry["held"]["revision"] == listed
            && !sync::shared_script_approval(&db, project_id, id, fingerprint)?
        {
            return Ok(true);
        }
    }
    let Some(full) = read(owner, origin, id).await? else {
        return Ok(false);
    };
    if full["id"] != id
        || full["kind"] != "skill"
        || full["projectId"] != project_id
        || full["title"] != name.as_str()
    {
        return Ok(false);
    }
    let revision = full["revision"].as_u64().ok_or("Missing skill revision")?;
    let files = skill_files(&full)?;
    let package = json!({ "files": files });
    let scripts = orka_sync::skill_scripts::resource_manifest(&package);
    let fingerprint =
        (!scripts.is_empty()).then(|| orka_sync::skill_scripts::fingerprint(&scripts));
    let mut record = entry.clone();
    record["scope"] = scope.clone();
    record["project"] = json!(project_id);
    record["root"] = json!(root);
    if record["paths"].is_null() {
        record["paths"] = json!([]);
    }
    if let Some(fingerprint) = &fingerprint {
        // The script rule: scripts this machine hasn't run before wait for its
        // approval, and the version installed before stays.
        if entry["scripts"] != *fingerprint
            && !sync::shared_script_approval(&db, project_id, id, fingerprint)?
        {
            record["held"] = json!({
                "revision":revision,"fingerprint":fingerprint,
                "scripts":scripts.keys().collect::<Vec<_>>(),
            });
            ledger.insert(id.to_owned(), record);
            return Ok(true);
        }
    }
    let known: Vec<&str> = [entry["hash"].as_str(), entry["pending"].as_str()]
        .into_iter()
        .flatten()
        .collect();
    crate::host::get().check_checkout()?;
    sources::validate(&view)?;
    // An account change waits until the copy is in place and then takes it
    // away, or goes first, and the copy doesn't arrive.
    let lock = hold()?;
    check_account(owner, origin)?;
    // The folders are checked again now that no other pass changes them, so
    // one made while the item was read or the lock awaited stays too. A copy
    // changed on this machine since delivery installed it stays as it is.
    if taken() {
        return Ok(ledger.contains_key(id));
    }
    if paths
        .iter()
        .any(|path| fs::symlink_metadata(path).is_ok() && !unchanged(path, &root, &known))
    {
        return Ok(true);
    }
    if let Some((checkout, mut excludes)) = excludes(&root)? {
        let mut added = Vec::new();
        for path in &paths {
            let relative = path
                .strip_prefix(&checkout)
                .map_err(|error| error.to_string())?;
            let protected = excludes.protect(&checkout, relative, false);
            if protected.is_ok() {
                if !ours(path) {
                    added.push(relative);
                }
                continue;
            }
            // Git would offer the copy for a commit, so it isn't delivered, and
            // the rules added for it go again.
            for relative in added {
                if !copy_elsewhere(&checkout, relative) {
                    excludes.release(relative)?;
                }
            }
            return match protected {
                Err(ProtectionError::Failed(error)) => Err(error),
                _ => Ok(ledger.contains_key(id)),
            };
        }
    } else if indexer::has_git_repository(&root) {
        // A repository Orka keeps no exclude rules for, such as a home folder
        // kept in Git, gets a copy only where Git already ignores it.
        for path in &paths {
            if !git_artifacts::ignored(&root, path)? {
                return Ok(ledger.contains_key(id));
            }
        }
    }
    // Recorded before the files change, so an interrupted install still
    // counts as delivery's own.
    let hash = indexer::manifest_hash(&package["files"]);
    record["paths"] = json!(paths);
    record["pending"] = json!(hash);
    record["held"] = Value::Null;
    let previous = ledger.clone();
    ledger.insert(id.to_owned(), record.clone());
    // A folder whose record can't name the copy doesn't get it. Delivery
    // into other folders goes on.
    if let Some(error) = write_records(&previous, ledger)?.remove(&root) {
        *ledger = previous;
        return Err(error);
    }
    save_ledger(ledger)?;
    for path in &paths {
        packages::install(&root, path, &files)?;
    }
    drop(lock);
    record["revision"] = json!(revision);
    record["hash"] = json!(hash);
    record["pending"] = Value::Null;
    record["scripts"] = json!(fingerprint);
    ledger.insert(id.to_owned(), record);
    crate::codex_skills::queue(&db, &view, true)?;
    Ok(true)
}

/// The connected repository of the project where an Only me skill belongs,
/// and its folder name: the repository whose skill of that name has the
/// item's ID, as on the machine that saved it.
fn placement(project: &Value, item: &Value) -> Option<(Value, String)> {
    let id = item["id"].as_str()?;
    let name = item["title"].as_str()?;
    if name.starts_with('.') || name.contains(['/', '\\']) || packages::safe_relative(name).is_err()
    {
        return None;
    }
    sources::views(project)
        .into_iter()
        .find(|view| {
            view["path"].is_string()
                && sources::resource_id(view, "skill", name).is_ok_and(|candidate| candidate == id)
        })
        .map(|view| (view, name.to_owned()))
}

/// Whether the team holds an item under this ID or a skill in this folder, or
/// a Team skill installed here uses one of the folders.
fn team_claims(
    db: &Connection,
    view: &Value,
    id: &str,
    name: &str,
    paths: &[PathBuf],
) -> Result<bool> {
    let claimed: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM resources WHERE project=?1
                AND coalesce(json_extract(value,'$.deleted'),0)=0
                AND (id=?2 OR (json_extract(value,'$.kind')='skill'
                  AND json_extract(value,'$.logicalPath')=?3
                  AND coalesce(json_extract(value,'$.sourceId'),'')=?4)))",
            rusqlite::params![
                view["id"].as_str().ok_or("Missing project")?,
                id,
                name,
                view["sourceId"].as_str().unwrap_or_default(),
            ],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if claimed {
        return Ok(true);
    }
    for path in paths {
        if team_bound(db, path)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn team_bound(db: &Connection, path: &Path) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM bindings b, json_each(b.value,'$.paths') p
            WHERE p.value=?1 AND coalesce(json_extract(b.value,'$.base.revision'),0)>0)",
        [path.to_str().ok_or("Invalid skill folder")?],
        |row| row.get(0),
    )
    .map_err(|error| error.to_string())
}

/// An Only me skill's files, saved for an install to read, under the limits
/// of a shared skill.
fn skill_files(item: &Value) -> Result<Vec<Value>> {
    const LIMITS: &str = "Skill exceeds size limits";
    let listed = item["content"]["files"]
        .as_array()
        .ok_or("Missing skill files")?;
    if listed.len() > 200 {
        return Err(LIMITS.into());
    }
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    let mut total = 0;
    for file in listed {
        let path = packages::portable_relative(&packages::safe_relative(
            file["path"].as_str().ok_or("Missing skill file path")?,
        )?)?;
        if !seen.insert(path.clone()) {
            return Err("Skill lists a file twice".into());
        }
        let content = file["content"]
            .as_str()
            .ok_or("Missing skill file content")?;
        let bytes = if file["encoding"] == "base64" {
            STANDARD
                .decode(content)
                .map_err(|_| "Unreadable skill file")?
        } else {
            content.as_bytes().to_vec()
        };
        total += bytes.len();
        if bytes.len() > 1_000_000 || total > 4_000_000 {
            return Err(LIMITS.into());
        }
        files.push(json!({
            "path":path,"hash":db::blob(&bytes)?,"size":bytes.len(),
            "executable":file["executable"] == true,
        }));
    }
    files.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    if !files.iter().any(|file| file["path"] == "SKILL.md") {
        return Err("Skill is missing SKILL.md".into());
    }
    packages::reject_env_files(&files)?;
    Ok(files)
}

/// Whether a skill folder still holds a version delivery installed there.
fn unchanged(path: &Path, root: &Path, known: &[&str]) -> bool {
    sync::live_hash(&json!({ "paths": [path] }), "skill", root)
        .is_ok_and(|hashes| hashes.iter().all(|hash| known.contains(&hash.as_str())))
}

/// The Git excludes of the checkout holding `root`. They keep a delivered
/// skill out of Git status, so it isn't committed by accident.
fn excludes(root: &Path) -> Result<Option<(PathBuf, Excludes)>> {
    let home = crate::worktrees::home()?;
    discovery::enclosing_checkout(root, &home)
        .map(|checkout| {
            let (_, common) = discovery::git_directories(&checkout)
                .ok_or("Cannot validate the skill folder's Git checkout")?;
            let excludes = Excludes::open(&common)?;
            Ok((checkout, excludes))
        })
        .transpose()
}

/// Gives each copy the ledger keeps the exclude rule it lacks, as when its
/// folder became a repository after the copy arrived. A copy Git tracks, or
/// can't leave out, stays as it is. A folder where that fails is noted, and
/// tried again at the next sync.
fn exclude_copies(ledger: &Map<String, Value>) {
    for entry in ledger.values() {
        let Some(root) = entry["root"].as_str().map(Path::new) else {
            continue;
        };
        let copies: Vec<&Path> = entry["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|path| path.as_str().map(Path::new))
            .filter(|path| fs::symlink_metadata(path).is_ok())
            .collect();
        if copies.is_empty() {
            continue;
        }
        if let Err(error) = exclude(root, &copies) {
            eprintln!("Thencee Only me delivery: {}: {error}", root.display());
        }
    }
}

/// Gives the copies the ledger keeps the record and exclude rules their
/// folders lack, as after a folder became a repository, was made one again,
/// or moved into or out of another since the copies arrived. Each full sync
/// does this first, whether or not it reaches the service, so from then on Git
/// and every profile on this machine leave the copies out. A profile that
/// delivered nothing takes no lock.
pub(crate) fn protect_copies() {
    if known_copies().is_empty() {
        return;
    }
    let protected = crate::host::get().check_checkout().and_then(|()| {
        let _held = hold()?;
        let ledger = read_ledger()?;
        for (root, error) in write_records(&ledger, &ledger)? {
            eprintln!("Thencee Only me delivery: {}: {error}", root.display());
        }
        exclude_copies(&ledger);
        Ok(())
    });
    if let Err(error) = protected {
        eprintln!("Thencee Only me delivery: {error}");
    }
}

/// Gives `copies`, in `root`, the exclude rules they lack.
fn exclude(root: &Path, copies: &[&Path]) -> Result<()> {
    let Some((checkout, mut excludes)) = excludes(root)? else {
        return Ok(());
    };
    for copy in copies {
        let relative = copy
            .strip_prefix(&checkout)
            .map_err(|error| error.to_string())?;
        if excludes.has(relative)? {
            continue;
        }
        if let Err(ProtectionError::Failed(error)) = excludes.protect(&checkout, relative, false) {
            return Err(error);
        }
    }
    Ok(())
}

/// Another working tree's record of delivered copies, `None` when it can't be
/// read, and that working tree, when it can be found.
type Elsewhere = (Option<Map<String, Value>>, Option<PathBuf>);

/// The records of the other working trees of the repository at `checkout`,
/// which share its Git excludes. `None` if they can't be listed.
fn records_elsewhere(checkout: &Path) -> Option<Vec<Elsewhere>> {
    let (own, common) = discovery::git_directories(checkout)?;
    let linked = discovery::worktree_admin_dirs(&common).ok()?;
    let records = std::iter::once(common.clone())
        .chain(linked)
        .filter(|directory| *directory != own)
        .map(|directory| {
            let tree = if directory == common {
                common
                    .parent()
                    .filter(|_| common.ends_with(".git"))
                    .map(Path::to_path_buf)
            } else {
                discovery::registered_checkout(&directory)
            };
            (record(&directory.join(GIT_RECORD)), tree)
        });
    Some(records.collect())
}

/// Whether another working tree sharing the Git excludes of `checkout` keeps
/// a delivered copy at `relative`, which the same rule leaves out of Git
/// there. A record that can't be read, or a working tree that can't be found,
/// counts.
fn copy_elsewhere(checkout: &Path, relative: &Path) -> bool {
    let Some(key) = relative.to_str() else {
        return true;
    };
    records_elsewhere(checkout).is_none_or(|records| {
        records.iter().any(|(record, tree)| {
            record.as_ref().is_none_or(|record| {
                record.contains_key(key)
                    && tree
                        .as_ref()
                        .is_none_or(|tree| fs::symlink_metadata(tree.join(relative)).is_ok())
            })
        })
    })
}

fn ledger_path() -> Result<PathBuf> {
    Ok(db::root()?.join(SKILLS))
}

/// Keeps delivery from changing the ledger, or the folders it names, while
/// held, in every process of the profile.
pub(crate) struct Held {
    _lock: fs::File,
}

/// Holds delivery back. Delivery holds it itself while it changes the ledger
/// or the folders it names, after checking the account, and an account change
/// while it withdraws and changes the account: no copy then arrives, and no
/// ledger is saved, for an account that has gone.
pub(crate) fn hold() -> Result<Held> {
    let root = db::root()?;
    let lock = lock_file(&root.join(SKILLS_LOCK), || {
        fs::create_dir_all(&root).map_err(|error| error.to_string())
    })?;
    Ok(Held { _lock: lock })
}

const DAMAGED: &str = "Unreadable record of delivered Only me skills";

/// The ledger as its file holds it.
fn ledger_file() -> Result<Map<String, Value>> {
    match fs::read(ledger_path()?) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(Value::Object(ledger)) => Ok(ledger),
            _ => Err(DAMAGED.into()),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(error.to_string()),
    }
}

/// The ledger, the only word on which delivery changes or removes a folder.
/// One that can't be read counts as delivering nothing: the copies it named
/// stay where they are, and their records keep them out of Team sharing.
fn read_ledger() -> Result<Map<String, Value>> {
    match ledger_file() {
        Err(error) if error == DAMAGED => Ok(Map::new()),
        ledger => ledger,
    }
}

/// The ledger as passes that check many items read it: a scan asks about each
/// item it finds, so the file is parsed again only once it changes. A ledger
/// that can't be read counts as delivering nothing there, and says so once;
/// the records of the copies still hold them back from the team.
fn known_copies() -> std::sync::Arc<Map<String, Value>> {
    type Stamp = (PathBuf, u64, std::time::SystemTime);
    type Read = (Option<Stamp>, std::sync::Arc<Map<String, Value>>);
    static LAST: std::sync::Mutex<Option<Read>> = std::sync::Mutex::new(None);
    let stamp = ledger_path().ok().and_then(|path| {
        let info = fs::metadata(&path).ok()?;
        Some((path, info.len(), info.modified().ok()?))
    });
    let mut last = LAST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((read, ledger)) = last.as_ref() {
        if *read == stamp && stamp.is_some() {
            return ledger.clone();
        }
    }
    let ledger = std::sync::Arc::new(ledger_file().unwrap_or_else(|error| {
        eprintln!("Thencee Only me delivery: {error}; treating it as empty");
        Map::new()
    }));
    *last = Some((stamp, ledger.clone()));
    ledger
}

/// Saves the ledger, after the record in each folder it or `previous` names,
/// so a copy is never missing from its record. A folder whose record can't be
/// written is noted, and written again with the next change. Meanwhile its
/// record holds back what it named, and no copy goes there.
fn write_ledger(previous: &Map<String, Value>, ledger: &Map<String, Value>) -> Result<()> {
    for (root, error) in write_records(previous, ledger)? {
        eprintln!("Thencee Only me delivery: {}: {error}", root.display());
    }
    save_ledger(ledger)
}

/// Writes the record in each folder `ledger` or `previous` names, with the
/// copies `ledger` has there. Returns the folders whose record couldn't be
/// written, with why; the others are written all the same.
fn write_records(
    previous: &Map<String, Value>,
    ledger: &Map<String, Value>,
) -> Result<BTreeMap<PathBuf, String>> {
    let me = profile()?;
    let roots: BTreeSet<&str> = previous
        .values()
        .chain(ledger.values())
        .filter_map(|entry| entry["root"].as_str())
        .collect();
    let mut failed = BTreeMap::new();
    for root in roots {
        let root = Path::new(root);
        let written = place(root).and_then(|place| {
            let before = copies_in(previous, &place, root, &me);
            write_record(
                &place,
                root,
                &me,
                &before,
                copies_in(ledger, &place, root, &me),
            )
        });
        if let Err(error) = written {
            failed.insert(root.to_path_buf(), error);
        }
    }
    Ok(failed)
}

/// Saves the ledger to its file.
fn save_ledger(ledger: &Map<String, Value>) -> Result<()> {
    if ledger_file().as_ref() == Ok(ledger) {
        return Ok(());
    }
    let path = ledger_path()?;
    if !ledger.is_empty() {
        return db::atomic(&path, Value::Object(ledger.clone()).to_string().as_bytes());
    }
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}

/// This profile, as records of delivered copies name it: a random ID kept
/// with its own data, which no one can work out from this machine's user or
/// folders. Passes that start at once keep the first ID written.
fn profile() -> Result<String> {
    let path = db::root()?.join(PROFILE);
    let kept = || {
        fs::read_to_string(&path)
            .ok()
            .and_then(|id| uuid::Uuid::parse_str(id.trim()).ok())
            .map(|id| id.to_string())
    };
    if let Some(id) = kept() {
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let mut staged = tempfile::NamedTempFile::new_in(path.parent().ok_or("Missing parent")?)
        .map_err(|error| error.to_string())?;
    std::io::Write::write_all(&mut staged, id.as_bytes()).map_err(|error| error.to_string())?;
    staged
        .as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    if staged.persist_noclobber(&path).is_ok() {
        return Ok(id);
    }
    match kept() {
        Some(id) => Ok(id),
        // A damaged ID is replaced. The copies the old one named stay out of
        // Team sharing, as another profile's.
        None => db::atomic(&path, id.as_bytes()).map(|_| id),
    }
}

/// Where the record of the copies delivered into a folder lives.
struct Place {
    file: PathBuf,
    /// The checkout, or the folder outside Git, that keys are relative to.
    base: PathBuf,
    /// Whether the record is in the checkout's Git directory.
    git: bool,
}

/// The place of the record for skill copies in `root`: the Git directory of
/// the working tree holding it, as Git finds it, so each worktree has its own
/// and keeps it when moved, or `.orka/only-me` in a folder outside Git.
fn place(root: &Path) -> Result<Place> {
    let Some(checkout) = git_checkout(root) else {
        return Ok(outside(root));
    };
    let (directory, _) = discovery::git_directories(checkout)
        .ok_or("Cannot validate the skill folder's Git checkout")?;
    Ok(Place {
        file: directory.join(GIT_RECORD),
        base: checkout.to_path_buf(),
        git: true,
    })
}

/// The checkout holding `root`: the nearest folder with a `.git`.
fn git_checkout(root: &Path) -> Option<&Path> {
    root.ancestors()
        .find(|folder| fs::symlink_metadata(folder.join(".git")).is_ok())
}

/// The place of the record for skill copies in `root` while it's outside Git.
fn outside(root: &Path) -> Place {
    Place {
        file: root.join(RECORD).join(RECORD_FILE),
        base: root.to_path_buf(),
        git: false,
    }
}

/// The copies the record `root` had outside Git names, now that it's in a
/// checkout, until the next write of the checkout's record moves them there.
/// `None` when there's no such record, or when Git tracks it, as one a pull
/// brought.
fn moved_copies(root: &Path) -> Result<Option<Map<String, Value>>> {
    let earlier = outside(root).file;
    if fs::symlink_metadata(&earlier).is_err() || tracked(root, &earlier)? {
        return Ok(None);
    }
    record(&earlier)
        .map(Some)
        .ok_or_else(|| unreadable(&earlier))
}

/// Whether `folder` is one of the skill folders delivery installs into in
/// `root`.
fn skill_folder(root: &Path, folder: &Path) -> bool {
    folder.file_name().is_some_and(|name| {
        SKILL_FOLDERS
            .iter()
            .any(|skills| folder == root.join(skills).join(name))
    })
}

/// `folder`, a skill folder in `root`, as the record at `place` names it.
fn record_key(place: &Place, root: &Path, folder: &Path) -> Option<String> {
    if !skill_folder(root, folder) {
        return None;
    }
    folder
        .strip_prefix(&place.base)
        .ok()?
        .to_str()
        .map(str::to_owned)
}

/// The copies in `root` that `ledger` names, as the record at `place` names
/// them.
fn copies_in(
    ledger: &Map<String, Value>,
    place: &Place,
    root: &Path,
    me: &str,
) -> Map<String, Value> {
    let mut copies = Map::new();
    for (id, entry) in ledger {
        if entry["root"].as_str() != root.to_str() {
            continue;
        }
        for folder in entry["paths"].as_array().into_iter().flatten() {
            if let Some(key) = folder
                .as_str()
                .and_then(|folder| record_key(place, root, Path::new(folder)))
            {
                copies.insert(key, json!({"item":id,"by":me}));
            }
        }
    }
    copies
}

/// The record in `file`, or `None` when it can't be read.
fn record(file: &Path) -> Option<Map<String, Value>> {
    match fs::read(file) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(Value::Object(record)) => Some(record),
            _ => None,
        },
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Some(Map::new())
        }
        Err(_) => None,
    }
}

/// Replaces this profile's copies in the record at `place`, `before`, with
/// `ours`, the copies in `root` now. A copy the record names as this profile's
/// that neither does, as after its ledger was lost, stays named while its
/// folder is there: no ledger shows it is delivery's to remove, and it still
/// stays out of Team sharing. A record that can't be read stays as it is. In
/// a folder that has become a checkout, the record it had outside Git moves
/// into the checkout's, and goes once that names its copies.
fn write_record(
    place: &Place,
    root: &Path,
    me: &str,
    before: &Map<String, Value>,
    ours: Map<String, Value>,
) -> Result<()> {
    if place.git {
        remove_legacy(place, root)?;
    }
    let earlier = outside(root).file;
    let moving = place.git && fs::symlink_metadata(&earlier).is_ok();
    if !root.is_dir() || ours.is_empty() && !moving && fs::symlink_metadata(&place.file).is_err() {
        return Ok(());
    }
    let directory = place.file.parent().ok_or("Missing parent")?;
    let _lock = lock_file(&place.file.with_extension("lock"), || {
        if place.git {
            fs::create_dir_all(directory).map_err(|error| error.to_string())
        } else {
            packages::safe_directory(root, directory)
        }
    })?;
    let ignore = directory.join(".gitignore");
    if !place.git && fs::symlink_metadata(&ignore).is_err() {
        fs::write(&ignore, "*\n").map_err(|error| error.to_string())?;
    }
    let current = record(&place.file).ok_or_else(|| unreadable(&place.file))?;
    let mut next = current.clone();
    let moved = if moving { moved_copies(root)? } else { None };
    for (key, copy) in moved.iter().flatten() {
        if let Some(key) = record_key(place, root, &root.join(key)) {
            next.entry(key).or_insert_with(|| copy.clone());
        }
    }
    next.retain(|key, copy| {
        copy["by"] != me
            || !before.contains_key(key) && fs::symlink_metadata(place.base.join(key)).is_ok()
    });
    next.extend(ours);
    if current != next {
        if place.git {
            exclude_legacy(root, !next.is_empty())?;
        }
        save_record(place, root, next)?;
    }
    if moved.is_some() {
        match fs::remove_file(&earlier) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.to_string())
            }
            _ => remove_legacy(place, root)?,
        }
    }
    Ok(())
}

/// Saves `record` at `place`. Nothing of the record stays once it names no
/// copy, and a pass waiting on its lock then starts again with a new one.
fn save_record(place: &Place, root: &Path, record: Map<String, Value>) -> Result<()> {
    if !record.is_empty() {
        return db::atomic(&place.file, Value::Object(record).to_string().as_bytes());
    }
    let mut files = vec![place.file.clone(), place.file.with_extension("lock")];
    if !place.git {
        files.push(place.file.with_file_name(".gitignore"));
    }
    for file in files {
        match fs::remove_file(file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.to_string())
            }
            _ => {}
        }
    }
    if !place.git {
        remove_record_folders(root);
    }
    Ok(())
}

/// Removes `.orka/only-me` in `root`, and then `.orka`, each only while it's
/// empty.
fn remove_record_folders(root: &Path) {
    let folder = root.join(RECORD);
    let _ = fs::remove_dir(&folder);
    if let Some(parent) = folder.parent() {
        let _ = fs::remove_dir(parent);
    }
}

/// Holds the lock file at `path`, after `prepare` makes its folder. A holder
/// that finds the file gone or replaced, as when the last copy's removal
/// deleted it while it waited, starts again.
fn lock_file(path: &Path, prepare: impl Fn() -> Result<()>) -> Result<fs::File> {
    loop {
        prepare()?;
        if fs::symlink_metadata(path).is_ok_and(|info| !info.is_file()) {
            return Err("Unsafe record of delivered Only me skills".into());
        }
        let lock = match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
        {
            Ok(lock) => lock,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        fs2::FileExt::lock_exclusive(&lock).map_err(|error| error.to_string())?;
        if same_file(&lock, path) {
            return Ok(lock);
        }
    }
}

#[cfg(unix)]
fn same_file(file: &fs::File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!(
        (file.metadata(), fs::symlink_metadata(path)),
        (Ok(held), Ok(now)) if (held.dev(), held.ino()) == (now.dev(), now.ino())
    )
}

#[cfg(not(unix))]
fn same_file(_: &fs::File, path: &Path) -> bool {
    path.is_file()
}

/// Keeps the place in `root` where earlier builds of this feature kept the
/// record out of Git while the record, or another working tree's, names
/// copies, should one still write there.
fn exclude_legacy(root: &Path, named: bool) -> Result<()> {
    let Some((checkout, mut excludes)) = excludes(root)? else {
        return Ok(());
    };
    let legacy = root.join(RECORD);
    let relative = legacy
        .strip_prefix(&checkout)
        .map_err(|error| error.to_string())?;
    if !named {
        let elsewhere = records_elsewhere(&checkout).is_none_or(|records| {
            records
                .iter()
                .any(|(record, _)| record.as_ref().is_none_or(|record| !record.is_empty()))
        });
        return if elsewhere {
            Ok(())
        } else {
            excludes.release(relative)
        };
    }
    match excludes.protect(&checkout, relative, false) {
        Err(ProtectionError::Failed(error)) => Err(error),
        _ => Ok(()),
    }
}

/// Removes what earlier builds of this feature left in a checkout once their
/// record there names no copy: its Git ignore file, its lock, and the folders
/// that held them once they're empty. Files Git tracks stay.
fn remove_legacy(place: &Place, root: &Path) -> Result<()> {
    let legacy = root.join(RECORD);
    if !fs::symlink_metadata(&legacy).is_ok_and(|info| info.is_dir())
        || fs::symlink_metadata(legacy.join(RECORD_FILE)).is_ok()
    {
        return Ok(());
    }
    for name in [".gitignore", "copies.lock"] {
        let file = legacy.join(name);
        let Ok(relative) = file.strip_prefix(&place.base) else {
            return Ok(());
        };
        if fs::symlink_metadata(&file).is_ok_and(|info| info.is_file()) {
            if git_artifacts::untracked(&place.base, relative).is_err() {
                return Ok(());
            }
            fs::remove_file(&file).map_err(|error| error.to_string())?;
        }
    }
    remove_record_folders(root);
    Ok(())
}

/// Whether the item `id`, or a skill folder in `folders`, is a copy delivery
/// placed on this machine, for any account or profile. Such a copy reaches
/// the team only when someone shares it. Another account's project can give
/// the same folder another item ID, and another profile keeps another
/// ledger, so the folders count too. A folder whose record can't be read
/// fails with `unreadable`'s error, unless another shows it's a copy.
pub(crate) fn delivered_copy(id: &str, folders: &[PathBuf]) -> Result<bool> {
    if known_copies().get(id).is_some_and(|entry| {
        entry["paths"]
            .as_array()
            .is_some_and(|paths| !paths.is_empty())
    }) {
        return Ok(true);
    }
    let mut delivered = Ok(false);
    for folder in folders {
        match delivered_folder(folder) {
            Ok(false) => {}
            Ok(true) => return Ok(true),
            unreadable => delivered = unreadable,
        }
    }
    delivered
}

/// Whether this profile's ledger names a copy in a folder that passes `test`.
fn ledger_names(test: impl Fn(&Path) -> bool) -> bool {
    known_copies().values().any(|entry| {
        entry["paths"].as_array().is_some_and(|paths| {
            paths
                .iter()
                .any(|path| path.as_str().is_some_and(|path| test(Path::new(path))))
        })
    })
}

/// Whether copies went to `checkout`, which holds `root` and whose Git folder
/// can't be found, as this profile's ledger says, or a record still there
/// does: in the Git folder its `.git` names, or from when it was outside Git.
/// A ledger that can't be read could name them, so they count as there.
fn copies_went_to(checkout: &Path, root: &Path) -> bool {
    ledger_file().is_err()
        || ledger_names(|path| path.starts_with(checkout))
        || fs::symlink_metadata(outside(root).file).is_ok()
        || discovery::named_git_directory(checkout)
            .is_some_and(|directory| fs::symlink_metadata(directory.join(GIT_RECORD)).is_ok())
}

/// Whether `folder` holds a skill copy delivery placed on this machine, as
/// this profile's ledger or the folder's record says. A record that can't be
/// read fails with `unreadable`'s error for every skill folder it covers, and
/// so does a checkout whose Git folder can't be found, where copies went.
pub(crate) fn delivered_folder(folder: &Path) -> Result<bool> {
    if ledger_names(|path| path == folder) {
        return Ok(true);
    }
    let Some(root) = folder
        .ancestors()
        .nth(3)
        .filter(|root| skill_folder(root, folder))
    else {
        return Ok(false);
    };
    let place = match place(root) {
        Ok(place) => place,
        // A checkout whose Git folder can't be found, as a linked worktree
        // whose repository has gone, keeps its record out of reach. Its
        // skills stay held back only where copies went: elsewhere they are
        // its own, as they were before delivery.
        Err(_) => {
            let checkout = git_checkout(root).unwrap_or(root);
            return if copies_went_to(checkout, root) {
                Err(unreadable(&checkout.join(".git")))
            } else {
                Ok(false)
            };
        }
    };
    let Some(key) = record_key(&place, root, folder) else {
        return Ok(false);
    };
    let record = record(&place.file).ok_or_else(|| unreadable(&place.file))?;
    if record.contains_key(&key) || !place.git {
        return Ok(record.contains_key(&key));
    }
    // The record the folder had outside Git counts until it moves.
    let moved = moved_copies(root).map_err(|_| unreadable(&outside(root).file))?;
    Ok(moved
        .zip(record_key(&outside(root), root, folder))
        .is_some_and(|(copies, key)| copies.contains_key(&key)))
}

/// Removes the copies the account no longer keeps here: every copy of another
/// account or service, and this account's copies of items not in `kept`. An
/// item whose copies can't be removed, as in a checkout whose Git folder
/// moved away, stays in the ledger, and the others are removed all the same;
/// the first such failure is returned.
fn sweep(
    db: &Connection,
    scope: &Value,
    kept: &BTreeSet<String>,
    ledger: &mut Map<String, Value>,
) -> Result<()> {
    let mut swept = Ok(());
    let ids: Vec<String> = ledger.keys().cloned().collect();
    for id in ids {
        let Some(entry) = ledger.get_mut(&id) else {
            continue;
        };
        if entry["scope"] == *scope && kept.contains(&id) {
            continue;
        }
        let remaining = match remove_copies(db, entry) {
            Ok(remaining) => remaining,
            Err(error) => {
                swept = swept.and(Err(error));
                continue;
            }
        };
        if remaining.is_empty() {
            ledger.remove(&id);
        } else {
            entry["paths"] = json!(remaining);
            entry["held"] = Value::Null;
        }
    }
    swept
}

/// Whether Git tracks anything at `path`, in `root`.
fn tracked(root: &Path, path: &Path) -> Result<bool> {
    if !indexer::has_git_repository(root) {
        return Ok(false);
    }
    let relative = path.strip_prefix(root).map_err(|error| error.to_string())?;
    match git_artifacts::untracked(root, relative) {
        Ok(()) => Ok(false),
        Err(ProtectionError::Refused(_)) => Ok(true),
        Err(ProtectionError::Failed(error)) => Err(error),
    }
}

/// The files Git doesn't track in the copy at `path`, in `root`, leaving out
/// operating-system metadata, which is no part of a skill. `None` when Git
/// tracks nothing there. Fails when Git spells the copy's folder another way,
/// as it can a name with an accent, so which files those are can't be told.
fn left_out(root: &Path, path: &Path) -> Result<Option<Vec<PathBuf>>> {
    if !tracked(root, path)? {
        return Ok(None);
    }
    let relative = path.strip_prefix(root).map_err(|error| error.to_string())?;
    let mut files = Vec::new();
    for file in git_artifacts::untracked_files(root, relative)? {
        let inside = file
            .strip_prefix(relative)
            .map_err(|_| "Git names the skill copy's folder another way")?;
        if !orka_core::paths::is_os_metadata_path(inside) {
            files.push(path.join(inside));
        }
    }
    Ok(Some(files))
}

/// Removes an item's delivered copies that still hold what delivery installed,
/// and returns the folders that stay: copies changed on this machine. A folder
/// a Team skill now uses is the team's: it stays, and delivery lets go of it.
/// So does a folder Git tracks, as when a pull brought the same skill, once
/// the files Git leaves out of it are gone, apart from operating-system
/// metadata: they are delivery's, and go while the folder holds what delivery
/// installed. Otherwise the folder stays held back, as a changed copy does.
/// Everything the removal needs is found before any copy goes, so one that
/// fails leaves all of the item's copies.
fn remove_copies(db: &Connection, entry: &Value) -> Result<Vec<Value>> {
    let root = PathBuf::from(entry["root"].as_str().ok_or("Missing skill folder")?);
    let known: Vec<&str> = [entry["hash"].as_str(), entry["pending"].as_str()]
        .into_iter()
        .flatten()
        .collect();
    let paths: Vec<PathBuf> = entry["paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|path| path.as_str().map(PathBuf::from))
        .collect();
    let mut git = if paths.is_empty() {
        None
    } else {
        excludes(&root)?
    };
    let mut remaining = Vec::new();
    let mut removed = Vec::new();
    let mut files = Vec::new();
    let mut released = Vec::new();
    for path in paths {
        if !team_bound(db, &path)? && fs::symlink_metadata(&path).is_ok() {
            let others = left_out(&root, &path)?;
            if others.as_ref().is_none_or(|others| !others.is_empty()) {
                if !unchanged(&path, &root, &known) {
                    remaining.push(json!(path));
                    continue;
                }
                match others {
                    None => {
                        let parent = path.parent().ok_or("Missing parent")?;
                        packages::check_existing_directory(&root, parent)?;
                        removed.push(path.clone());
                    }
                    Some(others) => {
                        for file in others {
                            let parent = file.parent().ok_or("Missing parent")?;
                            packages::check_existing_directory(&root, parent)?;
                            files.push((path.clone(), file));
                        }
                    }
                }
            }
        }
        released.push(path);
    }
    for path in &removed {
        fs::remove_dir_all(path).map_err(|error| error.to_string())?;
    }
    for (path, file) in &files {
        fs::remove_file(file).map_err(|error| error.to_string())?;
        // A folder in the copy that held only such files goes too.
        for folder in file
            .ancestors()
            .skip(1)
            .take_while(|folder| *folder != path.as_path())
        {
            if fs::remove_dir(folder).is_err() {
                break;
            }
        }
    }
    // A rule another working tree's copy needs stays, as they share it.
    if let Some((checkout, excludes)) = &mut git {
        for path in &released {
            if let Ok(relative) = path.strip_prefix(checkout.as_path()) {
                if !copy_elsewhere(checkout, relative) {
                    excludes.release(relative)?;
                }
            }
        }
    }
    if !removed.is_empty() {
        crate::codex_skills::queue(db, &json!({"id":entry["project"],"path":root}), true)?;
    }
    Ok(remaining)
}

/// Makes way for a Team skill in `paths`: removes the delivered copies there
/// that still hold what delivery installed, so the team's version installs. A
/// copy changed on this machine stays for review, as other local files do.
pub(crate) fn yield_to_team(db: &Connection, paths: &[PathBuf]) -> Result<()> {
    let _held = hold()?;
    let original = read_ledger()?;
    let mut ledger = original.clone();
    let folders: Vec<Value> = paths.iter().map(|path| json!(path)).collect();
    for (id, entry) in &original {
        if !entry["paths"]
            .as_array()
            .is_some_and(|known| known.iter().any(|path| folders.contains(path)))
        {
            continue;
        }
        let remaining = remove_copies(db, entry)?;
        if remaining.is_empty() {
            ledger.remove(id);
        } else if let Some(entry) = ledger.get_mut(id) {
            entry["paths"] = json!(remaining);
        }
    }
    if ledger != original {
        write_ledger(&original, &ledger)?;
    }
    Ok(())
}

/// Takes everything delivered to this account and service off this machine,
/// and the skill copies other accounts left behind.
pub(crate) fn withdraw(owner: &str, origin: &str) -> Result<()> {
    let _held = hold()?;
    withdraw_from(&check_account(owner, origin)?)
}

/// Takes everything delivered off this machine as the signed-in account
/// changes or signs out: the skill copies nobody changed, of every account,
/// and the memories delivered to the one leaving. Delivery stays held back
/// until the account has changed.
pub(crate) fn withdraw_everything(_: &Held) -> Result<()> {
    withdraw_from(&db::open()?)
}

fn withdraw_from(db: &Connection) -> Result<()> {
    clear_memories(db)?;
    clear_failures(db)?;
    let original = read_ledger()?;
    let mut ledger = original.clone();
    let mut swept = Ok(());
    if !original.is_empty() {
        crate::host::get().check_checkout()?;
        swept = sweep(db, &Value::Null, &BTreeSet::new(), &mut ledger);
    }
    write_ledger(&original, &ledger)?;
    swept
}
