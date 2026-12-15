//! OpenCode keeps sessions in its own database. Orka reads them only through
//! OpenCode's `session list` and `session export` commands, then mirrors each
//! export as one JSONL snapshot that the session indexer reads like a file
//! transcript. Orka never writes OpenCode's data.
use crate::{
    compat,
    db::{self, Result},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT: u64 = 256 * 1024 * 1024;

/// How long a sync spends exporting changed sessions while it holds the
/// project. The next sync exports the sessions left over.
pub(crate) fn automatic_exports() -> Duration {
    #[cfg(test)]
    if let Some(budget) = TEST_EXPORTS.with(std::cell::Cell::get) {
        return budget;
    }
    COMMAND_TIMEOUT
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_EXPORTS: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

/// Sessions whose export failed earlier in this run of Orka, with how many
/// times in a row it timed out. They are exported last, so one slow session
/// cannot use up every sync's time.
static FAILED_EXPORTS: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());

/// Sessions a sync ran out of time for before their export had all of a sync's
/// time, whether it stopped the export or never started it. The next refresh
/// exports them first.
static CUT_EXPORTS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// For each connected folder, the sessions whose export timed out with all of a
/// sync's time since its last finished refresh. Its later syncs skip them until
/// the next interval.
static WAITING_EXPORTS: Mutex<BTreeMap<PathBuf, BTreeSet<String>>> = Mutex::new(BTreeMap::new());

/// How many times in a row a session's export timed out.
#[cfg(test)]
pub(crate) fn timeouts(id: &str) -> u32 {
    FAILED_EXPORTS
        .lock()
        .map_or(0, |failed| failed.get(id).copied().unwrap_or(0))
}

/// Timeouts in a row after which a session's export is logged as stuck.
const STUCK_AFTER: u32 = 3;

/// Orka-owned mirror of OpenCode exports, one `<session id>.jsonl` per session.
pub(crate) fn directory() -> Result<PathBuf> {
    Ok(db::root()?.join("opencode-sessions"))
}

/// The data home OpenCode uses from Orka's environment. Launches pass it on
/// so a terminal shell opens the same database that Orka imported into.
pub(crate) fn data_home() -> Result<PathBuf> {
    Ok(
        match std::env::var_os("XDG_DATA_HOME").filter(|p| !p.is_empty()) {
            Some(path) if Path::new(&path).is_absolute() => PathBuf::from(path),
            _ => db::home()?.join(".local/share"),
        },
    )
}

fn data_files() -> Result<Vec<PathBuf>> {
    let database = data_home()?.join("opencode/opencode.db");
    Ok(vec![database.with_extension("db-wal"), database])
}

/// Changes whenever OpenCode commits to its database, so unchanged history
/// costs a few stat calls instead of a CLI launch on every scan.
fn fingerprint() -> Result<Value> {
    let mut parts = Vec::new();
    for path in data_files()? {
        let state = fs::metadata(&path).ok().map(|meta| {
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|time| time.as_nanos().to_string());
            json!([meta.len(), modified])
        });
        parts.push(state.unwrap_or(Value::Null));
    }
    Ok(json!(parts))
}

pub(crate) fn binary() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if std::env::var_os("ORKA_TEST_HOME").is_some() {
        // Tests never read the developer's own OpenCode history.
        return std::env::var_os("ORKA_TEST_OPENCODE").map(PathBuf::from);
    }
    first_supported(crate::native::installed("opencode").ok()?)
}

/// An older OpenCode earlier in the search order must not hide a newer one.
fn first_supported(candidates: Vec<PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find(|binary| supported(binary))
}

/// OpenCode 2.4 added `--standalone`, which keeps Orka off OpenCode's
/// background service, and `--session` for opening a session. A completed
/// answer is cached until the executable is replaced or changed.
fn supported(binary: &Path) -> bool {
    static CHECKED: Mutex<Option<HashMap<PathBuf, (Value, bool)>>> = Mutex::new(None);
    let state = fs::metadata(binary).ok().and_then(|meta| {
        let identity = compat::path_identity(binary, &meta).ok()?;
        let modified = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        Some(json!([
            identity,
            meta.len(),
            modified,
            compat::meta_ctime(&meta)
        ]))
    });
    let cached = CHECKED.lock().ok().and_then(|checked| {
        checked
            .as_ref()?
            .get(binary)
            .filter(|(seen, _)| Some(seen) == state.as_ref())
            .map(|(_, ok)| *ok)
    });
    if let Some(ok) = cached {
        return ok;
    }
    // A launch that fails or times out is checked again next time.
    #[cfg(unix)]
    let cwd = Path::new("/");
    #[cfg(windows)]
    let Some(cwd) = binary.parent() else {
        return false;
    };
    let Ok(help) = run(binary, cwd, &["--help"]) else {
        return false;
    };
    let help = String::from_utf8_lossy(&help);
    let ok = help.contains("--session") && help.contains("--standalone");
    if let (Some(state), Ok(mut checked)) = (state, CHECKED.lock()) {
        checked
            .get_or_insert_with(HashMap::new)
            .insert(binary.to_path_buf(), (state, ok));
    }
    ok
}

/// Whether only copies too old for Orka are installed.
pub(crate) fn only_unsupported() -> bool {
    #[cfg(debug_assertions)]
    if std::env::var_os("ORKA_TEST_HOME").is_some() {
        return false;
    }
    crate::native::installed("opencode").is_ok_and(|found| !found.is_empty())
}

fn run(binary: &Path, cwd: &Path, args: &[&str]) -> Result<Vec<u8>> {
    run_until(binary, cwd, args, Instant::now() + COMMAND_TIMEOUT)
}

const TIMED_OUT: &str = "OpenCode did not respond in time";

fn run_until(binary: &Path, cwd: &Path, args: &[&str], deadline: Instant) -> Result<Vec<u8>> {
    let mut command = Command::new(binary);
    command
        .args(args)
        .env("XDG_DATA_HOME", data_home()?)
        .current_dir(cwd)
        .env("PATH", crate::native::cli_path(binary))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Its own process group, so a timeout also stops whatever it started.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not run OpenCode: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("OpenCode output unavailable")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        (&mut stdout)
            .take(MAX_OUTPUT + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            #[cfg(unix)]
            if let Ok(group) = i32::try_from(child.id()) {
                // SAFETY: signals only the group this child leads.
                unsafe { libc::killpg(group, libc::SIGKILL) };
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(TIMED_OUT.into());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let bytes = reader
        .join()
        .map_err(|_| "OpenCode output unavailable")?
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("OpenCode could not read its sessions".into());
    }
    if bytes.len() as u64 > MAX_OUTPUT {
        return Err("OpenCode session is too large to share".into());
    }
    Ok(bytes)
}

/// Turn one `opencode session export` document into snapshot records.
pub(crate) fn records(export: &Value) -> Result<Vec<Value>> {
    let info = &export["info"];
    let id = info["id"].as_str().ok_or("Missing OpenCode session ID")?;
    let cwd = info["location"]["directory"]
        .as_str()
        .ok_or("Missing OpenCode session directory")?;
    let mut records = vec![json!({
        "type": "opencode.session",
        "version": 1,
        "id": id,
        "cwd": cwd,
        "info": info,
    })];
    records.extend(
        export["messages"]
            .as_array()
            .ok_or("Missing OpenCode messages")?
            .iter()
            .map(|message| {
                json!({"type": "opencode.message", "message": without_orka_context(message)})
            }),
    );
    crate::native::session_info("opencode", &records)?;
    Ok(records)
}

/// Orka's OpenCode plugin keeps the context it adds to a prompt in that
/// message's `metadata.orka`. The context was chosen for this person, so
/// snapshots, shares and imported copies leave it out.
fn without_orka_context(message: &Value) -> Value {
    let mut message = message.clone();
    if let Some(fields) = message.as_object_mut() {
        if let Some(metadata) = fields.get_mut("metadata").and_then(Value::as_object_mut) {
            if metadata.remove("orka").is_some() && metadata.is_empty() {
                fields.remove("metadata");
            }
        }
    }
    message
}

/// The `info.time.updated` stamp of a mirrored session, read from its header.
fn mirrored_update(path: &Path) -> Option<Value> {
    let file = fs::File::open(path).ok()?;
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(file), &mut line).ok()?;
    let header: Value = serde_json::from_str(&line).ok()?;
    (header["type"] == "opencode.session").then(|| header["info"]["time"]["updated"].clone())
}

/// The working directory a mirrored session records, once it validates.
pub(crate) fn mirrored_cwd(path: &Path) -> Option<PathBuf> {
    let file = fs::File::open(path).ok()?;
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(file), &mut line).ok()?;
    let header: Value = serde_json::from_str(&line).ok()?;
    crate::native::session_cwd("opencode", std::slice::from_ref(&header)).ok()
}

pub(crate) fn mirror(directory: &Path, records: &[Value]) -> Result<PathBuf> {
    let id = records[0]["id"]
        .as_str()
        .ok_or("Missing OpenCode session ID")?;
    if !crate::session_translation::opencode_session_id(id) {
        return Err("Invalid OpenCode session ID".into());
    }
    let path = directory.join(format!("{id}.jsonl"));
    db::atomic(&path, &crate::native::encode(records))?;
    compat::set_permissions_owner_rw(&path)?;
    Ok(path)
}

fn ensure_directory(directory: &Path) -> Result<()> {
    if fs::symlink_metadata(directory).is_ok_and(|meta| !meta.is_dir()) {
        return Err("OpenCode session mirror is not a folder".into());
    }
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    compat::set_permissions_owner_rwx(directory)
}

/// Bring the mirror up to date for OpenCode sessions started under `root`.
/// `relevant` decides which listed directories belong to the connected folder
/// (including its worktrees). Sessions OpenCode no longer lists for those
/// directories leave the mirror; a listing failure removes nothing. No export
/// starts or keeps running past `deadline`; `Ok(false)` means changed sessions
/// were left for the next refresh, which should not wait for the interval. A
/// session that times out with all of a sync's time is tried once per
/// interval.
pub(crate) fn refresh(
    db: &rusqlite::Connection,
    root: &Path,
    relevant: &dyn Fn(&Path) -> bool,
    deadline: Option<Instant>,
) -> Result<bool> {
    let refreshed = refresh_mirrors(db, root, relevant, deadline);
    if deadline.is_some() && refreshed != Ok(false) {
        // A sync's refresh that finished, or failed, ends the interval for
        // this folder: the next one tries each waiting session again.
        if let Ok(mut waiting) = WAITING_EXPORTS.lock() {
            waiting.remove(root);
        }
    }
    refreshed
}

fn refresh_mirrors(
    db: &rusqlite::Connection,
    root: &Path,
    relevant: &dyn Fn(&Path) -> bool,
    deadline: Option<Instant>,
) -> Result<bool> {
    let Some(binary) = binary() else {
        if only_unsupported() {
            return Err("Install OpenCode 2.4 or later to list its sessions.".into());
        }
        return Ok(true);
    };
    let directory = directory()?;
    let key = format!("opencodeMirror:{}", root.display());
    let source = json!({"fingerprint": fingerprint()?, "binary": binary});
    let saved = db::get(db, &key)?;
    // The listing only changes when OpenCode writes its database. Relevance is
    // checked again on every scan because worktrees can change on their own.
    let listed = if saved["source"] == source && saved["sessions"].is_array() {
        saved["sessions"].clone()
    } else {
        serde_json::from_slice::<Value>(&run(
            &binary,
            root,
            &[
                "session",
                "list",
                "--standalone",
                "--format",
                "json",
                "--max-count",
                "100000",
            ],
        )?)
        .ok()
        .filter(Value::is_array)
        .ok_or("Unknown OpenCode session list format")?
    };
    let sessions = listed
        .as_array()
        .ok_or("Unknown OpenCode session list format")?;
    ensure_directory(&directory)?;
    let mut current = HashSet::new();
    let mut failures = Vec::new();
    if sessions.len() >= 100000 {
        failures.push("OpenCode session listing reached its limit".into());
    }
    let mut changed = Vec::new();
    for session in sessions {
        let (Some(id), Some(cwd)) = (session["id"].as_str(), session["directory"].as_str()) else {
            failures.push("Incomplete OpenCode session list entry".into());
            continue;
        };
        if !crate::session_translation::opencode_session_id(id) || !Path::new(cwd).is_absolute() {
            failures.push("Invalid OpenCode session list entry".into());
            continue;
        }
        if !relevant(Path::new(cwd)) {
            continue;
        }
        current.insert(id.to_owned());
        let path = directory.join(format!("{id}.jsonl"));
        if mirrored_update(&path).is_none_or(|updated| updated != session["updated"])
            || mirrored_cwd(&path).as_deref() != Some(Path::new(cwd))
        {
            changed.push((id, cwd));
        }
    }
    let failed = |id: &str| {
        FAILED_EXPORTS
            .lock()
            .is_ok_and(|failed| failed.contains_key(id))
    };
    let cut = |id: &str| CUT_EXPORTS.lock().is_ok_and(|cut| cut.contains(id));
    let stop = |id: &str| {
        if let Ok(mut cut) = CUT_EXPORTS.lock() {
            cut.insert(id.to_owned());
        }
    };
    let waiting = |id: &str| {
        WAITING_EXPORTS
            .lock()
            .is_ok_and(|waiting| waiting.get(root).is_some_and(|ids| ids.contains(id)))
    };
    changed.sort_by_key(|(id, _)| (!cut(id), failed(id)));
    // A sync's refresh is finished once each changed session is exported or
    // has had all of a sync's time in this interval.
    let mut complete = true;
    let mut first = true;
    for (id, cwd) in changed {
        if deadline.is_some() && waiting(id) {
            continue;
        }
        let until = Instant::now() + COMMAND_TIMEOUT;
        let until = deadline.map_or(until, |deadline| deadline.min(until));
        if Instant::now() >= until {
            stop(id);
            complete = false;
            continue;
        }
        if let Ok(mut cut) = CUT_EXPORTS.lock() {
            cut.remove(id);
        }
        let exported = run_until(
            &binary,
            root,
            &["session", "export", "--standalone", id],
            until,
        )
        .and_then(|bytes| {
            serde_json::from_slice::<Value>(&bytes)
                .map_err(|_| "Unknown OpenCode export format".into())
        })
        .and_then(|export| records(&export));
        // The first export has all the time the sync has left after the
        // listing. One after it that runs out of that time was stopped early,
        // not slow: it is not counted as timing out, and the next sync exports
        // it first. One that timed out with all of it waits for the next
        // interval.
        let whole = deadline.is_some() && first;
        let cut_short = deadline.is_some() && !first;
        first = false;
        if exported.as_ref().is_err_and(|error| error == TIMED_OUT) {
            if cut_short {
                stop(id);
                complete = false;
                continue;
            }
            if whole {
                if let Ok(mut waiting) = WAITING_EXPORTS.lock() {
                    waiting
                        .entry(root.to_owned())
                        .or_default()
                        .insert(id.to_owned());
                }
            }
        }
        let result = match exported {
            Ok(records) if records[0]["id"] == id && records[0]["cwd"] == cwd => {
                mirror(&directory, &records)?;
                Ok(())
            }
            Ok(_) => Err(format!(
                "{id}: OpenCode exported a different session or directory"
            )),
            Err(error) => Err(format!("{id}: {error}")),
        };
        if let Ok(mut failed) = FAILED_EXPORTS.lock() {
            match &result {
                Ok(()) => {
                    failed.remove(id);
                }
                Err(error) => {
                    let timeouts = failed.entry(id.to_owned()).or_default();
                    *timeouts = if error.ends_with(TIMED_OUT) {
                        *timeouts + 1
                    } else {
                        0
                    };
                    if *timeouts == STUCK_AFTER {
                        eprintln!(
                            "OpenCode did not export session {id} in time {STUCK_AFTER} times in a row. Its new turns stay unshared until it does."
                        );
                    }
                }
            }
        }
        failures.extend(result.err());
    }
    if !failures.is_empty() {
        // A sync that left changed sessions unexported continues at the next
        // sync, retrying these after the others.
        if !complete {
            return Ok(false);
        }
        return Err(format!(
            "Some OpenCode sessions could not be read: {}",
            failures.join("; ")
        ));
    }
    for entry in fs::read_dir(&directory).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let Some(id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|_| path.extension().is_some_and(|ext| ext == "jsonl"))
        else {
            continue;
        };
        if !current.contains(id) && mirrored_cwd(&path).is_some_and(|cwd| relevant(&cwd)) {
            fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
    }
    db::set(db, &key, &json!({"source": source, "sessions": listed}))?;
    Ok(complete)
}

/// OpenCode identifiers: a prefix, six bytes of millisecond time and a
/// counter (inverted for sessions, which sort newest first), then 14 random
/// base62 characters. Imports keep IDs, so every copy needs fresh ones.
fn new_id(prefix: &str, descending: bool, counter: u64) -> String {
    const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64);
    let mut value = millis.wrapping_mul(0x1000).wrapping_add(counter);
    if descending {
        value = !value;
    }
    let random: String = uuid::Uuid::new_v4().as_bytes()[..14]
        .iter()
        .map(|byte| BASE62[usize::from(*byte) % BASE62.len()] as char)
        .collect();
    format!("{prefix}_{:012x}{random}", value & 0xffff_ffff_ffff)
}

/// An `opencode session export` document for a new copy of `records` that
/// starts in `root`. Message order and content are kept; identities are new.
pub(crate) fn copy_export(records: &[Value], root: &Path) -> Result<Value> {
    let mut info = records
        .first()
        .filter(|header| header["type"] == "opencode.session")
        .map(|header| header["info"].clone())
        .ok_or("Missing OpenCode session header")?;
    let id = new_id("ses", true, 0);
    info["id"] = json!(id);
    info["location"] = json!({"directory": root});
    if let Some(info) = info.as_object_mut() {
        // OpenCode requires projectID in the export and replaces it on import
        // using the destination directory. Native lineage stays with the original.
        for key in ["share", "parentID", "fork", "revert", "subpath"] {
            info.remove(key);
        }
    }
    let messages = records[1..]
        .iter()
        .enumerate()
        .map(|(index, record)| {
            let mut message = without_orka_context(&record["message"]);
            message["id"] = json!(new_id("msg", false, index as u64));
            message
        })
        .collect::<Vec<_>>();
    Ok(json!({"info": info, "messages": messages}))
}

/// Records to copy: the person's own mirrored export when it still matches,
/// so the copy keeps every turn, otherwise the stored redacted snapshot.
fn fork_records(db: &rusqlite::Connection, resource: &Value) -> Result<Vec<Value>> {
    if let Ok(Some(binding)) = crate::local_resources::native_binding(db, resource) {
        let own = binding["paths"][0]
            .as_str()
            .map(PathBuf::from)
            .filter(|path| {
                directory()
                    .and_then(|home| home.canonicalize().map_err(|e| e.to_string()))
                    .is_ok_and(|home| path.canonicalize().is_ok_and(|path| path.starts_with(home)))
            })
            .and_then(|path| crate::history::read_session(&path).ok())
            .and_then(|bytes| crate::native::complete_records(&bytes).ok())
            .filter(|records| {
                crate::native::session_info("opencode", records)
                    .is_ok_and(|(id, _, _)| binding["nativeId"] == id)
            });
        if let Some(records) = own {
            return Ok(records);
        }
    }
    let mut records = crate::history::resource_records(resource)?;
    records
        .iter_mut()
        .for_each(crate::session_redaction::SessionRedactor::redact);
    Ok(records)
}

/// Import a new copy of an OpenCode session into OpenCode for the connected
/// checkout, mirror it, and return the fork binding.
pub(crate) fn fork(db: &rusqlite::Connection, project: &Value, resource: &Value) -> Result<Value> {
    let root = Path::new(project["path"].as_str().ok_or("Connect a folder first")?);
    let binary = binary().ok_or("Install OpenCode to open this session")?;
    let export = copy_export(&fork_records(db, resource)?, root)?;
    let mut records = records(&export)?;
    let id = records[0]["id"]
        .as_str()
        .ok_or("Missing OpenCode session ID")?
        .to_owned();
    let staging = db::root()?.join("opencode-imports");
    ensure_directory(&staging)?;
    let file = tempfile::Builder::new()
        .suffix(".json")
        .tempfile_in(&staging)
        .map_err(|e| e.to_string())?;
    fs::write(file.path(), export.to_string()).map_err(|e| e.to_string())?;
    let directory_arg = root.to_string_lossy();
    let file_arg = file.path().to_string_lossy();
    let output = run(
        &binary,
        root,
        &[
            "session",
            "import",
            "--standalone",
            "--directory",
            &directory_arg,
            &file_arg,
        ],
    )?;
    if !String::from_utf8_lossy(&output)
        .lines()
        .any(|line| line.trim() == format!("Imported session: {id}"))
    {
        return Err("OpenCode did not import the session copy".into());
    }
    let directory = directory()?;
    ensure_directory(&directory)?;
    let path = mirror(&directory, &records)?;
    // The stored snapshot, like every other cached session, is redacted.
    records
        .iter_mut()
        .for_each(crate::session_redaction::SessionRedactor::redact);
    let bytes = crate::native::encode(&records);
    let mut base = resource.clone();
    let fields = base
        .as_object_mut()
        .ok_or("Invalid OpenCode session resource")?;
    for key in [
        "paths",
        "nativeId",
        "local",
        "localChanges",
        "sharedRevision",
        "localForkId",
        "nativeForkParentId",
    ] {
        fields.remove(key);
    }
    base["resourceId"] = json!(uuid::Uuid::new_v4());
    base["files"] = json!([{"path":"session.jsonl","hash":db::blob(&bytes)?,"size":bytes.len(),"executable":false}]);
    Ok(json!({"base":base,"nativeId":id,"paths":[path]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    const TEST_CWD: &str = if cfg!(windows) {
        "C:/work/app"
    } else {
        "/work/app"
    };

    #[cfg(unix)]
    fn fake_cli(directory: &Path, name: &str, help: &str) -> PathBuf {
        let path = directory.join(name);
        fs::write(&path, format!("#!/bin/sh\nprintf '%s\\n' '{help}'\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Every OpenCode found with `home` as the home folder and `path` ahead
    /// of the real `PATH`. Copies installed on this machine are found too.
    #[cfg(unix)]
    fn installed_from(home: &Path, path: &[&Path]) -> Vec<PathBuf> {
        let _lock = crate::tests::SERIAL
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let saved = (std::env::var_os("ORKA_TEST_HOME"), std::env::var_os("PATH"));
        let mut listed: Vec<_> = path.iter().map(|path| path.to_path_buf()).collect();
        listed.extend(saved.1.iter().flat_map(std::env::split_paths));
        std::env::set_var("ORKA_TEST_HOME", home);
        std::env::set_var("PATH", std::env::join_paths(listed).unwrap());
        let found = crate::native::installed("opencode");
        for (key, value) in [("ORKA_TEST_HOME", saved.0), ("PATH", saved.1)] {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        found.unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn the_opencode_installer_copy_and_path_are_searched_before_package_manager_folders() {
        let home = tempfile::tempdir().unwrap();
        let installer = home.path().join(".opencode/bin");
        let local = home.path().join(".local/bin");
        let listed = home.path().join("listed");
        for directory in [&installer, &local, &listed] {
            fs::create_dir_all(directory).unwrap();
        }
        let old = fake_cli(&installer, "opencode", "-s, --session");
        let current = fake_cli(&listed, "opencode", "--session --standalone");
        fake_cli(&local, "opencode", "--session --standalone");
        let found = installed_from(home.path(), &[&listed, &installer]);
        let position = |path: &Path| found.iter().position(|found| found == path).unwrap();
        assert_eq!(position(&old), 0);
        assert!(position(&current) < position(&local.join("opencode")));
        assert_eq!(found.iter().filter(|path| **path == old).count(), 1);
        // The older installer copy is skipped for the next copy on PATH.
        assert_eq!(first_supported(found), Some(current));
    }

    #[cfg(unix)]
    #[test]
    fn the_desktop_app_cli_is_used_when_no_supported_standalone_copy_is_installed() {
        let home = tempfile::tempdir().unwrap();
        let installer = home.path().join(".opencode/bin");
        let manager = home.path().join(".volta/bin");
        let app = home
            .path()
            .join("Applications/OpenCode.app/Contents/Resources");
        for directory in [&installer, &manager, &app] {
            fs::create_dir_all(directory).unwrap();
        }
        // Only the fixture's copies are compared, not this machine's.
        let found = || -> Vec<PathBuf> {
            installed_from(home.path(), &[])
                .into_iter()
                .filter(|path| path.starts_with(home.path()))
                .collect()
        };
        // An app older than 2.4 is found, and fails the same check as any copy.
        let bundled = fake_cli(&app, "opencode-cli", "-s, --session");
        assert_eq!(found(), [bundled.as_path()]);
        assert_eq!(first_supported(found()), None);
        fake_cli(&app, "opencode-cli", "--session --standalone");
        assert_eq!(first_supported(found()).as_ref(), Some(&bundled));
        // A standalone copy too old for Orka does not hide the app's.
        let old = fake_cli(&installer, "opencode", "-s, --session");
        assert_eq!(found(), [old.as_path(), bundled.as_path()]);
        assert_eq!(first_supported(found()).as_ref(), Some(&bundled));
        // A supported standalone copy wins, wherever it is installed.
        let standalone = fake_cli(&manager, "opencode", "--session --standalone");
        assert_eq!(
            found(),
            [old.as_path(), standalone.as_path(), bundled.as_path()]
        );
        assert_eq!(first_supported(found()), Some(standalone));
    }

    #[cfg(unix)]
    #[test]
    fn an_older_opencode_earlier_in_the_search_does_not_hide_a_supported_one() {
        let directory = tempfile::tempdir().unwrap();
        let old = fake_cli(
            directory.path(),
            "old",
            "-s, --session  session id to continue",
        );
        let current = fake_cli(
            directory.path(),
            "current",
            "--session, -s string  Session ID --standalone  Run with a private server",
        );
        let broken = directory.path().join("broken");
        fs::write(&broken, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&broken, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            first_supported(vec![broken.clone(), old.clone(), current.clone()]),
            Some(current.clone())
        );
        assert_eq!(first_supported(vec![old.clone(), broken]), None);
        // Upgrading a copy in place is noticed despite the cached answer.
        fake_cli(
            directory.path(),
            "old",
            "--session --standalone and more help text",
        );
        assert_eq!(first_supported(vec![old.clone(), current]), Some(old));
        // A copy that failed to start is checked again instead of staying hidden.
        let ready = directory.path().join("ready");
        let blocked = directory.path().join("blocked");
        fs::write(
            &blocked,
            format!(
                "#!/bin/sh\n[ -f '{}' ] || exit 1\necho '--session --standalone'\n",
                ready.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&blocked, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(first_supported(vec![blocked.clone()]), None);
        fs::write(&ready, "").unwrap();
        assert_eq!(first_supported(vec![blocked.clone()]), Some(blocked));
    }

    fn export() -> Value {
        json!({
            "info": {"id": "ses_abc123", "title": "Fix login", "location": {"directory": TEST_CWD}, "time": {"updated": 2}},
            "messages": [
                {"id": "msg_1", "type": "synthetic", "text": "Goal set"},
                {"id": "msg_2", "type": "user", "text": "Fix the login form"},
                {"id": "msg_3", "type": "assistant", "content": [{"type": "reasoning", "text": "hidden"}, {"type": "text", "text": "Fixed"}]},
                {"id": "msg_4", "type": "idle", "outcome": "succeeded"}
            ]
        })
    }

    #[test]
    fn exports_become_snapshot_records() {
        let records = records(&export()).unwrap();
        assert_eq!(records[0]["type"], "opencode.session");
        assert_eq!(records[0]["cwd"], TEST_CWD);
        assert_eq!(records[1]["message"]["id"], "msg_1");
        let (id, cwd, title) = crate::native::session_info("opencode", &records).unwrap();
        assert_eq!(
            (id.as_str(), cwd, title.as_str()),
            ("ses_abc123", PathBuf::from(TEST_CWD), "Fix login")
        );
        let messages = crate::session_presentation::conversation_messages(&records);
        let shown: Vec<_> = messages.iter().map(|m| (m.role, m.text.as_str())).collect();
        assert_eq!(
            shown,
            [("user", "Fix the login form"), ("assistant", "Fixed")]
        );
    }

    #[test]
    fn orka_context_stays_out_of_snapshots_and_imported_copies() {
        let context = json!({"orka": {"additionalContext": "Orka context for this person"}});
        let mut exported = export();
        exported["messages"][1]["metadata"] = context.clone();
        exported["messages"][2]["metadata"] = json!({"orka": "added by Orka", "cost": 3});
        let snapshot = records(&exported).unwrap();
        let mut plain = export();
        plain["messages"][2]["metadata"] = json!({"cost": 3});
        assert_eq!(snapshot, records(&plain).unwrap());

        // A snapshot stored before Orka left the context out is cleaned on import.
        let mut stored = snapshot.clone();
        stored[2]["message"]["metadata"] = context;
        let copy = copy_export(&stored, Path::new(TEST_CWD)).unwrap();
        assert!(!copy.to_string().contains("orka"));
        assert_eq!(copy["messages"][2]["metadata"], json!({"cost": 3}));
        let compact = |records: &[Value]| {
            crate::private_cloud::transcript(records, "opencode", true).unwrap()
        };
        // Compact shares only carry the conversation text.
        assert_eq!(compact(&stored), compact(&snapshot));
        assert!(!compact(&stored).to_string().contains("Orka context"));
    }

    #[test]
    fn invalid_exports_are_rejected() {
        let mut duplicate = export();
        duplicate["messages"][1]["id"] = json!("msg_1");
        let mut relative = export();
        relative["info"]["location"]["directory"] = json!("work/app");
        let mut parent = export();
        parent["info"]["location"]["directory"] = json!(Path::new(TEST_CWD).join("../app"));
        let mut id = export();
        id["info"]["id"] = json!("../ses_x");
        let mut untyped = export();
        untyped["messages"][0]
            .as_object_mut()
            .unwrap()
            .remove("type");
        for export in [duplicate, relative, parent, id, untyped] {
            assert!(records(&export).is_err(), "{export}");
        }
    }

    #[test]
    fn mirrors_are_private_files_named_by_session() {
        let directory = tempfile::tempdir().unwrap();
        let records = records(&export()).unwrap();
        let path = mirror(directory.path(), &records).unwrap();
        assert_eq!(path, directory.path().join("ses_abc123.jsonl"));
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(mirrored_update(&path), Some(json!(2)));
        assert_eq!(mirrored_cwd(&path), Some(PathBuf::from(TEST_CWD)));
        let bytes = fs::read(&path).unwrap();
        assert_eq!(crate::native::complete_records(&bytes).unwrap(), records);
    }
}
