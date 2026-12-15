use crate::{
    db::{self, Result},
    history, memory_context, native, packages, plans, scan_cache,
    sync_queue::{Priority, SyncQueue},
};
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;
use walkdir::WalkDir;
pub const SKILL_MIRROR_REVIEW: &str = "Skill copies differ between .agents/skills and .claude/skills. Review and align them to resume this skill's sync; both local copies are preserved.";
pub fn folder_identity(path: &Path) -> Result<String> {
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    let (device, inode) = crate::compat::path_identity(path, &meta).map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    if let Some(volume) = volume_identity(path) {
        return Ok(format!("volume:{volume}:{inode}"));
    }
    Ok(format!("{device}:{inode}"))
}

#[cfg(target_os = "macos")]
fn volume_identity(path: &Path) -> Option<String> {
    use objc2_foundation::{NSString, NSURLVolumeUUIDStringKey, NSURL};
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
        let mut value = None;
        unsafe { url.getResourceValue_forKey_error(&mut value, NSURLVolumeUUIDStringKey) }.ok()?;
        let volume = value?.downcast::<NSString>().ok()?.to_string();
        (!volume.is_empty()).then_some(volume)
    })
}

pub fn folder_identity_matches(path: &Path, expected: &str) -> Result<bool> {
    if expected.starts_with("volume:") {
        return Ok(folder_identity(path)? == expected);
    }
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    let (device, inode) = crate::compat::path_identity(path, &meta).map_err(|e| e.to_string())?;
    Ok(format!("{device}:{inode}") == expected)
}
#[cfg(test)]
pub fn claude_memory(root: &Path) -> Result<PathBuf> {
    Ok(ClaudeMemory::resolve(root)?.native)
}

pub fn claude_memory_target(root: &Path) -> Result<PathBuf> {
    let root = fs::canonicalize(root).map_err(|e| e.to_string())?;
    let base = legacy_claude_memory(&root)?;
    check_memory_directory(&base)?;
    Ok(base)
}

pub fn claude_memory_base(root: &Path, path: &Path) -> Result<PathBuf> {
    let root = fs::canonicalize(root).map_err(|e| e.to_string())?;
    let legacy = legacy_claude_memory(&root)?;
    let default = claude_memory_for(&claude_memory_root(&root), true)?;
    let base = [legacy, default]
        .into_iter()
        .find(|dir| path.starts_with(dir))
        .ok_or("Claude memory outside the default locations is read-only")?;
    check_memory_directory(&base)?;
    Ok(base)
}

fn check_memory_directory(base: &Path) -> Result<()> {
    let home = native::claude_home()?;
    if fs::symlink_metadata(&home).is_ok_and(|meta| !meta.is_dir()) {
        return Err("Claude config directory is a symlink or file".into());
    }
    let relative = base
        .strip_prefix(&home)
        .map_err(|_| "Invalid Claude memory directory")?;
    let mut current = home;
    for component in relative.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(meta) if !meta.is_dir() => {
                return Err("Claude memory directory contains a symlink or file".into())
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

fn legacy_claude_memory(root: &Path) -> Result<PathBuf> {
    if root.to_string_lossy().chars().count() > 255 {
        return claude_memory_for(root, true);
    }
    claude_memory_for(root, false)
}

pub fn claude_memory_read_base(root: &Path, path: &Path) -> Result<PathBuf> {
    let memory = ClaudeMemory::resolve(root)?;
    let base = [memory.legacy, memory.native]
        .into_iter()
        .find(|base| path.starts_with(base))
        .ok_or("Path is outside the Claude memory directories")?;
    if base.starts_with(native::claude_home()?) {
        check_memory_directory(&base)?;
    }
    Ok(base)
}

fn claude_memory_for(project: &Path, native_encoding: bool) -> Result<PathBuf> {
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
    Ok(native::claude_home()?
        .join("projects")
        .join(encoded)
        .join("memory"))
}

struct ClaudeMemory {
    native: PathBuf,
    legacy: PathBuf,
}

impl ClaudeMemory {
    fn resolve(root: &Path) -> Result<Self> {
        let root = fs::canonicalize(root).map_err(|e| e.to_string())?;
        let checkout = claude_memory_root(&root);
        let native = match claude_memory_setting(
            &root,
            &checkout,
            Path::new("/Library/Application Support/ClaudeCode"),
        )? {
            Some(custom) => fs::canonicalize(&custom).unwrap_or(custom),
            None => {
                let name = std::env::var_os("CLAUDE_CONFIG_DIR")
                    .and_then(|_| std::env::var_os("CLAUDE_CODE_PROJECT_DIR_NAME"));
                if let Some(name) = name.filter(|name| {
                    let path = Path::new(name);
                    path.components().count() == 1
                        && matches!(
                            path.components().next(),
                            Some(std::path::Component::Normal(_))
                        )
                }) {
                    native::claude_home()?
                        .join("projects")
                        .join(name)
                        .join("memory")
                } else {
                    claude_memory_for(&checkout, true)?
                }
            }
        };
        let legacy = legacy_claude_memory(&root)?;
        Ok(Self { native, legacy })
    }
}

fn small_git_file(path: &Path) -> Option<String> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    fs::File::open(path)
        .ok()?
        .take(8193)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= 8192).then_some(text)
}

pub(crate) fn claude_memory_root(root: &Path) -> PathBuf {
    let home = db::home()
        .ok()
        .and_then(|home| home.canonicalize().ok().or(Some(home)));
    let Some(checkout) = root
        .ancestors()
        .take_while(|dir| !home.as_ref().is_some_and(|home| home.starts_with(dir)))
        .find(|dir| fs::symlink_metadata(dir.join(".git")).is_ok())
    else {
        return root.to_path_buf();
    };
    let dot_git = checkout.join(".git");
    if dot_git.is_dir() && dot_git.join("HEAD").is_file() {
        return checkout.to_path_buf();
    }
    let Some(pointer) = small_git_file(&dot_git) else {
        return root.to_path_buf();
    };
    let Some(gitdir) = pointer
        .trim()
        .strip_prefix("gitdir:")
        .map(str::trim)
        .filter(|p| !p.is_empty())
    else {
        return root.to_path_buf();
    };
    let Ok(gitdir) = checkout.join(gitdir).canonicalize() else {
        return root.to_path_buf();
    };
    if !gitdir.join("HEAD").is_file() {
        return root.to_path_buf();
    }
    if let Some(common) = small_git_file(&gitdir.join("commondir"))
        .and_then(|text| gitdir.join(text.trim()).canonicalize().ok())
    {
        let matching_worktree = gitdir.parent() == Some(common.join("worktrees").as_path())
            && small_git_file(&gitdir.join("gitdir"))
                .and_then(|back| gitdir.join(back.trim()).canonicalize().ok())
                .as_deref()
                == Some(dot_git.as_path());
        if let Some(main) = common.parent().filter(|main| {
            matching_worktree
                && common.ends_with(".git")
                && common.join("HEAD").is_file()
                && !home.as_ref().is_some_and(|home| home.starts_with(main))
        }) {
            return main.to_path_buf();
        }
    }
    checkout.to_path_buf()
}

pub(crate) fn claude_memory_setting(
    root: &Path,
    checkout: &Path,
    managed: &Path,
) -> Result<Option<PathBuf>> {
    let config = native::claude_home()?;
    let mut policies: Vec<_> = fs::read_dir(managed.join("managed-settings.d"))
        .into_iter()
        .flatten()
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "json")
                && path
                    .file_name()
                    .is_some_and(|name| !name.as_encoded_bytes().starts_with(b"."))
        })
        .collect();
    policies.sort_unstable();
    if let Some(custom) = policies
        .iter()
        .rev()
        .cloned()
        .chain([managed.join("managed-settings.json")])
        .find_map(|path| memory_setting_in(&path).ok().flatten())
    {
        return Ok(Some(custom));
    }
    let trust_file = if std::env::var_os("CLAUDE_CONFIG_DIR").is_some() {
        config.join(".claude.json")
    } else {
        db::home()?.join(".claude.json")
    };
    let trust = fs::read(trust_file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .unwrap_or_default();
    let trusted = |path: &Path| {
        trust["projects"][path.to_string_lossy().as_ref()]["hasTrustDialogAccepted"] == true
    };
    for (path, name) in [
        (checkout, "settings.local.json"),
        (root, "settings.local.json"),
        (root, "settings.json"),
    ] {
        if trusted(path) {
            if let Some(custom) = memory_setting_in(&path.join(".claude").join(name))? {
                return Ok(Some(custom));
            }
        }
    }
    Ok(memory_setting_in(&config.join("settings.json"))
        .ok()
        .flatten())
}

fn memory_setting_in(path: &Path) -> Result<Option<PathBuf>> {
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(None);
    }
    let value: Value = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let Some(custom) = value["autoMemoryDirectory"].as_str() else {
        return Ok(None);
    };
    let p = custom
        .strip_prefix("~/")
        .map(|rest| db::home().map(|home| home.join(rest.trim_start_matches('/'))))
        .transpose()?
        .unwrap_or(PathBuf::from(custom));
    if !p.is_absolute() || p.components().any(|c| c == std::path::Component::ParentDir) {
        return Err("Claude auto-memory directory must be absolute".into());
    }
    Ok(Some(p))
}
#[derive(Default)]
struct ClaudeMemoryScan {
    sources: BTreeMap<String, Result<ClaudeMemory>>,
    owners: BTreeMap<PathBuf, (u8, String)>,
}

impl ClaudeMemoryScan {
    fn new(sources: &[Value]) -> Self {
        let mut scan = Self::default();
        for source in sources {
            let Some(path) = source["path"].as_str() else {
                continue;
            };
            let id = source["sourceId"].as_str().unwrap_or("").to_owned();
            let memory = ClaudeMemory::resolve(Path::new(path));
            if let Ok(memory) = &memory {
                let pinned = source["repository"]["id"].as_str().and_then(|repository| {
                    sources
                        .iter()
                        .filter(|other| other["repository"]["id"] == repository)
                        .filter_map(|other| other["sourceId"].as_str())
                        .min()
                });
                let priority = if pinned.is_some() {
                    0
                } else if memory.native == memory.legacy {
                    1
                } else {
                    2
                };
                let candidate = (priority, pinned.unwrap_or(&id).to_owned());
                let owner = scan
                    .owners
                    .entry(memory.native.clone())
                    .or_insert_with(|| candidate.clone());
                if candidate < *owner {
                    *owner = candidate;
                }
            }
            scan.sources.insert(id, memory);
        }
        scan
    }

    fn permits_untracked(
        &self,
        db: &rusqlite::Connection,
        project: &Value,
        directory: &Path,
    ) -> Result<bool> {
        let Some((_, candidate)) = self.owners.get(directory) else {
            return Ok(true);
        };
        let id = project["sourceId"].as_str().unwrap_or("");
        let project_id = project["id"].as_str().ok_or("Missing project")?;
        let key = format!(
            "claude-memory-owner:{project_id}:{}",
            db::digest(directory.as_os_str().as_encoded_bytes())
        );
        let owner = db::get(db, &key)?;
        if let Some(owner) = owner.as_str() {
            return Ok(owner == id || (owner.is_empty() && id == project_id));
        }
        if candidate != id {
            return Ok(false);
        }
        db::set(db, &key, &json!(id))?;
        Ok(true)
    }
}

pub fn resource_id(project: &str, kind: &str, path: &str) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("orka:{project}:{kind}:{path}").as_bytes(),
    )
    .to_string()
}

pub fn scoped_resource_id(
    db: &rusqlite::Connection,
    project: &Value,
    kind: &str,
    path: &str,
) -> Result<String> {
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    if let Some(resource) = db::rows(db,"SELECT value FROM resources WHERE project=? AND json_extract(value,'$.kind')=? AND json_extract(value,'$.logicalPath')=? AND coalesce(json_extract(value,'$.sourceId'),'')=?", &[&project_id,&kind,&path,&project["sourceId"].as_str().unwrap_or("")])?.first() {
        return Ok(resource["resourceId"].as_str().ok_or("Missing resource ID")?.into());
    }
    crate::sources::resource_id(project, kind, path)
}
pub(crate) fn has_git_repository(path: &Path) -> bool {
    path.ancestors()
        .any(|directory| fs::symlink_metadata(directory.join(".git")).is_ok())
}

fn unversioned_instruction_files(root: &Path) -> Result<BTreeSet<PathBuf>> {
    let filter_root = root.to_path_buf();
    let walker = ignore::WalkBuilder::new(root)
        .hidden(false)
        .ignore(false)
        .require_git(false)
        .current_dir(root)
        .filter_entry(move |entry| {
            entry
                .path()
                .strip_prefix(&filter_root)
                .is_ok_and(memory_context::discoverable)
                && !(entry.file_type().is_some_and(|kind| kind.is_dir())
                    && fs::symlink_metadata(entry.path().join(".git")).is_ok())
        })
        .build();
    let mut files = BTreeSet::new();
    for entry in walker {
        let entry = entry.map_err(|e| e.to_string())?;
        if let Some(error) = entry.error() {
            return Err(error.to_string());
        }
        if entry.file_type().is_some_and(|kind| kind.is_file())
            && matches!(
                entry.file_name().to_str(),
                Some("AGENTS.md" | "AGENTS.override.md" | "CLAUDE.md")
            )
        {
            files.insert(
                entry
                    .path()
                    .strip_prefix(root)
                    .map_err(|e| e.to_string())?
                    .to_path_buf(),
            );
        }
    }
    Ok(files)
}

fn git_instruction_allowed(path: &Path) -> Result<Option<bool>> {
    let parent = path
        .parent()
        .and_then(|parent| parent.ancestors().find(|directory| directory.is_dir()))
        .ok_or("Missing instruction folder")?;
    if !has_git_repository(parent) {
        return Ok(None);
    }
    let mut command = std::process::Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    let output = command
        .arg("-C")
        .arg(parent)
        .args(["check-ignore", "--quiet", "--"])
        .arg(path)
        .output()
        .map_err(|e| e.to_string())?;
    match output.status.code() {
        Some(0) => Ok(Some(false)),
        Some(1) => Ok(Some(true)),
        _ => Err(format!(
            "Cannot verify Git ignore rules for {}",
            path.display()
        )),
    }
}

pub(crate) fn instruction_files(root: &Path) -> Result<BTreeSet<PathBuf>> {
    let unversioned = if has_git_repository(root) {
        BTreeSet::new()
    } else {
        unversioned_instruction_files(root)?
    };
    let mut files = BTreeSet::new();
    for entry in WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry
                .path()
                .strip_prefix(root)
                .is_ok_and(memory_context::discoverable)
        })
    {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().is_file()
            || !matches!(
                entry.file_name().to_str(),
                Some("AGENTS.md" | "AGENTS.override.md" | "CLAUDE.md")
            )
        {
            continue;
        }
        let relative = entry.path().strip_prefix(root).map_err(|e| e.to_string())?;
        if !git_instruction_allowed(entry.path())?.unwrap_or_else(|| unversioned.contains(relative))
        {
            continue;
        }
        files.insert(relative.to_path_buf());
    }
    Ok(files)
}

pub(crate) fn instruction_allowed(
    root: &Path,
    relative: &Path,
    instructions: &BTreeSet<PathBuf>,
) -> Result<bool> {
    packages::safe_relative(relative.to_str().ok_or("Invalid instruction path")?)?;
    let path = root.join(relative);
    Ok(memory_context::discoverable(relative)
        && if path.try_exists().map_err(|error| error.to_string())? {
            instructions.contains(relative)
        } else {
            git_instruction_allowed(&path)?.unwrap_or(true)
        })
}
pub fn manifest_hash(files: &Value) -> String {
    db::digest(files.to_string().as_bytes())
}
/// The hash of what a local copy of a `kind` item holds when it has these
/// shared files: for a skill, all but the operating-system metadata, which
/// its walk never finds and installs skip.
pub fn local_manifest_hash(kind: &str, files: &Value) -> String {
    if kind == "skill" {
        manifest_hash(&crate::packages::skill_files(files))
    } else {
        manifest_hash(files)
    }
}
/// Whether a local copy whose files hash to `hash` is unchanged since
/// `recorded` noted it. A skill's copy that has every file of its shared
/// revision's `base` files but their operating-system metadata has nothing to
/// share either, whatever an older app noted with the metadata it walked, if
/// the item `rests` on that revision. Only such a copy calls `rests`.
pub fn unchanged_since(
    kind: &str,
    hash: &str,
    recorded: &str,
    base: &Value,
    rests: impl FnOnce() -> Result<bool>,
) -> Result<bool> {
    Ok(
        hash == recorded
            || (kind == "skill" && hash == local_manifest_hash(kind, base) && rests()?),
    )
}
/// Whether item `id` rests on its binding's `base`: a revision the team
/// shared, the latest this Mac knows, with no change of the item queued or
/// held. Otherwise a copy that matches `base` can undo a change this Mac
/// captured since, such as an upload the team published that no pull has
/// installed yet, and is a change of its own.
fn rests_on(db: &rusqlite::Connection, id: &str, base: &Value, pending: bool) -> Result<bool> {
    let revision = base["revision"].as_i64().unwrap_or(0);
    if pending || revision == 0 {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM resources WHERE id=? AND json_extract(value,'$.revision')=?)",
        params![id, revision],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}
pub fn queue(db: &rusqlite::Connection, project: &str, path: &str, value: &Value) -> Result<()> {
    crate::projects::require_sharing(db, project, crate::projects::queued_kind(path, value))?;
    db.execute(
        "INSERT INTO outbox VALUES(?,?,?,?,NULL)",
        params![
            value["id"].as_str().ok_or("Missing request ID")?,
            project,
            path,
            value.to_string()
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

const HELD_CAPTURE: &str = "heldCapture:";

pub(crate) fn held_capture_key(id: &str) -> String {
    format!("{HELD_CAPTURE}{id}")
}

fn scanned_memory_time(resource: &Value, paths: &[PathBuf]) -> Option<i64> {
    let [path] = paths else {
        return None;
    };
    crate::memory_upload_review::verified_edit_time(resource, path)
}

fn queue_scanned(
    db: &rusqlite::Connection,
    project: &Value,
    value: &Value,
    paths: &[PathBuf],
    replaces: Option<&str>,
) -> Result<bool> {
    let project_id = project["id"].as_str().ok_or("Missing project ID")?;
    let path = "/v2/sync/push";
    let resource = &value["resource"];
    if project["captureOnly"] != true {
        if resource["kind"] == "session" && resource["deleted"] != true {
            crate::sync::queue_automatic_session(db, project_id, value, replaces)?;
        } else if let Some(edited_at) = scanned_memory_time(resource, paths) {
            let tx = db
                .unchecked_transaction()
                .map_err(|error| error.to_string())?;
            queue(&tx, project_id, path, value)?;
            crate::memory_upload_review::freeze_edit_time(&tx, value, Some(edited_at))?;
            tx.commit().map_err(|error| error.to_string())?;
        } else {
            queue(db, project_id, path, value)?;
        }
        return Ok(true);
    }
    crate::projects::require_capture(db, project_id, crate::projects::queued_kind(path, value))?;
    let id = value["id"].as_str().ok_or("Missing request ID")?;
    let resource_id = resource["resourceId"].as_str().ok_or("Missing resource")?;
    let mirror = if resource["kind"] == "skill" {
        json!(paths.first())
    } else {
        Value::Null
    };
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    let Some(held) = replaceable_held(&tx, project, resource_id)? else {
        crate::governance::capture(&tx, project, resource, &json!(paths))?;
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(false);
    };
    let aligned_mirrors = !mirror.is_null()
        && held.iter().any(|row| {
            row["resource"] == *resource
                && (row["mirror"].is_string() && row["mirror"] != mirror
                    || row["alignedMirrors"] == 1)
        });
    let marker = json!({
        "heldCapture": true,
        "projectId": project_id,
        "resourceId": resource_id,
        "deletedAt": project["deletedAt"],
        "mirror": mirror,
        "alignedMirrors": aligned_mirrors,
    });
    let mut matching = held.iter().filter(|row| {
        mirror.is_null()
            || row["mirror"] == mirror
            || row["alignedMirrors"] == 1
            || row["resource"] == *resource
    });
    if let Some(first) = matching.next() {
        let mut value = value.clone();
        value["baseRevision"] = first["base"].clone();
        let first = first["id"].as_str().ok_or("Missing held request ID")?;
        if tx
            .execute(
                "UPDATE outbox SET id=?1,value=?2 WHERE id=?3 AND error IS NULL
                 AND EXISTS(SELECT 1 FROM meta WHERE key=?4)",
                params![id, value.to_string(), first, held_capture_key(first)],
            )
            .map_err(|e| e.to_string())?
            != 1
        {
            return Err("A held change was sent meanwhile; capture will retry".into());
        }
        release_held_capture(&tx, first)?;
        crate::sync::clear_session_copy(&tx, first)?;
        for old in matching {
            discard_held(&tx, old["id"].as_str().ok_or("Missing held request ID")?)?;
        }
    } else {
        tx.execute(
            "INSERT INTO outbox VALUES(?,?,?,?,NULL)",
            params![id, project_id, path, value.to_string()],
        )
        .map_err(|e| e.to_string())?;
    }
    crate::memory_upload_review::freeze_edit_time(
        &tx,
        value,
        scanned_memory_time(resource, paths),
    )?;
    db::set(&tx, &held_capture_key(id), &marker)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

fn replaceable_held(
    db: &rusqlite::Connection,
    project: &Value,
    resource: &str,
) -> Result<Option<Vec<Value>>> {
    let project_id = project["id"].as_str().ok_or("Missing project ID")?;
    let rows = db::rows(
        db,
        "SELECT json_object('id',o.id,'path',o.path,'error',o.error,
           'base',json_extract(o.value,'$.baseRevision'),
           'resource',json_extract(o.value,'$.resource'),
           'mirror',json_extract(m.value,'$.mirror'),
           'alignedMirrors',json_extract(m.value,'$.alignedMirrors'),
           'held',json(m.value),
           'rebuilding',EXISTS(SELECT 1 FROM meta WHERE key='sessionOutboxRedaction:'||o.id))
         FROM outbox o LEFT JOIN meta m ON m.key=?2||o.id
         WHERE o.project=?3 AND (json_extract(o.value,'$.resource.resourceId')=?1
           OR json_extract(o.value,'$.resourceId')=?1)
         ORDER BY o.rowid",
        &[&resource, &HELD_CAPTURE, &project_id],
    )?;
    Ok(rows
        .iter()
        .all(|row| {
            row["path"] == "/v2/sync/push"
                && row["error"].is_null()
                && row["rebuilding"] == 0
                && held_in_deletion(&row["held"], project)
        })
        .then_some(rows))
}

fn held_in_deletion(marker: &Value, project: &Value) -> bool {
    !project["deletedAt"].is_null()
        && marker["heldCapture"] == true
        && marker["projectId"] == project["id"]
        && marker["deletedAt"] == project["deletedAt"]
}

fn discard_held(db: &rusqlite::Connection, id: &str) -> Result<()> {
    if db
        .execute(
            "DELETE FROM outbox WHERE id=?1 AND error IS NULL
         AND EXISTS(SELECT 1 FROM meta WHERE key=?2)",
            params![id, held_capture_key(id)],
        )
        .map_err(|e| e.to_string())?
        != 1
    {
        return Err("A held change was sent meanwhile; capture will retry".into());
    }
    release_held_capture(db, id)?;
    crate::sync::clear_session_copy(db, id)
}

pub(crate) fn release_held_capture(db: &rusqlite::Connection, id: &str) -> Result<()> {
    db.execute("DELETE FROM meta WHERE key=?", [held_capture_key(id)])
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn clear_orphan_held_captures(db: &rusqlite::Connection) -> Result<()> {
    db.execute(
        "DELETE FROM meta WHERE key GLOB ?1||'*' AND substr(key,length(?1)+1) NOT IN (SELECT id FROM outbox)",
        [HELD_CAPTURE],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn held_count(db: &rusqlite::Connection, project: &str) -> Result<i64> {
    db.query_row(
        "SELECT count(*) FROM outbox WHERE project=? AND (error IS NULL OR error LIKE '403:%')",
        [project],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

pub fn binding(db: &rusqlite::Connection, id: &str) -> Result<Value> {
    Ok(
        db::rows(db, "SELECT value FROM bindings WHERE id=?", &[&id])?
            .into_iter()
            .next()
            .unwrap_or(json!({})),
    )
}
fn error(db: &rusqlite::Connection, source: &str, error: &str) -> Result<()> {
    db.execute(
        "INSERT INTO errors VALUES(?,?) ON CONFLICT(source) DO UPDATE SET error=excluded.error",
        params![source, error],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
struct Scanned<'a> {
    kind: &'a str,
    source: &'a str,
    logical: &'a str,
    title: &'a str,
    files: Vec<Value>,
    paths: Vec<PathBuf>,
    native_id: Option<&'a str>,
    native_parent: Option<&'a str>,
}

enum ScannedSession<'a> {
    Snapshot(&'a history::SessionContent),
    Oversized {
        stamp: &'a scan_cache::FileStamp,
        cwd: &'a Path,
    },
}

fn collect(
    db: &rusqlite::Connection,
    project: &Value,
    scanned: Scanned<'_>,
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    collect_with_session(db, project, scanned, seen, None)
}

/// The identity a scan gives an item, and the origin the Library remembers
/// for it.
fn scanned_identity(
    db: &rusqlite::Connection,
    project: &Value,
    kind: &str,
    source: &str,
    logical: &str,
    native_id: Option<&str>,
) -> Result<(String, Value)> {
    let project_id = project["id"].as_str().ok_or("Missing project ID")?;
    let mut id = scoped_resource_id(db, project, kind, logical)?;
    if let Some(native_id) = native_id {
        if let Some(b) = db::rows(
            db,
            // Legacy bindings predate the provider field and must keep matching.
            "SELECT value FROM bindings WHERE project=? AND json_extract(value,'$.nativeId')=? AND coalesce(json_extract(value,'$.base.sourceId'),'')=? AND (json_extract(value,'$.base.source')=? OR (? IN ('codex','claude') AND json_extract(value,'$.base.source') IS NULL))",
            &[&project_id, &native_id, &project["sourceId"].as_str().unwrap_or(""), &source, &source],
        )?
        .first()
        {
            if let Some(existing) = b["base"]["resourceId"].as_str() {
                id = existing.into();
            }
        }
    }
    // An agent session shared automatically keeps the identity the Library
    // shows it with, so a selected share and automatic sharing update the same
    // resource.
    let agent_session = kind == "session" && crate::agent_sessions::snapshot_source(source);
    let library_identity = project["catalogOnly"] == true || agent_session;
    let origin = if library_identity {
        crate::local_resources::origin(db, project, kind, source, logical, native_id)?
    } else {
        Value::Null
    };
    if library_identity
        && db::rows(db, "SELECT value FROM resources WHERE id=?", &[&id])?.is_empty()
    {
        if let Some(known_id) = origin["resourceId"].as_str() {
            id = known_id.to_owned();
        } else if let Some(previous) = db::rows(db,"SELECT value FROM local_resources WHERE project=? AND json_extract(value,'$.resource.kind')=? AND coalesce(json_extract(value,'$.resource.sourceId'),'')=? AND json_extract(value,'$.resource.source')=? AND (json_extract(value,'$.resource.logicalPath')=? OR (? IS NOT NULL AND json_extract(value,'$.nativeId')=?)) LIMIT 1",&[&project_id,&kind,&project["sourceId"].as_str().unwrap_or(""),&source,&logical,&native_id,&native_id])?.first() {
            id = previous["resource"]["resourceId"].as_str().ok_or("Missing resource")?.to_owned();
        }
    }
    Ok((id, origin))
}

fn collect_with_session(
    db: &rusqlite::Connection,
    project: &Value,
    scanned: Scanned<'_>,
    seen: &mut BTreeSet<String>,
    session: Option<ScannedSession<'_>>,
) -> Result<()> {
    let Scanned {
        kind,
        source,
        logical,
        title,
        files,
        paths,
        native_id,
        native_parent,
    } = scanned;
    if !crate::projects::sharing_allowed(project, kind) {
        return Ok(());
    }
    let project_id = project["id"].as_str().ok_or("Missing project ID")?;
    let agent_session = kind == "session" && crate::agent_sessions::snapshot_source(source);
    let (id, origin) = scanned_identity(db, project, kind, source, logical, native_id)?;
    seen.insert(id.clone());
    let mut b = binding(db, &id)?;
    let original_binding = b.clone();
    if project["catalogOnly"] == true {
        let mut resource = json!({"resourceId":id,"kind":kind,"source":source,"logicalPath":logical,"title":title,"files":files,"deleted":false});
        crate::sources::scope(project, &mut resource);
        if kind == "session" {
            resource["nativeSession"] = json!(true);
        }
        let oversized = if let Some(ScannedSession::Oversized { stamp, cwd }) = session {
            resource["oversizedLocalSession"] = json!({"sizeBytes":stamp.length});
            if paths[0].extension().is_some_and(|ext| ext == "zst") {
                // Session limits apply to decoded JSONL. The existing
                // capped read only proves the decoded size exceeded the cap.
                resource["oversizedLocalSession"] =
                    json!({"sizeBytes":history::MAX_FILE + 1,"sizeIsLowerBound":true});
            }
            Some(json!({"stamp":stamp,"cwd":cwd}))
        } else {
            None
        };
        resource["contextSources"] = if oversized.is_some() {
            json!([])
        } else if let (true, Some(native_id), Some(path)) = (
            crate::agent_sessions::snapshot_source(source),
            native_id,
            paths.first(),
        ) {
            // A selected share carries what the session was copied or forked
            // from, as automatic sharing does.
            let header = crate::agent_sessions::header(path);
            json!(
                crate::agent_sessions::lineage(
                    db, project, &id, source, logical, native_id, &header, false
                )?
                .sources
            )
        } else {
            scanned_sources(db, project, logical, native_id)?
        };
        let previous = db::rows(db, "SELECT value FROM local_resources WHERE id=?", &[&id])?
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
        let modified = paths
            .iter()
            .filter_map(|path| {
                fs::metadata(path)
                    .ok()
                    .and_then(|meta| meta.modified().ok())
            })
            .max()
            .map(|time| chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339());
        let updated = modified
            .or_else(|| {
                (previous["resource"]["files"] == resource["files"])
                    .then(|| previous["updatedAt"].as_str().map(str::to_owned))
                    .flatten()
            })
            .unwrap_or_else(db::now);
        let published = db::rows(db, "SELECT value FROM resources WHERE id=?", &[&id])?
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
        let owner = b["base"]["owner"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| previous["owner"].as_str().map(str::to_owned))
            .or_else(|| published["owner"].as_str().map(str::to_owned))
            .or_else(|| origin["owner"].as_str().map(str::to_owned));
        if let Some(owner) = &owner {
            let mut known = resource.clone();
            known["owner"] = json!(owner);
            crate::local_resources::remember_origin(
                db,
                project,
                &known,
                &json!({"nativeId":native_id,"paths":paths}),
            )?;
        }
        let mut entry = json!({"resource":resource,"paths":paths,"nativeId":native_id,"nativeParentId":native_parent,"discoveredAt":db::now(),"updatedAt":updated,"path":project["path"],"folderIdentity":project["folderIdentity"],"owner":owner,"generation":project["catalogGeneration"]});
        if let Some(oversized) = oversized {
            entry["oversizedSessionSource"] = oversized;
        }
        return db::upsert(db, "local_resources", &id, project_id, &entry);
    }
    // An item its author keeps as Only me reaches the team only when they share
    // it. A teammate's item at its path gives the file that item's ID, so the
    // ID the file's own path gives counts too. A skill delivered here stays
    // Only me under either ID.
    if b["base"]["revision"].as_u64().unwrap_or(0) == 0 {
        let folders: &[PathBuf] = if kind == "skill" { &paths } else { &[] };
        let own = crate::sources::resource_id(project, kind, logical)?;
        for item in std::iter::once(id.as_str()).chain((own != id).then_some(own.as_str())) {
            if crate::private_cloud::kept_only_me(db, item, folders)?
                && !crate::private_cloud::team_has(
                    db,
                    project,
                    &json!({"resourceId":item,"kind":kind,"source":source}),
                )?
            {
                return Ok(());
            }
        }
    }
    let content = match session {
        Some(ScannedSession::Snapshot(content)) => Some(content),
        Some(ScannedSession::Oversized { .. }) => return Err(history::SESSION_SIZE_ERROR.into()),
        None => None,
    };
    if agent_session {
        return collect_agent_session(
            db,
            project,
            AgentSession {
                id: &id,
                source,
                logical,
                title,
                files,
                path: paths.first().ok_or("Missing session file")?,
                native_id: native_id.ok_or("Missing native session")?,
                content,
            },
            b,
        );
    }
    if kind == "session" {
        let fork = crate::session_forks::info(db, &id)?;
        if let (Some(parent), Some(destination), Some(native_id)) = (
            fork["parentId"].as_str(),
            fork["destination"].as_str(),
            native_id,
        ) {
            b["base"]["logicalPath"] =
                json!(format!("{source}/forks/{parent}/{destination}/{native_id}"));
        }
    }
    if project["governed"] == true {
        let existing = db::rows(db, "SELECT value FROM resources WHERE id=?", &[&id])?
            .into_iter()
            .next()
            .unwrap_or(Value::Null);
        let mut local = json!({"resourceId":id,"kind":kind,"source":source,"logicalPath":logical,"title":title,"files":files,"deleted":files.is_empty()});
        crate::sources::scope(project, &mut local);
        if kind == "session" || kind == "plan" {
            local["contextSources"] = scanned_sources(db, project, logical, native_id)?;
        }
        if kind == "memory"
            || kind == "skill"
            || (existing["access"]["mode"]
                .as_str()
                .is_some_and(|m| m != "publish"))
        {
            if existing["deleted"] == true
                && b["base"]["deleted"] != true
                && b["base"]["revision"]
                    .as_u64()
                    .zip(existing["revision"].as_u64())
                    .is_some_and(|(base, current)| base < current)
                && manifest_hash(&json!(files)) == local_manifest_hash(kind, &b["base"]["files"])
            {
                return Ok(());
            }
            if !files.is_empty()
                && manifest_hash(&json!(files)) != local_manifest_hash(kind, &existing["files"])
            {
                if let Some(content) = content {
                    content.persist()?;
                }
                let draft = crate::governance::capture(db, project, &local, &json!(paths))?;
                crate::context_sharing::queue_automatic(db, project, &draft)?;
                if !b.is_null() && b.is_object() {
                    b["installationState"] = json!("locally_modified");
                    db::upsert(db, "bindings", &id, project_id, &b)?;
                }
            }
            return Ok(());
        }
        // A consumer adds nothing to the team, so its new sessions and plans
        // stay on this Mac. A later scan shares them if it contributes again.
        if project["knowledgeRole"] == "consumer" {
            return Ok(());
        }
    }
    if kind == "session"
        && !paths.is_empty()
        && b["nativeId"].as_str() == native_id
        && !b["paths"].is_null()
        && b["paths"] != json!(&paths)
    {
        b["paths"] = json!(&paths);
        if b["lastSeenHash"] == manifest_hash(&json!(&files)) {
            b["guards"] = json!(vec![b["lastSeenHash"].clone(); paths.len()]);
        }
        db::upsert(db, "bindings", &id, project_id, &b)?;
    }
    if b["needsCopy"] == true {
        return Ok(());
    }
    if kind == "session"
        && files.is_empty()
        && b["base"]["owner"].is_string()
        && b["base"]["owner"] != db::get(db, "user")?
    {
        return Ok(());
    }
    let files = json!(files);
    let hash = manifest_hash(&files);
    if kind == "session"
        && b["base"]["owner"].is_string()
        && b["base"]["owner"] != db::get(db, "user")?
        && b["lastSeenHash"].as_str().is_some_and(|last| last != hash)
    {
        b["needsCopy"] = json!(true);
        db::upsert(db, "bindings", &id, project_id, &b)?;
        SyncQueue::request(db, project_id, Priority::Local, "indexer")?;
        return Ok(());
    }
    let deleted = files.as_array().is_none_or(|a| a.is_empty());
    let base_revision = b["base"]["revision"].as_u64().unwrap_or(0);
    let pending:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM outbox WHERE json_extract(value,'$.resource.resourceId')=? OR json_extract(value,'$.resourceId')=?)",params![id,id],|r|r.get(0)).map_err(|e|e.to_string())?;
    let captured_mirror = if project["captureOnly"] == true && kind == "skill" {
        paths.first().and_then(|origin| {
            b["paths"]
                .as_array()?
                .iter()
                .position(|path| path.as_str() == origin.to_str())
        })
    } else {
        None
    };
    let last = captured_mirror
        .and_then(|index| b["guards"][index].as_str())
        .or_else(|| b["lastSeenHash"].as_str())
        .unwrap_or("");
    let changed = !unchanged_since(kind, &hash, last, &b["base"]["files"], || {
        rests_on(db, &id, &b["base"], pending)
    })?;
    if b["paths"].is_null() {
        b["paths"] = json!(&paths);
        b["base"] = json!({"resourceId":id,"revision":0,"files":[],"kind":kind,"source":source,"logicalPath":logical,"title":title,"owner":db::get(db,"user")?,"projectId":project_id,"deleted":false});
        crate::sources::scope(project, &mut b["base"]);
        if let Some(n) = native_id {
            b["nativeId"] = json!(n);
        }
    }
    let replaces =
        if changed && pending && kind == "session" && !deleted && project["captureOnly"] != true {
            crate::sync::replaceable_automatic_session(db, project_id, &id, base_revision)?
        } else {
            None
        };
    if changed && (!pending || project["captureOnly"] == true || replaces.is_some()) {
        let title = if kind == "plan" {
            title
        } else {
            b["base"]["title"].as_str().unwrap_or(title)
        };
        let title = if kind == "session" {
            std::borrow::Cow::Owned(crate::session_redaction::SessionRedactor::text(title))
        } else {
            std::borrow::Cow::Borrowed(title)
        };
        let mut input = json!({"resourceId":id,"kind":kind,"source":source,"logicalPath":b["base"]["logicalPath"].as_str().unwrap_or(logical),"title":title,"files":files,"deleted":deleted});
        crate::sources::scope(project, &mut input);
        if project["governed"] == true && (kind == "session" || kind == "plan") {
            input["contextSources"] = scanned_sources(db, project, logical, native_id)?;
            if input["contextSources"].is_null() {
                input
                    .as_object_mut()
                    .ok_or("Invalid resource")?
                    .remove("contextSources");
            }
        }
        let change = json!({"version":2,"id":Uuid::new_v4().to_string(),"projectId":project_id,"deviceId":db::device(db)?,"baseRevision":base_revision,"resource":input});
        if let Some(content) = content {
            content.persist()?;
        }
        if !queue_scanned(db, project, &change, &paths, replaces.as_deref())? {
            return db::upsert(db, "bindings", &id, project_id, &b);
        }
        let mut guards = crate::sync::live_hash(
            &b,
            kind,
            Path::new(project["path"].as_str().ok_or("Connect a folder")?),
        )?;
        if let Some(origin_index) = captured_mirror {
            let base = manifest_hash(&b["base"]["files"]);
            for (index, guard) in guards.iter_mut().enumerate() {
                if index != origin_index && *guard != hash {
                    *guard = b["guards"][index].as_str().unwrap_or(&base).to_owned();
                }
            }
        }
        if let Some(origin) = paths.first() {
            if let Some(index) = b["paths"]
                .as_array()
                .and_then(|mapped| mapped.iter().position(|p| p.as_str() == origin.to_str()))
            {
                guards[index] = hash.clone();
            }
        }
        b["guards"] = json!(guards);
        b["writeGuard"] = json!(hash);
        b["lastSeenHash"] = json!(hash);
        if base_revision == 0 {
            let mut local = input;
            local["hash"] = json!(hash);
            local["projectId"] = json!(project_id);
            local["revision"] = json!(0);
            local["owner"] = db::get(db, "user")?;
            local["updatedBy"] = db::get(db, "user")?;
            local["updatedAt"] = json!(db::now());
            db::upsert(db, "resources", &id, project_id, &local)?;
        }
    }
    if b != original_binding {
        db::upsert(db, "bindings", &id, project_id, &b)?;
    }
    Ok(())
}

/// Whether automatic sharing may publish the session with this resource id, or
/// carry its turns in a copy or fork: sessions from `source` are shared
/// automatically in this project, and the session is not a private Pi copy, a
/// teammate's, removed from the team, hidden, one this person cannot publish in
/// a governed project, or one they keep as Only me that the team doesn't have.
/// A consumer shares none.
/// A sync checks it for each Pi, OpenCode or Antigravity session it would share
/// and, while that session is unpublished, for every session it carries turns
/// from that is not shared and live.
pub(crate) fn may_share_automatically(
    db: &rusqlite::Connection,
    project: &Value,
    id: &str,
    source: &str,
) -> Result<bool> {
    if !crate::projects::sharing_allowed(project, "session")
        || project["captureOnly"] == true
        || project["knowledgeRole"] == "consumer"
        || !crate::agent_sessions::shared_automatically(db, source)?
    {
        return Ok(false);
    }
    let user = db::get(db, "user")?;
    let b = binding(db, id)?;
    let shared = db::rows(db, "SELECT value FROM resources WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .unwrap_or(Value::Null);
    if crate::private_cloud::kept_only_me(db, id, &[])?
        && !crate::private_cloud::team_has(
            db,
            project,
            &json!({"resourceId": id, "kind": "session", "source": source}),
        )?
    {
        return Ok(false);
    }
    let theirs = |resource: &Value| resource["owner"].is_string() && resource["owner"] != user;
    Ok(!(crate::pi_sessions::is_private_copy(&b)
        || theirs(&b["base"])
        || theirs(&shared)
        || shared["deleted"] == true
        || shared["access"]["mode"].as_str().is_some_and(|mode| {
            mode == "hidden" || (project["governed"] == true && mode != "publish")
        })))
}

/// The identity a scan of this project gives an agent session at `logical`,
/// as the Library lists it.
pub(crate) fn agent_session_id(
    db: &rusqlite::Connection,
    project: &Value,
    source: &str,
    native_id: &str,
    logical: &str,
) -> Result<String> {
    Ok(scanned_identity(db, project, "session", source, logical, Some(native_id))?.0)
}

/// The path a scan gives a session: under the session it continues when the
/// handoff `origin` in this project started it.
fn session_logical(tool: &str, id: &str, origin: Option<&Value>) -> Result<String> {
    Ok(match origin {
        Some(origin) => format!(
            "{tool}/forks/{}/{}/{id}",
            origin["parentId"].as_str().ok_or("Missing parent")?,
            origin["destination"]
                .as_str()
                .ok_or("Missing destination")?,
        ),
        None => format!("{tool}/{id}"),
    })
}

/// The path a scan gives an agent session found only as another session's
/// parent. Its file is read only when a handoff could have started it.
pub(crate) fn agent_session_logical(
    db: &rusqlite::Connection,
    project: &Value,
    source: &str,
    native_id: &str,
    path: &Path,
) -> Result<String> {
    let records = if crate::session_forks::handoffs_into(db, project, source)? {
        history::read_session(path)
            .and_then(|bytes| native::complete_records(&bytes))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let origin = crate::session_forks::handoff_origin(db, project, source, &records)?;
    session_logical(source, native_id, origin.as_ref())
}

/// A Pi, OpenCode or Antigravity session found by a sync scan.
struct AgentSession<'a> {
    id: &'a str,
    source: &'a str,
    logical: &'a str,
    title: &'a str,
    files: Vec<Value>,
    path: &'a Path,
    native_id: &'a str,
    content: Option<&'a history::SessionContent>,
}

/// Queue an agent session for automatic sharing the way a selected share sends
/// it: at the session's own path, from the revision this Mac last received.
/// Only `collect_with_session` calls this, so its per-item checks apply to
/// these sessions too.
/// The binding records which session the snapshot came from without claiming
/// the agent's files, so a missing mirror never deletes what was shared.
fn collect_agent_session(
    db: &rusqlite::Connection,
    project: &Value,
    session: AgentSession<'_>,
    mut b: Value,
) -> Result<()> {
    let AgentSession {
        id,
        source,
        logical,
        title,
        files,
        path,
        native_id,
        content,
    } = session;
    let project_id = project["id"].as_str().ok_or("Missing project ID")?;
    if !may_share_automatically(db, project, id, source)? {
        return Ok(());
    }
    let user = db::get(db, "user")?;
    let shared = db::rows(db, "SELECT value FROM resources WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .unwrap_or(Value::Null);
    // Stored once, the snapshot lets later scans of an unchanged session use
    // the scan cache instead of reading the session again.
    if let Some(content) = content {
        content.persist()?;
    }
    let files = json!(files);
    let hash = manifest_hash(&files);
    if b["lastSeenHash"] == hash {
        return Ok(());
    }
    let header = crate::agent_sessions::header(path);
    if crate::agent_sessions::subagent(source, &header) {
        return Ok(());
    }
    if b["lastSeenHash"].is_null() && db::get(db, &format!("sessionFork:{id}"))?.is_object() {
        // A copy opened from a shared session is shared once it is continued.
        b["lastSeenHash"] = json!(hash);
        return db::upsert(db, "bindings", id, project_id, &b);
    }
    // A copy or fork carries the sessions it came from, so the service hides it
    // from anyone who cannot read them. One not yet shared whose history cannot
    // be traced, or includes a session automatic sharing may not publish, is
    // shared only by hand. One already shared keeps every source it named and
    // keeps updating.
    // The cached resource, never the binding: an OpenCode copy's binding keeps
    // the revision 0 base it was opened with.
    let base_revision = shared["revision"].as_u64().unwrap_or(0);
    let lineage = crate::agent_sessions::lineage(
        db,
        project,
        id,
        source,
        logical,
        native_id,
        &header,
        base_revision == 0,
    )?;
    let mut sources = lineage.sources;
    for known in shared["contextSources"].as_array().into_iter().flatten() {
        if !sources.contains(known) {
            sources.push(known.clone());
        }
    }
    if (!lineage.known && base_revision == 0)
        || sources.len() > crate::agent_sessions::MAX_CONTEXT_SOURCES
    {
        return Ok(());
    }
    let pending: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM outbox WHERE json_extract(value,'$.resource.resourceId')=?1 OR json_extract(value,'$.resourceId')=?1)",
            [id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let replaces = if pending {
        let Some(replaces) =
            crate::sync::replaceable_automatic_session(db, project_id, id, base_revision)?
        else {
            return Ok(());
        };
        Some(replaces)
    } else {
        None
    };
    let logical = shared["logicalPath"]
        .as_str()
        .filter(|_| base_revision > 0)
        .unwrap_or(logical);
    let title = crate::session_redaction::SessionRedactor::text(title);
    let mut input = json!({"resourceId":id,"kind":"session","source":source,"logicalPath":logical,"title":title,"files":files,"deleted":false,"contextSources":sources});
    crate::sources::scope(project, &mut input);
    let change = json!({"version":2,"id":Uuid::new_v4().to_string(),"projectId":project_id,"deviceId":db::device(db)?,"baseRevision":base_revision,"resource":input});
    crate::sync::queue_automatic_session(db, project_id, &change, replaces.as_deref())?;
    // An OpenCode copy keeps its mirror path and opened base, as it does after
    // a selected share.
    if b["paths"].as_array().is_none_or(Vec::is_empty) {
        b["paths"] = json!([]);
        b["nativeId"] = json!(native_id);
        if b["base"].is_null() {
            b["base"] = json!({"resourceId":id,"revision":0,"files":[],"kind":"session","source":source,"logicalPath":logical,"title":input["title"],"owner":user,"projectId":project_id,"deleted":false});
            crate::sources::scope(project, &mut b["base"]);
        }
    }
    b["guards"] = json!(vec![
        hash.clone();
        b["paths"].as_array().map_or(0, Vec::len)
    ]);
    b["lastSeenHash"] = json!(hash);
    db::upsert(db, "bindings", id, project_id, &b)?;
    if base_revision == 0 {
        let mut local = input;
        local["hash"] = json!(hash);
        local["projectId"] = json!(project_id);
        local["revision"] = json!(0);
        local["owner"] = user.clone();
        local["updatedBy"] = user;
        local["updatedAt"] = json!(db::now());
        db::upsert(db, "resources", id, project_id, &local)?;
    }
    Ok(())
}

/// Undo automatic sharing's queueing of a session whose upload was dropped, so
/// a later scan queues it again. A session never shared also loses the binding
/// and revision 0 record queueing made for it, and stays listed as local.
pub(crate) fn unqueue_agent_session(
    db: &rusqlite::Connection,
    project: &str,
    resource: &Value,
) -> Result<()> {
    let id = resource["resourceId"].as_str().ok_or("Missing resource")?;
    let mut b = binding(db, id)?;
    let shared = db::rows(db, "SELECT value FROM resources WHERE id=?", &[&id])?
        .into_iter()
        .next()
        .unwrap_or(Value::Null);
    let unshared = |resource: &Value| resource["revision"].as_u64().unwrap_or(0) == 0;
    if unshared(&shared)
        && unshared(&b["base"])
        && b["paths"].as_array().is_some_and(Vec::is_empty)
        && db::get(db, &format!("sessionFork:{id}"))?.is_null()
    {
        db.execute("DELETE FROM bindings WHERE id=?", [id])
            .map_err(|e| e.to_string())?;
        db.execute(
            "DELETE FROM resources WHERE id=? AND coalesce(json_extract(value,'$.revision'),0)=0",
            [id],
        )
        .map_err(|e| e.to_string())?;
    } else if b["lastSeenHash"].is_string() {
        b["lastSeenHash"] = json!("");
        db::upsert(db, "bindings", id, project, &b)?;
    }
    Ok(())
}

fn scanned_sources(
    db: &rusqlite::Connection,
    project: &Value,
    logical: &str,
    native_id: Option<&str>,
) -> Result<Value> {
    let embedded_session = logical.split('/').collect::<Vec<_>>();
    let session = native_id.or_else(|| {
        if embedded_session.get(1) == Some(&"sessions") {
            embedded_session.get(2).copied()
        } else {
            None
        }
    });
    if let Some(session) = session {
        return native::session_sources(
            db,
            project["id"].as_str().ok_or("Missing project")?,
            session,
        );
    }
    let mut sources = db::get(
        db,
        &format!(
            "{}:{logical}",
            crate::sources::meta_key(project, "planSources")?
        ),
    )?
    .as_array()
    .cloned()
    .unwrap_or_default();
    for id in db::get(db, &crate::sources::meta_key(project, "exposedSources")?)?
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        if !sources.contains(&id) {
            sources.push(id);
        }
    }
    Ok(json!(sources))
}
fn collect_plan_file(
    db: &rusqlite::Connection,
    blobs: &db::BlobStore,
    project: &Value,
    source: &str,
    logical: &str,
    path: &Path,
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    let (file, title) = scan_cache::plan_file(db, blobs, path)?;
    collect(
        db,
        project,
        Scanned {
            kind: "plan",
            source,
            logical,
            title: &title,
            files: vec![file],
            paths: vec![path.into()],
            native_id: None,
            native_parent: None,
        },
        seen,
    )
}

fn collect_embedded_plan(
    db: &rusqlite::Connection,
    blobs: &db::BlobStore,
    project: &Value,
    source: &str,
    logical: &str,
    plan: &scan_cache::CachedEmbeddedPlan,
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let id = scoped_resource_id(db, project, "plan", logical)?;
    seen.insert(id.clone());
    if project["catalogOnly"] == true {
        return collect(
            db,
            project,
            Scanned {
                kind: "plan",
                source,
                logical,
                title: &plan.title,
                files: vec![plan.file.clone()],
                paths: vec![],
                native_id: None,
                native_parent: None,
            },
            seen,
        );
    }
    let b = binding(db, &id)?;
    let root = Path::new(project["path"].as_str().ok_or("Connect a folder")?);
    if b["planOriginHash"] == plan.origin_hash {
        if let Some(path) = b["paths"][0].as_str() {
            let path = Path::new(path);
            plans::check_path(root, path)?;
            if path.try_exists().map_err(|e| e.to_string())? {
                return collect_plan_file(db, blobs, project, source, logical, path, seen);
            }
        }
        return Ok(());
    }
    let pending: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM outbox WHERE json_extract(value,'$.resource.resourceId')=?)", [&id], |r| r.get(0)).map_err(|e| e.to_string())?;
    if pending && project["captureOnly"] != true {
        return Ok(());
    }
    let hash = manifest_hash(&json!([&plan.file]));
    let path = plans::destination(root, &json!({"source":source,"logicalPath":logical}))?;
    plans::check_path(root, &path)?;
    if b["paths"].is_null() && !path.try_exists().map_err(|e| e.to_string())? {
        packages::write_file(root, &path, &plan.file)?;
    }
    collect(
        db,
        project,
        Scanned {
            kind: "plan",
            source,
            logical,
            title: &plan.title,
            files: vec![plan.file.clone()],
            paths: vec![path],
            native_id: None,
            native_parent: None,
        },
        seen,
    )?;
    let mut b = binding(db, &id)?;
    if !pending || project["captureOnly"] != true || b["lastSeenHash"] == hash {
        b["planOriginHash"] = json!(plan.origin_hash);
        db::upsert(db, "bindings", &id, project_id, &b)?;
    }
    Ok(())
}

pub fn discover(db: &rusqlite::Connection, project: &Value, kind: &str) -> Result<Vec<Value>> {
    discover_with_progress(db, project, kind, None)
}

pub(crate) type DiscoveryProgress<'a> = Option<&'a dyn Fn(&str, Option<&Path>)>;

pub(crate) fn discover_with_progress(
    db: &rusqlite::Connection,
    project: &Value,
    kind: &str,
    progress: DiscoveryProgress<'_>,
) -> Result<Vec<Value>> {
    discover_current(db, project, kind, !project["sources"].is_array(), progress)
}

pub(crate) fn discover_handoff_skills(
    db: &rusqlite::Connection,
    project: &Value,
) -> Result<Vec<Value>> {
    discover_current(db, project, "skill", false, None)
}

fn discover_current(
    db: &rusqlite::Connection,
    project: &Value,
    kind: &str,
    propagate_source_error: bool,
    progress: DiscoveryProgress<'_>,
) -> Result<Vec<Value>> {
    let id = project["id"].as_str().ok_or("Missing project")?;
    let generation = Uuid::new_v4().to_string();
    refresh_catalog(
        db,
        project,
        kind,
        &generation,
        propagate_source_error,
        progress,
        crate::sources::views(project),
    )?;
    // Sharing may use only fresh, publishable discoveries. Oversized rows and
    // older entries retained after incomplete scans are for local reading.
    db::rows(db, "SELECT value FROM local_resources WHERE project=? AND json_extract(value,'$.resource.kind')=? AND json_extract(value,'$.generation')=? AND json_extract(value,'$.resource.oversizedLocalSession') IS NULL ORDER BY json_extract(value,'$.resource.title'),id", &[&id,&kind,&generation])
}

fn restore_catalog_metadata(
    db: &rusqlite::Connection,
    project: &str,
    previous: Vec<Value>,
) -> Result<()> {
    for old in previous {
        let id = old["resource"]["resourceId"]
            .as_str()
            .ok_or("Missing resource")?;
        let Some(mut current) =
            db::rows(db, "SELECT value FROM local_resources WHERE id=?", &[&id])?
                .into_iter()
                .next()
        else {
            continue;
        };
        if old["owner"].is_string() && !current["owner"].is_string() {
            current["owner"] = old["owner"].clone();
        }
        if old["resource"]["files"] == current["resource"]["files"]
            && old["oversizedSessionSource"] == current["oversizedSessionSource"]
            && old["updatedAt"].is_string()
        {
            current["updatedAt"] = old["updatedAt"].clone();
        }
        db::upsert(db, "local_resources", id, project, &current)?;
    }
    Ok(())
}

pub fn discover_library(
    db: &rusqlite::Connection,
    project: &Value,
    kind: &str,
) -> Result<Vec<String>> {
    refresh_catalog(
        db,
        project,
        kind,
        &Uuid::new_v4().to_string(),
        false,
        None,
        crate::sources::registered_views(project),
    )
}

fn refresh_catalog(
    db: &rusqlite::Connection,
    project: &Value,
    kind: &str,
    generation: &str,
    propagate_source_error: bool,
    progress: DiscoveryProgress<'_>,
    sources: Vec<Value>,
) -> Result<Vec<String>> {
    if !matches!(kind, "memory" | "skill" | "session" | "plan") {
        return Err("Choose memories, skills, sessions, or plans".into());
    }
    let id = project["id"].as_str().ok_or("Missing project")?;
    let reads_history = matches!(kind, "session" | "plan");
    if reads_history {
        history::clear_missing_session_errors(db)?;
    }
    let mut errors = Vec::new();
    let claude_scan = (kind == "memory").then(|| ClaudeMemoryScan::new(&sources));
    for mut source in sources {
        if !source["path"].is_string() {
            continue;
        }
        source["catalogOnly"] = json!(true);
        source["sharing"] = json!({"memory":false,"skill":false,"session":false,"plan":false});
        source["sharing"][kind] = json!(true);
        source["catalogGeneration"] = json!(generation);
        let source_id = source["sourceId"].as_str().unwrap_or("");
        let scan_id = if source_id.is_empty() {
            id.to_owned()
        } else {
            format!("{id}:{source_id}")
        };
        let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
        let previous = db::rows(&tx, "SELECT value FROM local_resources WHERE project=? AND json_extract(value,'$.resource.kind')=? AND coalesce(json_extract(value,'$.resource.sourceId'),'')=?", &[&id,&kind,&source_id])?;
        let scan = scan_source(&tx, &source, false, progress, claude_scan.as_ref());
        let scan_prefix = format!("{scan_id}:scan:");
        let failures = db::rows(
            &tx,
            "SELECT json_object('source',source,'error',error) FROM errors WHERE source GLOB ? OR (? AND source GLOB ?)",
            &[
                &format!("{scan_prefix}*"),
                &reads_history,
                &format!("{}*", history::UNATTRIBUTED_SESSION_PREFIX),
            ],
        )?;
        let mut unavailable_snapshots: BTreeSet<_> = failures
            .iter()
            .filter_map(|failure| failure["source"].as_str()?.strip_prefix(&scan_prefix))
            .filter(|tool| crate::agent_sessions::snapshot_source(*tool))
            .collect();
        let mut can_prune = unavailable_snapshots.len() == failures.len();
        let mut messages = failures
            .iter()
            .filter_map(|value| value["error"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        if reads_history {
            for (tool, directory) in session_directories(
                &native::codex_home()?,
                &native::claude_home()?,
                kind == "session",
            )? {
                let previously_discovered = previous.iter().any(|entry| {
                    entry["resource"]["source"] == tool
                        && (kind == "session"
                            || entry["resource"]["logicalPath"]
                                .as_str()
                                .is_some_and(|path| {
                                    path.starts_with(&format!("{tool}/sessions/"))
                                        || path.starts_with(&format!("{tool}/native/"))
                                }))
                });
                if previously_discovered && !directory.is_dir() {
                    if crate::agent_sessions::snapshot_source(tool) {
                        unavailable_snapshots.insert(tool);
                    } else {
                        can_prune = false;
                    }
                    messages.push(format!(
                        "{tool} history is unavailable; keeping previously discovered items"
                    ));
                }
            }
        }
        match scan {
            Ok(()) => {
                if can_prune {
                    tx.execute(
                        "DELETE FROM local_resources WHERE project=? AND json_extract(value,'$.resource.kind')=? AND coalesce(json_extract(value,'$.resource.sourceId'),'')=? AND coalesce(json_extract(value,'$.generation'),'')!=? AND coalesce(json_extract(value,'$.resource.source'),'') NOT IN (SELECT value FROM json_each(?))",
                        params![id, kind, source_id, generation, json!(unavailable_snapshots).to_string()],
                    ).map_err(|e| e.to_string())?;
                }
                restore_catalog_metadata(&tx, id, previous)?;
                tx.commit().map_err(|e| e.to_string())?;
            }
            Err(error) => {
                tx.rollback().map_err(|e| e.to_string())?;
                if propagate_source_error {
                    return Err(error);
                }
                messages.push(error);
            }
        }
        errors.extend(messages.into_iter().map(|message| {
            format!(
                "{}: {message}",
                source["name"].as_str().unwrap_or("Local discovery")
            )
        }));
    }
    let mut unique = BTreeSet::new();
    errors.retain(|message| unique.insert(message.clone()));
    Ok(errors)
}

fn session_handoff_scope(
    db: &rusqlite::Connection,
    project_id: &str,
    governed_sync: bool,
) -> Result<(String, bool)> {
    let handoff_prefix = format!("handoff:{project_id}:");
    let rows = db::rows(
        db,
        "SELECT json_object('key',key,'value',json(value)) FROM meta WHERE key GLOB ?1 OR key LIKE 'sessionForkHandoff:%' OR key LIKE 'codexImport:%' ORDER BY key",
        &[&format!("{handoff_prefix}*")],
    )?;
    let has_handoffs = rows.iter().any(|row| {
        row["key"]
            .as_str()
            .is_some_and(|key| key.starts_with(&handoff_prefix))
    });
    let scope = db::digest(
        json!([governed_sync && has_handoffs, rows])
            .to_string()
            .as_bytes(),
    );
    Ok((scope, has_handoffs))
}

fn resolve_plans_dir(
    cache: &mut HashMap<(PathBuf, &'static str), Result<PathBuf>>,
    scope: &Path,
    tool: &'static str,
) -> Result<PathBuf> {
    let key = (scope.to_path_buf(), tool);
    if let Some(dir) = cache.get(&key) {
        return dir.clone();
    }
    let dir = plans::project_directory(scope, tool);
    cache.insert(key, dir.clone());
    dir
}

#[allow(clippy::too_many_arguments)]
fn collect_session_plan_refs(
    db: &rusqlite::Connection,
    blobs: &db::BlobStore,
    project: &Value,
    project_id: &str,
    scan_id: &str,
    session_path: &Path,
    tool: &str,
    id: &str,
    checkout: &crate::worktrees::SessionCheckout,
    plans_dir: &Path,
    plan_refs: &[PathBuf],
    seen: &mut BTreeSet<String>,
) -> Result<bool> {
    let native_dir = plans::native_directory(tool)?;
    let native_parent = native_dir.parent().ok_or("Missing native home")?;
    let mut validated = Vec::with_capacity(plan_refs.len());
    for path in plan_refs {
        let checked = if let Ok(relative) = path.strip_prefix(plans_dir) {
            plans::check_path(&checkout.scope, path)
                .and_then(|()| checkout.plan_key(tool, relative))
        } else {
            path.strip_prefix(&native_dir)
                .map_err(|e| e.to_string())
                .and_then(|relative| {
                    plans::check_path(native_parent, path)?;
                    let relative = packages::portable_relative(relative)?;
                    Ok(format!("{tool}/native/{relative}"))
                })
        };
        match checked {
            Ok(logical) => validated.push((path, logical)),
            Err(err) => {
                error(
                    db,
                    &format!("{scan_id}:scan:plans:{}", session_path.display()),
                    &err,
                )?;
                return Ok(false);
            }
        }
    }
    let mut has_plan_file = false;
    for (path, logical) in validated {
        if !path.try_exists().map_err(|e| e.to_string())? {
            continue;
        }
        if project["governed"] == true && project["catalogOnly"] != true {
            let mut known = db::get(
                db,
                &format!(
                    "{}:{logical}",
                    crate::sources::meta_key(project, "planSources")?
                ),
            )?
            .as_array()
            .cloned()
            .unwrap_or_default();
            for source in native::session_sources(db, project_id, id)?
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                if !known.contains(&source) {
                    known.push(source);
                }
            }
            db::set(
                db,
                &format!(
                    "{}:{logical}",
                    crate::sources::meta_key(project, "planSources")?
                ),
                &json!(known),
            )?;
        }
        match collect_plan_file(db, blobs, project, tool, &logical, path, seen) {
            Ok(()) => has_plan_file = true,
            Err(err) => error(db, &format!("{scan_id}:scan:{}", path.display()), &err)?,
        }
    }
    Ok(has_plan_file)
}

#[allow(clippy::too_many_arguments)]
fn collect_session_embedded_plans(
    db: &rusqlite::Connection,
    blobs: &db::BlobStore,
    project: &Value,
    scan_id: &str,
    tool: &str,
    id: &str,
    has_plan_file: bool,
    embedded_plans: &[scan_cache::CachedEmbeddedPlan],
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    for plan in embedded_plans {
        if tool == "claude" && has_plan_file {
            continue;
        }
        if let Err(err) = collect_embedded_plan(
            db,
            blobs,
            project,
            tool,
            &format!("{tool}/sessions/{id}/{}", plan.name),
            plan,
            seen,
        ) {
            error(
                db,
                &format!("{scan_id}:scan:plan:{tool}/{id}/{}", plan.name),
                &err,
            )?;
        }
    }
    Ok(())
}

fn mirrors_key(scan_id: &str) -> String {
    format!("sessionMirrorsRefreshed:{scan_id}")
}

/// The Library refreshes the OpenCode and Antigravity mirrors each time it
/// lists sessions. A sync refreshes them at most once per sync interval, or
/// sooner when the last refresh left changed OpenCode sessions to export.
fn mirrors_due(
    db: &rusqlite::Connection,
    project: &Value,
    scan_id: &str,
    root: &Path,
) -> Result<bool> {
    if project["catalogOnly"] == true {
        return Ok(true);
    }
    let last = db::get(db, &mirrors_key(scan_id))?;
    let interval = crate::sync_schedule::Interval::from_config(&db::get(db, "config")?).duration();
    let now = chrono::Utc::now().timestamp_millis();
    Ok(last["root"] != json!(root)
        || last["at"]
            .as_i64()
            .is_none_or(|at| !(at..at + interval.as_millis() as i64).contains(&now)))
}

/// Pi, OpenCode and Antigravity histories are read for the Library, and by a
/// sync when sessions are shared automatically.
fn session_directories(
    codex: &Path,
    claude: &Path,
    include_snapshots: bool,
) -> Result<Vec<(&'static str, PathBuf)>> {
    let mut directories = vec![
        ("codex", codex.join("sessions")),
        ("claude", claude.join("projects")),
    ];
    if include_snapshots {
        directories.push(("pi", crate::pi_sessions::directory()?));
        directories.push(("opencode", crate::opencode_sessions::directory()?));
        directories.push(("antigravity", crate::antigravity_sessions::directory()?));
    }
    Ok(directories)
}

#[allow(clippy::too_many_arguments)]
fn collect_oversized_session(
    db: &rusqlite::Connection,
    project: &Value,
    scope: &crate::worktrees::SessionScope<'_>,
    codex: &history::CodexSegmentIndex,
    tool: &str,
    path: &Path,
    stamp: &scan_cache::FileStamp,
    seen: &mut BTreeSet<String>,
) -> Result<bool> {
    let Ok((_, records)) = crate::local_resources::oversized_transcript_prefix(path, stamp, tool)
    else {
        return Ok(false);
    };
    let Ok((id, cwd, native_title)) = native::session_info(tool, &records) else {
        return Ok(false);
    };
    let Some(checkout) = scope.for_session(tool, &id, &cwd)? else {
        // Attribution succeeded for a different source. Do not fall back to
        // a shorter prefix that may contain an unrelated tool record's cwd.
        return Ok(true);
    };
    if tool == "codex"
        && (codex.current_path(path, &id)? != path
            || !history::eligible_codex_session(db, &id, &records)?)
        || tool == "claude" && path.file_stem().and_then(|name| name.to_str()) != Some(&id)
    {
        return Ok(false);
    }
    scope.pin(&checkout, tool, &id)?;
    let handoff = crate::session_forks::handoff_origin(db, project, tool, &records)?;
    let logical = session_logical(tool, &id, handoff.as_ref())?;
    let title = match tool {
        "codex" => native::codex_thread_title(&id).unwrap_or(native_title),
        // Later records can select a different branch from this prefix.
        "pi" => format!("Pi session {}", id.get(..8).unwrap_or(&id)),
        _ => native_title,
    };
    collect_with_session(
        db,
        project,
        Scanned {
            kind: "session",
            source: tool,
            logical: &logical,
            title: &title,
            files: vec![],
            paths: vec![path.into()],
            native_id: Some(&id),
            native_parent: crate::session_forks::native_parent(tool, &id, &records),
        },
        seen,
        Some(ScannedSession::Oversized { stamp, cwd: &cwd }),
    )?;
    Ok(true)
}

pub fn scan(db: &rusqlite::Connection, project: &Value) -> Result<()> {
    scan_with_status(db, project, false).map(|_| ())
}

pub(crate) fn scan_with_progress(db: &rusqlite::Connection, project: &Value) -> Result<()> {
    scan_with_status(db, project, true).map(|_| ())
}

pub(crate) fn scan_with_status(
    db: &rusqlite::Connection,
    project: &Value,
    report_progress: bool,
) -> Result<bool> {
    let mut failures = Vec::new();
    let mut complete = true;
    let sources = crate::sources::views(project);
    let claude_scan = crate::projects::sharing_allowed(project, "memory")
        .then(|| ClaudeMemoryScan::new(&sources));
    for source in sources {
        let result = scan_source(db, &source, report_progress, None, claude_scan.as_ref());
        let key = format!(
            "{}:source:{}",
            project["id"].as_str().unwrap_or(""),
            source["sourceId"].as_str().unwrap_or("default")
        );
        if let Err(error) = &result {
            failures.push(error.clone());
        }
        crate::sync::record_result(db, &key, result)?;
        if project["captureOnly"] == true {
            let id = project["id"].as_str().ok_or("Missing project ID")?;
            let prefix = match source["sourceId"].as_str() {
                Some(source_id) => format!("{id}:{source_id}:scan:*"),
                None => format!("{id}:scan:*"),
            };
            let has_errors: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM errors WHERE source GLOB ?)",
                    [&prefix],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            complete &= !has_errors;
        }
    }
    if !project["sources"].is_array() && !failures.is_empty() {
        return Err(failures.join("; "));
    }
    Ok(complete && failures.is_empty())
}

fn scan_source(
    db: &rusqlite::Connection,
    project: &Value,
    report_progress: bool,
    progress: DiscoveryProgress<'_>,
    claude_scan: Option<&ClaudeMemoryScan>,
) -> Result<()> {
    let Some(raw) = project["path"].as_str() else {
        return Ok(());
    };
    let root = Path::new(raw);
    if !root.is_dir() {
        return Err("Connected folder unavailable; deletions paused".into());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let progress_state: RefCell<(Option<Instant>, Option<String>)> = RefCell::new((None, None));
    let report_file = |path: &Path| -> Result<()> {
        if let Some(progress) = progress {
            progress("Checking local files", Some(path));
        }
        if report_progress {
            let relative = path.strip_prefix(&root).ok();
            let path = relative
                .or_else(|| path.file_name().map(Path::new))
                .unwrap_or(path);
            let detail = format!(
                "{} · {}",
                crate::projects::display_name(project).unwrap_or("Project"),
                path.display()
            );
            let mut state = progress_state.borrow_mut();
            if state
                .0
                .is_none_or(|last| last.elapsed() >= Duration::from_millis(100))
            {
                crate::sync::progress(db, "Checking local files", Some(&detail), 0, None)?;
                state.0 = Some(Instant::now());
                state.1 = None;
            } else {
                state.1 = Some(detail);
            }
        }
        Ok(())
    };
    fs::read_dir(&root).map_err(|e| e.to_string())?;
    let project_id = project["id"].as_str().ok_or("Missing project ID")?;
    let earlier_plans: BTreeSet<String> = if project["governed"] == true
        && project["catalogOnly"] != true
        && project["captureOnly"] != true
    {
        db::rows(db, "SELECT json_quote(id) FROM outbox WHERE project=? AND json_extract(value,'$.resource.kind')='plan'", &[&project_id])?
            .into_iter().filter_map(|value| value.as_str().map(str::to_owned)).collect()
    } else {
        BTreeSet::new()
    };
    let scan_id = project["sourceId"]
        .as_str()
        .map(|source| format!("{project_id}:{source}"))
        .unwrap_or(project_id.into());
    if let Some(identity) = project["folderIdentity"].as_str() {
        if !folder_identity_matches(&root, identity)? {
            return Err(
                "Connected folder changed or its mount is missing; deletions paused".into(),
            );
        }
    }
    db.execute(
        "DELETE FROM errors WHERE source GLOB ? OR source GLOB ? OR source GLOB ? OR source GLOB ?",
        [
            format!("{scan_id}:scan:*"),
            format!("{scan_id}:/*"),
            format!("{scan_id}:plans:*"),
            format!("{scan_id}:plan:*"),
        ],
    )
    .map_err(|e| e.to_string())?;
    let mut seen = BTreeSet::new();
    let drafts: Vec<_> = db::rows(db, "SELECT value FROM drafts WHERE project=?1 AND json_extract(value,'$.resource.kind')='memory' AND (json_extract(value,'$.status')='local' OR EXISTS (SELECT 1 FROM outbox WHERE path=?2 AND json_extract(outbox.value,'$.contextDraft')=drafts.id))", &[&project_id,&crate::context_sharing::QUEUE_PATH])?.into_iter().filter(|_| project["catalogOnly"] != true).collect();
    let instructions = if crate::projects::sharing_allowed(project, "memory") || !drafts.is_empty()
    {
        instruction_files(&root)?
    } else {
        BTreeSet::new()
    };
    let mut ignored_drafts = Vec::new();
    for draft in drafts {
        if !crate::sources::matches(project, &draft["resource"]) {
            continue;
        }
        let Some(relative) = draft["resource"]["logicalPath"]
            .as_str()
            .and_then(|path| path.strip_prefix("instructions/"))
        else {
            continue;
        };
        let allowed = instruction_allowed(&root, Path::new(relative), &instructions)?;
        if !allowed {
            ignored_drafts.push(draft);
        }
    }
    for mut draft in ignored_drafts {
        draft["status"] = json!("dismissed");
        draft["dismissalReason"] = json!("ignored_source");
        db::upsert(
            db,
            "drafts",
            draft["id"].as_str().ok_or("Missing draft")?,
            project_id,
            &draft,
        )?;
        db.execute(
            "DELETE FROM outbox WHERE path=? AND json_extract(value,'$.contextDraft')=?",
            params![crate::context_sharing::QUEUE_PATH, draft["id"].as_str()],
        )
        .map_err(|error| error.to_string())?;
    }
    let claude = native::claude_home()?;
    let codex = native::codex_home()?;
    let blobs = db::BlobStore::current()?;
    let mut memory_complete = true;
    if crate::projects::sharing_allowed(project, "memory") {
        let result = (|| {
            for relative in &instructions {
                let path = root.join(relative);
                let rel = packages::portable_relative(relative)?;
                let logical = format!("instructions/{rel}");
                packages::check_existing_directory(
                    &root,
                    path.parent().ok_or("Missing instruction parent")?,
                )?;
                report_file(&path)?;
                seen.insert(scoped_resource_id(db, project, "memory", &logical)?);
                let result = (|| {
                    collect(
                        db,
                        project,
                        Scanned {
                            kind: "memory",
                            source: "shared",
                            logical: &logical,
                            title: &rel,
                            files: vec![scan_cache::package_file(db, &blobs, &path, "content.md")?],
                            paths: vec![path],
                            native_id: None,
                            native_parent: None,
                        },
                        &mut seen,
                    )?;
                    Ok(())
                })();
                crate::sync::record_result(db, &format!("{scan_id}:scan:{logical}"), result)?;
            }
            let claude_result = (|| {
                let layout = claude_scan.ok_or("Missing Claude memory scan")?;
                let source_id = project["sourceId"].as_str().unwrap_or("");
                let memory = layout
                    .sources
                    .get(source_id)
                    .ok_or("Missing Claude memory source")?
                    .as_ref()
                    .map_err(Clone::clone)?;
                let tracked = db::rows(db, "SELECT value FROM bindings WHERE project=?1 AND json_extract(value,'$.base.kind')='memory' AND json_extract(value,'$.base.source')='claude' UNION ALL SELECT json_set(value,'$.base',json_extract(value,'$.resource')) FROM drafts WHERE project=?1 AND json_extract(value,'$.resource.kind')='memory' AND json_extract(value,'$.resource.source')='claude' AND json_extract(value,'$.status')='local'", &[&project_id])?;
                let mut claimed_paths = BTreeMap::new();
                let mut claimed_names = BTreeMap::new();
                for claim in &tracked {
                    if let (Some(path), Some(name)) = (
                        claim["paths"][0].as_str(),
                        claim["base"]["logicalPath"].as_str(),
                    ) {
                        let owner = claim["base"]["sourceId"].as_str().unwrap_or("");
                        claimed_paths.entry(Path::new(path)).or_insert(owner);
                        if owner == source_id {
                            claimed_names.entry(name).or_insert(Path::new(path));
                        }
                    }
                }
                let mut claude_names = BTreeSet::new();
                for directory in [&memory.native, &memory.legacy]
                    .into_iter()
                    .take(if memory.native == memory.legacy { 1 } else { 2 })
                {
                    if !directory.try_exists().map_err(|e| e.to_string())? {
                        continue;
                    }
                    if directory.starts_with(&claude) {
                        check_memory_directory(directory)?;
                    }
                    let mut permits_untracked = None;
                    for entry in WalkDir::new(directory)
                        .follow_links(false)
                        .follow_root_links(false)
                    {
                        let e = entry.map_err(|e| e.to_string())?;
                        if e.file_type().is_file()
                            && e.path().extension().is_some_and(|s| s == "md")
                        {
                            let relative = e
                                .path()
                                .strip_prefix(directory)
                                .map_err(|e| e.to_string())?;
                            let rel = packages::portable_relative(relative)?;
                            let logical = format!("claude/{rel}");
                            if let Some(path) = claimed_names.get(logical.as_str()) {
                                if *path != e.path() {
                                    continue;
                                }
                            } else if claimed_paths.contains_key(e.path()) {
                                continue;
                            } else {
                                let allowed = match permits_untracked {
                                    Some(allowed) => allowed,
                                    None => {
                                        let allowed =
                                            layout.permits_untracked(db, project, directory)?;
                                        permits_untracked = Some(allowed);
                                        allowed
                                    }
                                };
                                if !allowed {
                                    continue;
                                }
                            }
                            if !claude_names.insert(logical.clone()) {
                                continue;
                            }
                            report_file(e.path())?;
                            seen.insert(scoped_resource_id(db, project, "memory", &logical)?);
                            let result = (|| {
                                collect(
                                    db,
                                    project,
                                    Scanned {
                                        kind: "memory",
                                        source: "claude",
                                        logical: &logical,
                                        title: &rel,
                                        files: vec![scan_cache::package_file(
                                            db,
                                            &blobs,
                                            e.path(),
                                            "content.md",
                                        )?],
                                        paths: vec![e.path().into()],
                                        native_id: None,
                                        native_parent: None,
                                    },
                                    &mut seen,
                                )?;
                                Ok(())
                            })();
                            crate::sync::record_result(
                                db,
                                &format!("{scan_id}:scan:{logical}"),
                                result,
                            )?;
                        }
                    }
                }
                Ok(())
            })();
            crate::sync::record_result(
                db,
                &format!("{scan_id}:scan:claude-memory"),
                claude_result,
            )?;
            struct CodexSummary {
                path: PathBuf,
                name: String,
                thread: Option<String>,
                updated_at: String,
            }
            let [legacy, current] = native::codex_memory_stores(&codex);
            let mut legacy_summaries = BTreeMap::new();
            let mut summary_files: BTreeMap<String, CodexSummary> = BTreeMap::new();
            for store in [&legacy, &current] {
                let result = (|| {
                    let summaries = store.join("rollout_summaries");
                    for dir in [store.as_path(), &summaries] {
                        match fs::symlink_metadata(dir) {
                            Ok(metadata) if metadata.is_dir() => {}
                            Ok(_) => {
                                return Err("Codex memory directory is a symlink or file".into())
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                            Err(e) => return Err(e.to_string()),
                        }
                    }
                    for entry in fs::read_dir(&summaries).map_err(|e| e.to_string())? {
                        let entry = entry.map_err(|e| e.to_string())?;
                        let path = entry.path();
                        if path.extension().is_none_or(|e| e != "md")
                            || !entry.file_type().map_err(|e| e.to_string())?.is_file()
                        {
                            continue;
                        }
                        let meta = match scan_cache::codex_summary_meta(db, &path) {
                            Ok(meta) => meta,
                            Err(error) => {
                                crate::sync::record_result(
                                    db,
                                    &format!("{scan_id}:scan:{}", path.display()),
                                    Err(error),
                                )?;
                                continue;
                            }
                        };
                        let belongs = meta
                            .cwd
                            .as_deref()
                            .is_some_and(|p| Path::new(p).starts_with(&root));
                        let name = entry.file_name().to_string_lossy().into_owned();
                        let thread = meta.thread;
                        if store == &legacy {
                            legacy_summaries.insert(name.clone(), (belongs, thread.clone()));
                        }
                        if !belongs {
                            continue;
                        }
                        let key = thread
                            .as_ref()
                            .map(|id| format!("{id}.md"))
                            .unwrap_or_else(|| name.clone());
                        let updated_at = meta.updated_at;
                        if summary_files
                            .get(&key)
                            .is_none_or(|old| updated_at > old.updated_at)
                        {
                            summary_files.insert(
                                key,
                                CodexSummary {
                                    path,
                                    name,
                                    thread,
                                    updated_at,
                                },
                            );
                        }
                    }
                    Ok(())
                })();
                crate::sync::record_result(
                    db,
                    &format!(
                        "{scan_id}:scan:{}",
                        store.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    result,
                )?;
            }
            let durable = legacy.join("MEMORY.md");
            let mut covered = BTreeSet::new();
            let durable_result = (|| {
                if legacy_summaries.is_empty() {
                    return Ok(());
                }
                match fs::symlink_metadata(&durable) {
                    Ok(metadata) if metadata.is_file() => {}
                    Ok(_) => return Err("Codex MEMORY.md is not a regular file".into()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                    Err(e) => return Err(e.to_string()),
                }
                let text = fs::read_to_string(&durable).map_err(|e| e.to_string())?;
                let references =
                    regex::Regex::new(r"(?m)^\s*-\s*([^\s]+\.md)").map_err(|e| e.to_string())?;
                for section in text.split("\n# ") {
                    let refs = references
                        .captures_iter(section)
                        .filter_map(|c| {
                            Path::new(&c[1])
                                .file_name()
                                .map(|name| name.to_string_lossy().to_string())
                        })
                        .collect::<Vec<_>>();
                    if refs.is_empty()
                        || !refs
                            .iter()
                            .all(|r| legacy_summaries.get(r).is_some_and(|(belongs, _)| *belongs))
                    {
                        continue;
                    }
                    let title = section
                        .lines()
                        .next()
                        .unwrap_or("Learned memory")
                        .trim_start_matches('#')
                        .trim();
                    let name = format!("{}.md", &db::digest(title.as_bytes())[..20]);
                    let bytes = section.as_bytes();
                    collect(
                        db,
                        project,
                        Scanned {
                            kind: "memory",
                            source: "codex",
                            logical: &format!("codex/entries/{name}"),
                            title,
                            files: vec![
                                json!({"path":"content.md","hash":db::blob(bytes)?,"size":bytes.len(),"executable":false}),
                            ],
                            paths: vec![durable.clone()],
                            native_id: None,
                            native_parent: None,
                        },
                        &mut seen,
                    )?;
                    covered.extend(refs);
                }
                Ok(())
            })();
            crate::sync::record_result(
                db,
                &format!("{scan_id}:scan:codex-durable"),
                durable_result,
            )?;
            let covered_threads: BTreeSet<_> = covered
                .iter()
                .filter_map(|name| legacy_summaries.get(name)?.1.as_ref())
                .collect();
            for (
                key,
                CodexSummary {
                    path, name, thread, ..
                },
            ) in summary_files
            {
                if (path.starts_with(&legacy) && covered.contains(&name))
                    || thread
                        .as_ref()
                        .is_some_and(|id| covered_threads.contains(id))
                {
                    continue;
                }
                let result = (|| {
                    report_file(&path)?;
                    collect(
                        db,
                        project,
                        Scanned {
                            kind: "memory",
                            source: "codex",
                            logical: &format!("codex/summaries/{key}"),
                            title: &name,
                            files: vec![scan_cache::package_file(db, &blobs, &path, "content.md")?],
                            paths: vec![path],
                            native_id: None,
                            native_parent: None,
                        },
                        &mut seen,
                    )
                })();
                crate::sync::record_result(
                    db,
                    &format!("{scan_id}:scan:codex-summaries/{key}"),
                    result,
                )?;
            }
            Ok(())
        })();
        memory_complete = result.is_ok();
        crate::sync::record_result(db, &format!("{scan_id}:scan:memory"), result)?;
    }
    if crate::projects::sharing_allowed(project, "skill") {
        let mut skills: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for folder in [".agents/skills", ".claude/skills"] {
            let directory = root.join(folder);
            if !directory.exists()
                || (project["catalogOnly"] == true
                    && packages::check_existing_directory(&root, &directory).is_err())
            {
                continue;
            }
            for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
                let e = entry.map_err(|e| e.to_string())?;
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || !e.path().join("SKILL.md").is_file() {
                    continue;
                }
                skills.entry(name).or_default().push(e.path());
            }
        }
        for (name, paths) in skills {
            report_file(&paths[0].join("SKILL.md"))?;
            let id = scoped_resource_id(db, project, "skill", &name)?;
            seen.insert(id.clone());
            let result = (|| {
                if !db::get(db, &format!("installation:{id}"))?.is_null() {
                    return Err(
                        "Skill installation recovery pending; local copies preserved".into(),
                    );
                }
                if project["catalogOnly"] == true {
                    let copies = paths
                        .iter()
                        .map(|p| scan_cache::skill_directory(db, &blobs, p).map(|f| (p, json!(f))))
                        .collect::<Result<Vec<_>>>()?;
                    if copies.windows(2).any(|pair| pair[0].1 != pair[1].1) {
                        return Err(
                            "Local skill copies differ; resolve them before sharing this skill"
                                .into(),
                        );
                    }
                    return collect(
                        db,
                        project,
                        Scanned {
                            kind: "skill",
                            source: "shared",
                            logical: &name,
                            title: &name,
                            files: copies[0].1.as_array().ok_or("Missing skill files")?.clone(),
                            paths: paths.clone(),
                            native_id: None,
                            native_parent: None,
                        },
                        &mut seen,
                    );
                }
                let mut b = binding(db, &id)?;
                let empty = manifest_hash(&json!([]));
                let removed = b["paths"].as_array().is_some_and(|mapped| {
                    mapped.iter().enumerate().any(|(i, p)| {
                        b["guards"][i].as_str().is_some_and(|h| h != empty)
                            && p.as_str().is_some_and(|p| !Path::new(p).exists())
                    })
                });
                if removed && b["mirrorReview"] != true {
                    collect(
                        db,
                        project,
                        Scanned {
                            kind: "skill",
                            source: "shared",
                            logical: &name,
                            title: &name,
                            files: vec![],
                            paths: vec![],
                            native_id: None,
                            native_parent: None,
                        },
                        &mut seen,
                    )?;
                    return Ok(());
                }
                let pending:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM outbox WHERE json_extract(value,'$.resource.resourceId')=?)",[&id],|r|r.get(0)).map_err(|e|e.to_string())?;
                let base = b["base"].clone();
                let copies = paths
                    .iter()
                    .map(|p| scan_cache::skill_directory(db, &blobs, p).map(|f| (p, json!(f))))
                    .collect::<Result<Vec<_>>>()?;
                if project["governed"] == true
                    && crate::skill_reconciliation::defer_scan(
                        db, project, &id, &name, &mut b, &copies,
                    )?
                {
                    return Ok(());
                }
                if project["governed"] != true
                    && base["revision"].as_u64().unwrap_or(0) == 0
                    && copies.windows(2).any(|pair| pair[0].1 != pair[1].1)
                {
                    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
                    for (path, files) in &copies {
                        let mut resource = json!({"resourceId":id,"kind":"skill","source":"shared","logicalPath":name,"title":name,"files":files,"deleted":false});
                        crate::sources::scope(project, &mut resource);
                        crate::governance::capture(&tx, project, &resource, &json!([path]))?;
                    }
                    let held = if project["captureOnly"] == true {
                        replaceable_held(&tx, project, &id)?
                    } else {
                        None
                    };
                    if (project["captureOnly"] != true && b["mirrorReview"] != true)
                        || held.is_some()
                    {
                        for queued in db::rows(&tx, "SELECT value FROM outbox WHERE project=? AND json_extract(value,'$.resource.resourceId')=?", &[&project_id, &id])? {
                            crate::governance::capture(&tx, project, &queued["resource"], &json!(paths))?;
                        }
                        if let Some(held) = held {
                            for row in held {
                                discard_held(
                                    &tx,
                                    row["id"].as_str().ok_or("Missing held request ID")?,
                                )?;
                            }
                        } else {
                            tx.execute("DELETE FROM outbox WHERE project=? AND json_extract(value,'$.resource.resourceId')=?", params![project_id,id]).map_err(|e|e.to_string())?;
                        }
                    }
                    b["mirrorReview"] = json!(true);
                    db::upsert(&tx, "bindings", &id, project_id, &b)?;
                    tx.commit().map_err(|e| e.to_string())?;
                    error(db, &id, SKILL_MIRROR_REVIEW)?;
                    seen.insert(id.clone());
                    return Ok(());
                }
                if b["mirrorReview"] == true && !pending {
                    b["mirrorReview"] = json!(false);
                    db::upsert(db, "bindings", &id, project_id, &b)?;
                }
                let unchanged = |files: &Value, noted: &str| {
                    unchanged_since(
                        "skill",
                        &manifest_hash(files),
                        noted,
                        &base["files"],
                        || rests_on(db, &id, &base, pending),
                    )
                };
                let mut changed = Vec::new();
                for copy in &copies {
                    let (path, files) = copy;
                    let guard = b["paths"]
                        .as_array()
                        .and_then(|mapped| mapped.iter().position(|p| p.as_str() == path.to_str()))
                        .and_then(|index| b["guards"][index].as_str())
                        .or_else(|| b["lastSeenHash"].as_str());
                    if let Some(guard) = guard {
                        if !unchanged(files, guard)? {
                            changed.push(copy);
                        }
                    }
                }
                let mut selected_index = changed
                    .first()
                    .and_then(|(path, _)| copies.iter().position(|(p, _)| p == path));
                if let (None, Some(last)) = (selected_index, b["lastSeenHash"].as_str()) {
                    for (index, (_, files)) in copies.iter().enumerate() {
                        if unchanged(files, last)? {
                            selected_index = Some(index);
                            break;
                        }
                    }
                }
                let selected_index = selected_index.unwrap_or(0);
                let selected = copies[selected_index].0.clone();
                let selected_files = copies[selected_index]
                    .1
                    .as_array()
                    .ok_or("Missing skill files")?
                    .clone();
                collect(
                    db,
                    project,
                    Scanned {
                        kind: "skill",
                        source: "shared",
                        logical: &name,
                        title: &name,
                        files: selected_files,
                        paths: vec![
                            selected.clone(),
                            if selected == root.join(".agents/skills").join(&name) {
                                root.join(".claude/skills").join(&name)
                            } else {
                                root.join(".agents/skills").join(&name)
                            },
                        ],
                        native_id: None,
                        native_parent: None,
                    },
                    &mut seen,
                )?;
                if project["governed"] != true
                    && changed.len() > 1
                    && (changed[0].1 != changed[1].1 || project["captureOnly"] == true)
                    && (!pending || project["captureOnly"] == true)
                {
                    let mut input = json!({"version":2,"id":Uuid::new_v4().to_string(),"projectId":project_id,"deviceId":db::device(db)?,"baseRevision":base["revision"].as_u64().unwrap_or(0),"resource":{"resourceId":id,"kind":"skill","source":"shared","logicalPath":name,"title":name,"files":changed[1].1,"deleted":false}});
                    crate::sources::scope(project, &mut input["resource"]);
                    if !queue_scanned(
                        db,
                        project,
                        &input,
                        std::slice::from_ref(changed[1].0),
                        None,
                    )? {
                        return Ok(());
                    }
                    let mut b = binding(db, &id)?;
                    if let Some(i) = b["paths"].as_array().and_then(|mapped| {
                        mapped
                            .iter()
                            .position(|p| p.as_str() == changed[1].0.to_str())
                    }) {
                        b["guards"][i] = json!(manifest_hash(&changed[1].1));
                        db::upsert(db, "bindings", &id, project_id, &b)?;
                    }
                }
                Ok(())
            })();
            crate::sync::record_result(db, &format!("{scan_id}:scan:skills/{name}"), result)?;
        }
    }
    let mut sessions_complete = true;
    let unattributed_pattern = format!("{}*", history::UNATTRIBUTED_SESSION_PREFIX);
    let unattributed_paths: BTreeSet<_> = db::rows(
        db,
        "SELECT json_quote(source) FROM errors WHERE source GLOB ?",
        &[&unattributed_pattern],
    )?
    .into_iter()
    .filter_map(|source| source.as_str().map(str::to_owned))
    .collect();
    if crate::projects::sharing_allowed(project, "plan") {
        for source in ["codex", "claude"] {
            let directory = plans::project_directory(&root, source)?;
            plans::check_path(&root, &directory)?;
            if !directory.try_exists().map_err(|e| e.to_string())? {
                continue;
            }
            for entry in WalkDir::new(&directory).follow_links(false) {
                let entry = entry.map_err(|e| e.to_string())?;
                if entry.file_type().is_symlink() {
                    return Err("Symlinked plans are excluded; deletions paused".into());
                }
                if !entry.file_type().is_file()
                    || entry
                        .path()
                        .extension()
                        .is_none_or(|s| !s.eq_ignore_ascii_case("md"))
                {
                    continue;
                }
                let relative = entry
                    .path()
                    .strip_prefix(&directory)
                    .map_err(|e| e.to_string())?;
                let relative = packages::portable_relative(relative)?;
                let logical = format!("{source}/files/{relative}");
                report_file(entry.path())?;
                if let Err(err) = collect_plan_file(
                    db,
                    &blobs,
                    project,
                    source,
                    &logical,
                    entry.path(),
                    &mut seen,
                ) {
                    error(
                        db,
                        &format!("{scan_id}:scan:{}", entry.path().display()),
                        &err,
                    )?;
                }
            }
        }
    }
    if crate::projects::sharing_allowed(project, "session")
        || crate::projects::sharing_allowed(project, "plan")
    {
        let sources = crate::worktrees::session_sources(db, project)?;
        let home = crate::worktrees::home()?;
        let session_scope =
            crate::worktrees::SessionScope::new(db, project, &root, &sources, &home)?;
        let topology = session_scope.cache_scope()?;
        let governed_sync = project["governed"] == true && project["catalogOnly"] != true;
        // Agent sessions are listed by the Library and shared automatically,
        // but never captured for a deleted project: the agent keeps them.
        let include_snapshots =
            crate::projects::sharing_allowed(project, "session") && project["captureOnly"] != true;
        let governed_snapshot_handoffs =
            include_snapshots && project["catalogOnly"] == true && project["governed"] == true;
        // As in the Library, Pi and OpenCode sessions carry no handoff context.
        let binds_handoffs = |tool: &str| governed_sync && !matches!(tool, "pi" | "opencode");
        let (handoff_scope, _) =
            session_handoff_scope(db, project_id, governed_sync || governed_snapshot_handoffs)?;
        let share_plans = crate::projects::sharing_allowed(project, "plan");
        let needs_session_blobs =
            project["catalogOnly"] != true && crate::projects::sharing_allowed(project, "session");
        let codex_index = history::CodexSegmentIndex::new(&codex);
        let mut plan_dirs: HashMap<(PathBuf, &'static str), Result<PathBuf>> = HashMap::new();
        let mut last_history_progress = None;
        // A sync reads an agent's sessions only while the service is known to
        // store them; until then they stay private and unqueued.
        let library = project["catalogOnly"] == true;
        let mut agents = Vec::new();
        for source in crate::agent_sessions::SOURCES {
            if include_snapshots
                && (library || crate::agent_sessions::shared_automatically(db, source)?)
            {
                agents.push(source);
            }
        }
        if (agents.contains(&"opencode") || agents.contains(&"antigravity"))
            && mirrors_due(db, project, &scan_id, &root)?
        {
            let relevant = |cwd: &Path| session_scope.checkout_scope(cwd).is_some();
            let opencode = if agents.contains(&"opencode") {
                crate::opencode_sessions::refresh(
                    db,
                    &root,
                    &relevant,
                    (!library)
                        .then(|| Instant::now() + crate::opencode_sessions::automatic_exports()),
                )
            } else {
                Ok(true)
            };
            let antigravity = if agents.contains(&"antigravity") {
                crate::antigravity_sessions::refresh(db, &relevant)
            } else {
                Ok(())
            };
            // Previously mirrored sessions stay listed; nothing is removed. A
            // sync leaves a failure for the next refresh instead of holding the
            // project, and the Library shows it.
            if library {
                if let Err(err) = &opencode {
                    error(db, &format!("{scan_id}:scan:opencode"), err)?;
                    sessions_complete = false;
                }
                if let Err(err) = &antigravity {
                    error(db, &format!("{scan_id}:scan:antigravity"), err)?;
                    sessions_complete = false;
                }
            }
            // Exports a sync ran out of time for continue at the next sync.
            if opencode != Ok(false) {
                db::set(
                    db,
                    &mirrors_key(&scan_id),
                    &json!({"root":root,"at":chrono::Utc::now().timestamp_millis()}),
                )?;
            }
        }
        for (tool, directory) in session_directories(&codex, &claude, include_snapshots)? {
            if crate::agent_sessions::snapshot_source(tool) && !agents.contains(&tool) {
                continue;
            }
            // An agent session that cannot be read does not hold up removing
            // deleted Codex or Claude sessions.
            let complete = sessions_complete;
            if !directory.exists() {
                if !crate::agent_sessions::snapshot_source(tool) {
                    sessions_complete = false;
                }
                continue;
            }
            for entry in WalkDir::new(&directory).follow_links(false) {
                let e = entry.map_err(|e| e.to_string())?;
                if !e.file_type().is_file()
                    || !(e.path().extension().is_some_and(|s| s == "jsonl")
                        || (tool == "codex" && crate::history::is_session(e.path())))
                {
                    continue;
                }
                let unattributed = format!(
                    "{}{}",
                    history::UNATTRIBUTED_SESSION_PREFIX,
                    e.path().display()
                );
                if let Some(progress) = progress {
                    if last_history_progress
                        .is_none_or(|last: Instant| last.elapsed() >= Duration::from_millis(100))
                    {
                        progress("Reading local history", None);
                        last_history_progress = Some(Instant::now());
                    }
                }
                let negative =
                    history::NegativeAttribution::new(project, &root, &topology, tool, e.path());
                let cached_unrelated = negative
                    .as_ref()
                    .map(|cache| cache.contains(db))
                    .transpose()?
                    .unwrap_or(false);
                if cached_unrelated {
                    if unattributed_paths.contains(&unattributed) {
                        db.execute("DELETE FROM errors WHERE source=?", [&unattributed])
                            .map_err(|e| e.to_string())?;
                    }
                    continue;
                }
                let leaf_stamp = scan_cache::FileStamp::of(e.path());
                let session_cache_key = scan_cache::session_key(project, &root, tool, e.path());
                if let Some(stamp) = &leaf_stamp {
                    if let Some(cached) = scan_cache::load_session(db, &session_cache_key)? {
                        if cached.topology == topology
                            && cached.handoff_scope == handoff_scope
                            && cached.stamps_match(e.path(), stamp)
                        {
                            if let Some(checkout) =
                                session_scope.for_session(tool, &cached.id, &cached.cwd)?
                            {
                                let codex_status = if tool == "codex" {
                                    Some(codex_index.current_path(e.path(), &cached.id))
                                } else {
                                    None
                                };
                                match codex_status {
                                    Some(Ok(latest)) if latest != e.path() => {
                                        if unattributed_paths.contains(&unattributed) {
                                            db.execute(
                                                "DELETE FROM errors WHERE source=?",
                                                [&unattributed],
                                            )
                                            .map_err(|e| e.to_string())?;
                                        }
                                        continue;
                                    }
                                    Some(Err(_)) => {}
                                    _ => {
                                        let ancestors_valid = tool != "codex"
                                            || cached.ancestors_match(&codex_index, &checkout);
                                        let need_plans =
                                            !crate::agent_sessions::snapshot_source(tool)
                                                && !checkout.historical
                                                && share_plans;
                                        let current_plans_dir = if need_plans {
                                            resolve_plans_dir(&mut plan_dirs, &checkout.scope, tool)
                                                .ok()
                                        } else {
                                            None
                                        };
                                        let plans_ready = !need_plans
                                            || (cached.plans_checked
                                                && current_plans_dir.is_some()
                                                && cached.plans_dir == current_plans_dir);
                                        if ancestors_valid
                                            && plans_ready
                                            && cached.blobs_present(
                                                &blobs,
                                                needs_session_blobs,
                                                need_plans,
                                            )
                                        {
                                            if unattributed_paths.contains(&unattributed) {
                                                db.execute(
                                                    "DELETE FROM errors WHERE source=?",
                                                    [&unattributed],
                                                )
                                                .map_err(|e| e.to_string())?;
                                            }
                                            report_file(e.path())?;
                                            session_scope.pin(&checkout, tool, &cached.id)?;
                                            if binds_handoffs(tool) {
                                                native::bind_handoff(
                                                    db,
                                                    project_id,
                                                    &cached.id,
                                                    &[],
                                                )?;
                                            }
                                            let has_plan_file =
                                                if let Some(plans_dir) = &current_plans_dir {
                                                    collect_session_plan_refs(
                                                        db,
                                                        &blobs,
                                                        project,
                                                        project_id,
                                                        &scan_id,
                                                        e.path(),
                                                        tool,
                                                        &cached.id,
                                                        &checkout,
                                                        plans_dir,
                                                        &cached.plan_refs,
                                                        &mut seen,
                                                    )?
                                                } else {
                                                    false
                                                };
                                            if !need_plans
                                                || tool != "claude"
                                                || !cached.had_plan_file
                                                || has_plan_file
                                            {
                                                if current_plans_dir.is_some() {
                                                    collect_session_embedded_plans(
                                                        db,
                                                        &blobs,
                                                        project,
                                                        &scan_id,
                                                        tool,
                                                        &cached.id,
                                                        has_plan_file,
                                                        &cached.embedded_plans,
                                                        &mut seen,
                                                    )?;
                                                }
                                                // Codex renames a thread without changing its rollout.
                                                let title = (tool == "codex")
                                                    .then(|| native::codex_thread_title(&cached.id))
                                                    .flatten()
                                                    .unwrap_or_else(|| cached.title.clone());
                                                let result = collect(
                                                    db,
                                                    project,
                                                    Scanned {
                                                        kind: "session",
                                                        source: tool,
                                                        logical: &cached.logical,
                                                        title: &title,
                                                        files: cached.files,
                                                        paths: vec![e.path().into()],
                                                        native_id: Some(&cached.id),
                                                        native_parent: if project["catalogOnly"]
                                                            == true
                                                        {
                                                            cached.native_parent.as_deref()
                                                        } else {
                                                            None
                                                        },
                                                    },
                                                    &mut seen,
                                                );
                                                if result.is_err() {
                                                    sessions_complete = false;
                                                }
                                                crate::sync::record_result(
                                                    db,
                                                    &format!(
                                                        "{scan_id}:scan:{}",
                                                        e.path().display()
                                                    ),
                                                    result,
                                                )?;
                                                continue;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                // Codex, Pi, OpenCode and Antigravity put the working directory in the first record.
                let unrelated_prefix = matches!(tool, "codex" | "pi" | "opencode" | "antigravity")
                    && session_scope.holds_session(tool, e.path())? == Some(false);
                if unrelated_prefix {
                    if let Some(cache) = &negative {
                        cache.remember(db, e.path())?;
                    }
                    if unattributed_paths.contains(&unattributed) {
                        db.execute("DELETE FROM errors WHERE source=?", [&unattributed])
                            .map_err(|e| e.to_string())?;
                    }
                    continue;
                }
                let bytes = match history::read_session(e.path()) {
                    Ok(bytes) => {
                        if unattributed_paths.contains(&unattributed) {
                            db.execute("DELETE FROM errors WHERE source=?", [&unattributed])
                                .map_err(|e| e.to_string())?;
                        }
                        bytes
                    }
                    Err(err) => {
                        if err == history::SESSION_SIZE_ERROR {
                            let oversized_stamp = leaf_stamp.as_ref().filter(|_| {
                                project["catalogOnly"] == true
                                    && crate::projects::sharing_allowed(project, "session")
                            });
                            if let Some(stamp) = oversized_stamp {
                                let result = collect_oversized_session(
                                    db,
                                    project,
                                    &session_scope,
                                    &codex_index,
                                    tool,
                                    e.path(),
                                    stamp,
                                    &mut seen,
                                );
                                if !matches!(result, Ok(false)) {
                                    if unattributed_paths.contains(&unattributed) {
                                        db.execute(
                                            "DELETE FROM errors WHERE source=?",
                                            [&unattributed],
                                        )
                                        .map_err(|e| e.to_string())?;
                                    }
                                    sessions_complete &= result.is_ok();
                                    crate::sync::record_result(
                                        db,
                                        &format!("{scan_id}:scan:{}", e.path().display()),
                                        result.map(|_| ()),
                                    )?;
                                    continue;
                                }
                            }
                            match history::session_cwd_prefix(e.path(), tool) {
                                None => {
                                    error(db, &unattributed, history::UNATTRIBUTED_SESSION_ERROR)?;
                                    sessions_complete = false;
                                    continue;
                                }
                                Some(cwd) => {
                                    db.execute(
                                        "DELETE FROM errors WHERE source=?",
                                        [&unattributed],
                                    )
                                    .map_err(|e| e.to_string())?;
                                    if session_scope.checkout_scope(&cwd).is_none() {
                                        if let Some(cache) = &negative {
                                            cache.remember(db, e.path())?;
                                        }
                                        continue;
                                    }
                                }
                            }
                        }
                        error(db, &format!("{scan_id}:scan:{}", e.path().display()), &err)?;
                        sessions_complete = false;
                        continue;
                    }
                };
                let leaf_bytes_len = bytes.len();
                let records = match native::complete_records(&bytes) {
                    Ok(r) => r,
                    Err(err) => {
                        error(db, &format!("{scan_id}:scan:{}", e.path().display()), &err)?;
                        sessions_complete = false;
                        continue;
                    }
                };
                let (id, cwd, title) = match native::session_info(tool, &records) {
                    Ok(v) => v,
                    Err(err) => {
                        let attributable = native::session_cwd(tool, &records).map_or_else(
                            |_| {
                                records.iter().any(|r| {
                                    r["cwd"]
                                        .as_str()
                                        .or(r["payload"]["cwd"].as_str())
                                        .is_some_and(|p| {
                                            session_scope.checkout_scope(Path::new(p)).is_some()
                                        })
                                })
                            },
                            |cwd| session_scope.checkout_scope(&cwd).is_some(),
                        );
                        if attributable {
                            report_file(e.path())?;
                            error(db, &format!("{scan_id}:scan:{}", e.path().display()), &err)?;
                            sessions_complete = false;
                        } else if native::session_cwd(tool, &records).is_ok() {
                            if let Some(cache) = &negative {
                                cache.remember(db, e.path())?;
                            }
                        }
                        continue;
                    }
                };
                let Some(checkout) = session_scope.for_session(tool, &id, &cwd)? else {
                    if let Some(cache) = &negative {
                        cache.remember(db, e.path())?;
                    }
                    continue;
                };
                if scan_cache::is_reconciling() {
                    if let Some(cache) = &negative {
                        cache.forget(db)?;
                    }
                }
                report_file(e.path())?;
                if tool == "codex" {
                    match codex_index.current_path(e.path(), &id) {
                        Ok(latest) if latest != e.path() => continue,
                        Err(err) => {
                            error(db, &format!("{scan_id}:scan:{}", e.path().display()), &err)?;
                            sessions_complete = false;
                            continue;
                        }
                        _ => (),
                    }
                }
                if tool == "claude"
                    && e.path()
                        .file_stem()
                        .is_none_or(|name| name.to_string_lossy() != id)
                {
                    continue;
                }
                if tool == "codex" && !history::eligible_codex_session(db, &id, &records)? {
                    continue;
                }
                session_scope.pin(&checkout, tool, &id)?;
                let handoff = crate::session_forks::handoff_origin(db, project, tool, &records)?;
                if governed_snapshot_handoffs && tool == "antigravity" && handoff.is_some() {
                    native::bind_handoff(db, project_id, &id, &records)?;
                }
                let logical = session_logical(tool, &id, handoff.as_ref())?;
                let native_parent =
                    crate::session_forks::native_parent(tool, &id, &records).map(str::to_owned);
                let checkout_scope = &checkout.scope;
                let snapshot = match crate::history::session_snapshot(
                    tool,
                    e.path(),
                    leaf_bytes_len,
                    records,
                    leaf_stamp,
                    (!checkout.historical).then_some(checkout_scope.as_path()),
                    (tool == "codex").then_some(&codex_index),
                ) {
                    Ok(snapshot) => snapshot,
                    Err(err) => {
                        error(
                            db,
                            &format!("{scan_id}:scan:{}", e.path().display()),
                            &String::from(err),
                        )?;
                        sessions_complete = false;
                        continue;
                    }
                };
                if binds_handoffs(tool) {
                    native::bind_handoff(db, project_id, &id, &snapshot.redacted_records)?;
                }
                let mut can_cache = !snapshot.deps.is_empty();
                let mut plans_checked = false;
                let mut cached_had_plan_file = false;
                let mut cached_plans_dir = None;
                let mut cached_plan_refs = Vec::new();
                let mut cached_embedded_plans = Vec::new();
                if !crate::agent_sessions::snapshot_source(tool)
                    && !checkout.historical
                    && share_plans
                {
                    let mut has_plan_file = false;
                    let mut plan_refs_ok = false;
                    match resolve_plans_dir(&mut plan_dirs, checkout_scope, tool) {
                        Ok(plans_dir) => {
                            match plans::references(
                                tool,
                                checkout_scope,
                                &snapshot.redacted_records,
                            ) {
                                Ok(paths) => {
                                    cached_plan_refs = paths;
                                    plan_refs_ok = true;
                                    has_plan_file = collect_session_plan_refs(
                                        db,
                                        &blobs,
                                        project,
                                        project_id,
                                        &scan_id,
                                        e.path(),
                                        tool,
                                        &id,
                                        &checkout,
                                        &plans_dir,
                                        &cached_plan_refs,
                                        &mut seen,
                                    )?;
                                }
                                Err(err) => {
                                    can_cache = false;
                                    error(
                                        db,
                                        &format!("{scan_id}:scan:plans:{}", e.path().display()),
                                        &err,
                                    )?;
                                }
                            }
                            if plan_refs_ok {
                                cached_plans_dir = Some(plans_dir);
                            }
                        }
                        Err(err) => {
                            can_cache = false;
                            error(
                                db,
                                &format!("{scan_id}:scan:plans:{}", e.path().display()),
                                &err,
                            )?;
                        }
                    }
                    let mut embedded_ok = true;
                    for (name, text) in plans::embedded(tool, &snapshot.redacted_records) {
                        if tool == "claude" && has_plan_file {
                            continue;
                        }
                        match plans::content(text.as_bytes()) {
                            Ok(file) => {
                                let plan = scan_cache::CachedEmbeddedPlan {
                                    name: name.to_owned(),
                                    title: plans::title(&text, "Plan"),
                                    file,
                                    origin_hash: db::digest(text.as_bytes()),
                                };
                                if let Err(err) = collect_embedded_plan(
                                    db,
                                    &blobs,
                                    project,
                                    tool,
                                    &format!("{tool}/sessions/{id}/{}", plan.name),
                                    &plan,
                                    &mut seen,
                                ) {
                                    embedded_ok = false;
                                    can_cache = false;
                                    error(
                                        db,
                                        &format!("{scan_id}:scan:plan:{tool}/{id}/{}", plan.name),
                                        &err,
                                    )?;
                                } else {
                                    cached_embedded_plans.push(plan);
                                }
                            }
                            Err(err) => {
                                embedded_ok = false;
                                can_cache = false;
                                error(
                                    db,
                                    &format!("{scan_id}:scan:plan:{tool}/{id}/{name}"),
                                    &err,
                                )?;
                            }
                        }
                    }
                    if plan_refs_ok && embedded_ok {
                        plans_checked = true;
                        cached_had_plan_file = has_plan_file;
                    }
                }
                let files = snapshot.content.manifest();
                let result = collect_with_session(
                    db,
                    project,
                    Scanned {
                        kind: "session",
                        source: tool,
                        logical: &logical,
                        title: &title,
                        files: files.clone(),
                        paths: vec![e.path().into()],
                        native_id: Some(&id),
                        native_parent: if project["catalogOnly"] == true {
                            native_parent.as_deref()
                        } else {
                            None
                        },
                    },
                    &mut seen,
                    Some(ScannedSession::Snapshot(&snapshot.content)),
                );
                if result.is_ok() && can_cache {
                    scan_cache::save_session(
                        db,
                        &session_cache_key,
                        &scan_cache::CachedSession {
                            topology: topology.clone(),
                            handoff_scope: handoff_scope.clone(),
                            deps: snapshot.deps,
                            ancestor_candidates: snapshot.ancestor_candidates,
                            ancestor_cwds: snapshot.ancestor_cwds,
                            id,
                            cwd,
                            title,
                            raw_hash: (files.len() == 1
                                && matches!(tool, "claude" | "codex")
                                && e.path().extension().and_then(|ext| ext.to_str())
                                    == Some("jsonl"))
                            .then(|| db::digest(&bytes)),
                            files,
                            logical,
                            native_parent,
                            plans_checked,
                            had_plan_file: cached_had_plan_file,
                            plans_dir: cached_plans_dir,
                            plan_refs: cached_plan_refs,
                            embedded_plans: cached_embedded_plans,
                        },
                    )?;
                }
                if result.is_err() {
                    sessions_complete = false;
                }
                crate::sync::record_result(
                    db,
                    &format!("{scan_id}:scan:{}", e.path().display()),
                    result,
                )?;
            }
            if crate::agent_sessions::snapshot_source(tool) {
                sessions_complete = complete;
            }
        }
    }
    if project["catalogOnly"] == true {
        return Ok(());
    }
    if project["governed"] == true {
        for queued in db::rows(db,"SELECT json_object('id',id,'value',json(value),'error',error) FROM outbox WHERE project=? AND json_extract(value,'$.resource.kind')='plan'",&[&project_id])? {
            let mut change=queued["value"].clone();
            if !crate::sources::matches(project, &change["resource"]) { continue; }
            let mut known=change["resource"]["contextSources"].as_array().cloned().unwrap_or_default();
            for source in scanned_sources(db,project,change["resource"]["logicalPath"].as_str().ok_or("Missing plan path")?,None)?.as_array().cloned().unwrap_or_default() {if !known.contains(&source){known.push(source);}}
            if change["resource"]["contextSources"]!=json!(known) {
                let old_id=queued["id"].as_str().ok_or("Missing request ID")?;
                let held=held_capture_key(old_id);
                let tx=db.unchecked_transaction().map_err(|e|e.to_string())?;
                if earlier_plans.contains(old_id)
                    || (project["captureOnly"] == true
                        && (!queued["error"].is_null() || !held_in_deletion(&db::get(&tx, &held)?, project))) {
                    continue;
                }
                let new_id=Uuid::new_v4().to_string();change["id"]=json!(new_id);change["resource"]["contextSources"]=json!(known);
                tx.execute("UPDATE outbox SET id=?,value=?,error=NULL WHERE id=?",params![new_id,change.to_string(),old_id]).map_err(|e|e.to_string())?;
                tx.execute("UPDATE meta SET key=? WHERE key=?",params![held_capture_key(&new_id),held]).map_err(|e|e.to_string())?;
                tx.commit().map_err(|e|e.to_string())?;
            }
        }
    }
    for b in db::rows(
        db,
        "SELECT value FROM bindings WHERE project=?",
        &[&project_id],
    )? {
        let base = &b["base"];
        if crate::pi_sessions::is_private_copy(&b) || !crate::sources::matches(project, base) {
            continue;
        }
        let Some(id) = base["resourceId"].as_str() else {
            continue;
        };
        if seen.contains(id) || base["deleted"] == true || b["needsCopy"] == true {
            continue;
        }
        let result = (|| {
            let kind = base["kind"].as_str().unwrap_or("");
            if !crate::projects::sharing_allowed(project, kind) {
                return Ok(());
            }
            if kind == "plan" {
                if let Some(path) = b["paths"][0].as_str() {
                    let path = Path::new(path);
                    if path.starts_with(root.join(".orka/plans"))
                        && path.try_exists().map_err(|e| e.to_string())?
                    {
                        plans::check_path(&root, path)?;
                        collect_plan_file(
                            db,
                            &blobs,
                            project,
                            base["source"].as_str().ok_or("Missing plan source")?,
                            base["logicalPath"].as_str().ok_or("Missing plan path")?,
                            path,
                            &mut seen,
                        )?;
                        return Ok(());
                    }
                }
            }
            if project["governed"] == true && matches!(kind, "memory" | "skill") {
                if crate::governance::protected(base)
                    && b["paths"].is_array()
                    && b["base"]["deleted"] != true
                {
                    let mut next = b.clone();
                    if crate::sync::live_hash(&b, kind, &root)?
                        .iter()
                        .any(|h| h != &local_manifest_hash(kind, &base["files"]))
                    {
                        next["installationState"] = json!("locally_modified");
                        db::upsert(
                            db,
                            "bindings",
                            base["resourceId"].as_str().ok_or("Missing resource")?,
                            project_id,
                            &next,
                        )?;
                    }
                }
                return Ok(());
            }
            if kind == "session"
                && (!sessions_complete || crate::agent_sessions::snapshot_source(&base["source"]))
            {
                // A snapshot source's session belongs to its agent. Losing the
                // local mirror never deletes what was shared.
                return Ok(());
            }
            if kind == "memory"
                && (!memory_complete || base["source"] == "codex" || base["source"] == "claude")
            {
                return Ok(());
            }
            if kind == "plan"
                && base["logicalPath"]
                    .as_str()
                    .is_some_and(|p| p.contains("/sessions/"))
            {
                return Ok(());
            }
            let paths = b["paths"].as_array().ok_or("Missing binding paths")?;
            for p in paths {
                Path::new(p.as_str().ok_or("Invalid path")?)
                    .try_exists()
                    .map_err(|e| e.to_string())?;
            }
            let codex_archived = if kind == "session" && base["source"] == "codex" {
                if let (Some(path), Some(native_id)) = (
                    paths.first().and_then(Value::as_str),
                    b["nativeId"].as_str(),
                ) {
                    crate::history::current_path(Path::new(path), native_id)?
                        .starts_with(native::codex_home()?.join("archived_sessions"))
                } else {
                    false
                }
            } else {
                false
            };
            if !codex_archived
                && (paths.is_empty()
                    || paths
                        .iter()
                        .any(|p| p.as_str().is_some_and(|p| Path::new(p).exists())))
            {
                return Ok(());
            }
            if kind == "session"
                && native::active(
                    db,
                    b["nativeId"].as_str().unwrap_or(""),
                    base["source"].as_str().unwrap_or(""),
                )
            {
                return Ok(());
            }
            collect(
                db,
                project,
                Scanned {
                    kind,
                    source: base["source"].as_str().ok_or("Missing source")?,
                    logical: base["logicalPath"].as_str().ok_or("Missing logical path")?,
                    title: base["title"].as_str().ok_or("Missing title")?,
                    files: vec![],
                    paths: vec![],
                    native_id: b["nativeId"].as_str(),
                    native_parent: None,
                },
                &mut seen,
            )?;
            Ok(())
        })();
        crate::sync::record_result(db, &format!("{scan_id}:scan:{id}"), result)?;
    }
    if let Some(detail) = progress_state.borrow_mut().1.take() {
        crate::sync::progress(db, "Checking local files", Some(&detail), 0, None)?;
    }
    Ok(())
}
pub fn memory_index(db: &rusqlite::Connection, project: &Value) -> Result<()> {
    for source in crate::sources::views(project) {
        let result = source_memory_index(db, &source);
        crate::sync::record_result(
            db,
            &format!(
                "{}:memory-index:{}",
                project["id"].as_str().unwrap_or(""),
                source["sourceId"].as_str().unwrap_or("default")
            ),
            result,
        )?;
    }
    Ok(())
}

fn memory_index_fingerprint(
    project: &Value,
    memory_id: &str,
    blobs: &db::BlobStore,
    resources: &[Value],
) -> String {
    let entries: Vec<Value> = resources
        .iter()
        .map(|r| {
            let blobs_present = r["files"]
                .as_array()
                .is_some_and(|files| blobs.all_present(files));
            json!([
                r["resourceId"],
                r["sourceId"],
                r["revision"],
                r["logicalPath"],
                r["title"],
                r["source"],
                r["updatedAt"],
                r["updatedBy"],
                r["memory"],
                r["access"],
                r["files"],
                blobs_present
            ])
        })
        .collect();
    db::digest(
        json!([
            memory_id,
            project["governed"],
            project["sourceId"],
            project["path"],
            entries
        ])
        .to_string()
        .as_bytes(),
    )
}

fn memory_index_cache_valid(
    blobs: &db::BlobStore,
    root: &Path,
    index_path: &Path,
    fingerprint: &str,
    cached: &scan_cache::CachedMemoryIndex,
) -> bool {
    if cached.fingerprint != fingerprint {
        return false;
    }
    if scan_cache::FileStamp::of(index_path).as_ref() != Some(&cached.index_stamp) {
        return false;
    }
    let mut checked_parents = HashSet::new();
    for target in &cached.targets {
        let Some(parent) = target.path.parent() else {
            return false;
        };
        if checked_parents.insert(parent)
            && packages::check_existing_directory(root, parent).is_err()
        {
            return false;
        }
        if scan_cache::FileStamp::of(&target.path).as_ref() != Some(&target.stamp)
            || !blobs.present(&target.hash, target.size)
        {
            return false;
        }
    }
    true
}

fn source_memory_index(db: &rusqlite::Connection, project: &Value) -> Result<()> {
    let Some(raw) = project["path"].as_str() else {
        return Ok(());
    };
    crate::sources::validate(project)?;
    crate::governance::detach_legacy_memory(db, project)?;
    let root = Path::new(raw);
    let directory = root.join(".orka/memory");
    packages::safe_directory(root, &directory)?;
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let memory_id = project["sourceId"]
        .as_str()
        .map(|source| format!("{project_id}:{source}"))
        .unwrap_or(project_id.into());
    let resources=db::rows(db,"SELECT value FROM resources WHERE project=? AND json_extract(value,'$.kind')='memory' AND json_extract(value,'$.deleted')=0 ORDER BY id",&[&project_id])?;
    let error_glob = format!("{memory_id}:memory-index:*");
    let has_errors: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM errors WHERE source GLOB ?)",
            [&error_glob],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    let blobs = db::BlobStore::current()?;
    let index_path = directory.join("index.md");
    let fingerprint = memory_index_fingerprint(project, &memory_id, &blobs, &resources);
    let cache_key = scan_cache::memory_index_key(project_id, &memory_id);
    if !has_errors {
        if let Some(cached) = scan_cache::load_memory_index(db, &cache_key)? {
            if memory_index_cache_valid(&blobs, root, &index_path, &fingerprint, &cached) {
                db::set(
                    db,
                    &format!("contextSources:{project_id}"),
                    &json!(cached.sources),
                )?;
                return Ok(());
            }
        }
    }
    #[cfg(test)]
    scan_cache::record_memory_index_build(&memory_id);
    let canonical_text: HashMap<String, String> = memory_context::catalog(db, project)?
        .into_iter()
        .filter_map(|entry| {
            entry.resource["resourceId"]
                .as_str()
                .map(|id| (id.to_owned(), entry.text))
        })
        .collect();
    if has_errors {
        db.execute("DELETE FROM errors WHERE source GLOB ?", [&error_glob])
            .map_err(|e| e.to_string())?;
    }
    let superseded = resources
        .iter()
        .flat_map(|r| {
            r["memory"]["supersedes"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    let mut text=String::from("# Shared project knowledge\n\nUse these as scoped reference facts. Keep personal learning in your native memory. Submit changes through Orka; local drafts are private.\n\n");
    let mut sources = Vec::new();
    let mut targets = Vec::new();
    let mut had_error = false;
    let mut cacheable = true;
    let mut checked_parents = HashSet::new();
    for r in resources {
        if !crate::sources::matches(project, &r) || r["access"]["mode"] == "hidden" {
            continue;
        }
        if project["governed"] == true
            && (crate::governance::protected(&r) || superseded.contains(&r["resourceId"]))
        {
            continue;
        }
        let id = r["resourceId"].as_str().ok_or("Missing resource")?;
        let result: Result<(String, Option<scan_cache::CachedMemoryIndexTarget>)> = (|| {
            let target = if project["governed"] == true {
                directory.join("resources").join(id).join("content.md")
            } else {
                directory.join(packages::safe_relative(
                    r["logicalPath"].as_str().ok_or("Missing memory path")?,
                )?)
            };
            let file = r["files"]
                .as_array()
                .and_then(|v| v.first())
                .ok_or("Missing memory file")?;
            let hash = file["hash"].as_str().ok_or("Missing hash")?;
            let size = file["size"].as_u64().ok_or("Missing size")?;
            let parent = target.parent().ok_or("No parent")?;
            let before = scan_cache::FileStamp::of(&target);
            let is_regular = before.is_some();
            let mut local_file: Option<Value> = None;
            if project["governed"] == true && target.is_file() {
                if !checked_parents.contains(parent) {
                    packages::check_existing_directory(root, parent)?;
                    checked_parents.insert(parent.to_path_buf());
                }
                let local = if is_regular {
                    scan_cache::package_file(db, &blobs, &target, "content.md")?
                } else {
                    packages::file(&target, "content.md")?
                };
                if local["hash"] != file["hash"] {
                    let mut draft = r.clone();
                    draft["files"] = json!([local]);
                    crate::governance::capture(db, project, &draft, &json!([target]))?;
                }
                local_file = Some(local);
            }
            let owned_content;
            let content = if let Some(text) = canonical_text.get(id) {
                text.as_str()
            } else {
                owned_content =
                    String::from_utf8(db::blob_read(hash)?).map_err(|_| "Memory must be UTF-8")?;
                owned_content.as_str()
            };
            let parent_safe_existing = checked_parents.contains(parent)
                || packages::check_existing_directory(root, parent)
                    .map(|()| {
                        checked_parents.insert(parent.to_path_buf());
                    })
                    .is_ok();
            let already_written = if is_regular && parent_safe_existing && blobs.present(hash, size)
            {
                let local = match local_file {
                    Some(local) => local,
                    None => scan_cache::package_file(db, &blobs, &target, "content.md")?,
                };
                local["hash"] == file["hash"]
                    && local["size"] == file["size"]
                    && local["executable"] == file["executable"]
            } else {
                false
            };
            let stamp = if already_written {
                before.filter(|stamp| scan_cache::FileStamp::of(&target).as_ref() == Some(stamp))
            } else {
                packages::write_file(root, &target, file)?;
                checked_parents.insert(parent.to_path_buf());
                scan_cache::verified_stamp(&target, hash, size)
            };
            let cached_target = stamp.map(|stamp| scan_cache::CachedMemoryIndexTarget {
                path: target.clone(),
                stamp,
                hash: hash.to_owned(),
                size,
            });
            if !canonical_text.contains_key(id) {
                return Ok((String::new(), cached_target));
            }
            Ok((
                format!(
                    "## {} [{}]\nScope: {} | Author: {} | Resource: {}\nFile: {}\n{}\n\n",
                    r["title"].as_str().unwrap_or("Knowledge"),
                    r["memory"]["provider"]
                        .as_str()
                        .or(r["source"].as_str())
                        .unwrap_or("shared"),
                    r["memory"]["scope"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("project"),
                    r["updatedBy"].as_str().unwrap_or("unknown"),
                    id,
                    target.display(),
                    memory_context::preview(content)
                ),
                cached_target,
            ))
        })();
        let source = format!("{memory_id}:memory-index:{id}");
        match result {
            Ok((entry, cached_target)) => {
                if let Some(target) = cached_target {
                    targets.push(target);
                } else {
                    cacheable = false;
                }
                if entry.is_empty() {
                    continue;
                }
                text.push_str(&entry);
                sources.push(json!(id));
            }
            Err(err) => {
                had_error = true;
                error(db, &source, &err)?;
            }
        }
    }
    db::set(db, &format!("contextSources:{project_id}"), &json!(sources))?;
    let index_hash = db::digest(text.as_bytes());
    let index_size = text.len() as u64;
    let mut index_stamp = scan_cache::verified_stamp(&index_path, &index_hash, index_size);
    if index_stamp.is_none() {
        db::atomic(&index_path, text.as_bytes())?;
        index_stamp = scan_cache::verified_stamp(&index_path, &index_hash, index_size);
    }
    if !had_error && cacheable {
        if let Some(index_stamp) = index_stamp {
            scan_cache::save_memory_index(
                db,
                &cache_key,
                &scan_cache::CachedMemoryIndex {
                    fingerprint,
                    index_stamp,
                    targets,
                    sources,
                },
            )?;
        }
    } else {
        scan_cache::clear_memory_index(db, &cache_key)?;
    }
    Ok(())
}
