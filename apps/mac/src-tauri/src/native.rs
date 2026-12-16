use crate::{
    db::{self, Result},
    packages, session_translation,
};
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};
use uuid::Uuid;
pub(crate) fn open_default(target: impl AsRef<std::ffi::OsStr>) -> Result<()> {
    #[cfg(target_os = "macos")]
    let program = "/usr/bin/open";
    #[cfg(target_os = "linux")]
    let program = "xdg-open";
    #[cfg(unix)]
    {
        let status = Command::new(program)
            .arg(target)
            .status()
            .map_err(|error| error.to_string())?;
        if !status.success() {
            return Err("The default application could not open the item".into());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        crate::windows_platform::open_default(target.as_ref()).map_err(|error| error.to_string())
    }
}

pub(crate) fn reveal_paths(paths: &[PathBuf]) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        const ERROR: &str = "Couldn't show the item in Finder";
        let status = Command::new("/usr/bin/open")
            .arg("-R")
            .args(paths)
            .status()
            .map_err(|_| ERROR)?;
        if !status.success() {
            return Err(ERROR.into());
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        const ERROR: &str = "Couldn't open the folder in the file manager";
        let mut opened = std::collections::BTreeSet::new();
        for path in paths {
            let directory = if path.is_dir() {
                path.as_path()
            } else {
                path.parent().ok_or(ERROR)?
            };
            if opened.insert(directory) {
                open_default(directory).map_err(|_| ERROR)?;
            }
        }
    }
    Ok(())
}

pub fn binary(tool: &str) -> Result<PathBuf> {
    installed(tool)?.into_iter().next().ok_or_else(|| {
        if cfg!(windows) {
            format!("Install the native Windows {tool} executable to enable local sessions")
        } else {
            format!("Install {tool} to enable native sessions")
        }
    })
}

/// Every installed executable for `tool`, most preferred first.
pub(crate) fn installed(tool: &str) -> Result<Vec<PathBuf>> {
    if !["codex", "claude", "pi", "opencode", "antigravity"].contains(&tool) {
        return Err("Unknown tool".into());
    }
    let executable = if tool == "antigravity" { "agy" } else { tool };
    let home = db::home()?;
    #[cfg(windows)]
    {
        Ok(crate::windows_platform::installed_clis(executable, &home))
    }
    #[cfg(unix)]
    {
        Ok(unix_binaries(tool, executable, &home))
    }
}

/// The folders macOS apps are installed in.
#[cfg(unix)]
pub(crate) fn application_folders(home: &Path) -> [PathBuf; 2] {
    [PathBuf::from("/Applications"), home.join("Applications")]
}

#[cfg(unix)]
fn unix_binaries(tool: &str, executable: &str, home: &Path) -> Vec<PathBuf> {
    let fixed = [
        home.join(".local/bin").join(executable),
        PathBuf::from("/opt/homebrew/bin").join(executable),
        PathBuf::from("/usr/local/bin").join(executable),
    ];
    let listed: Vec<_> = std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .map(|p| p.join(executable))
                .collect()
        })
        .unwrap_or_default();
    let mut candidates = Vec::new();
    if tool == "opencode" {
        // OpenCode's installer updates its own copy, and PATH reflects the
        // user's choice. A package manager copy in a fixed folder can be much
        // older.
        candidates.push(home.join(".opencode/bin/opencode"));
        candidates.extend(listed);
        candidates.extend(fixed);
    } else {
        candidates.extend(fixed);
        candidates.extend(listed);
    }
    for directory in [
        ".volta/bin",
        ".npm-global/bin",
        "Library/pnpm",
        ".local/share/pnpm",
        ".asdf/shims",
        ".local/share/mise/shims",
    ] {
        candidates.push(home.join(directory).join(executable));
    }
    if tool == "claude" {
        candidates.push(home.join(".claude/local/claude"));
    }
    if let Ok(entries) = fs::read_dir(home.join(".nvm/versions/node")) {
        let mut versions: Vec<_> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .collect();
        versions.sort_by_key(|path| {
            std::cmp::Reverse(fs::metadata(path).and_then(|meta| meta.modified()).ok())
        });
        candidates.extend(
            versions
                .into_iter()
                .map(|path| path.join("bin").join(executable)),
        );
    }
    if tool == "codex" {
        candidates.extend(crate::session_launcher::bundled_cli());
        for applications in application_folders(home) {
            for app in ["Codex.app", "ChatGPT.app"] {
                candidates.extend(crate::session_launcher::codex_app_cli_candidates(
                    &applications.join(app),
                ));
            }
        }
    }
    if tool == "opencode" {
        // The desktop app ships the CLI as `opencode-cli`, searched last so a
        // standalone copy wins. The app runs its background service from a
        // copy in a folder named for the version, which an update replaces.
        // The path inside the app stays the same.
        for applications in application_folders(home) {
            candidates.push(applications.join("OpenCode.app/Contents/Resources/opencode-cli"));
        }
    }
    let mut seen = std::collections::HashSet::new();
    candidates
        .into_iter()
        .filter(|p| {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(p)
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
        .filter(|p| seen.insert(p.clone()))
        .collect()
}
pub(crate) fn cli_path(binary: &Path) -> std::ffi::OsString {
    let inherited = std::env::var_os("PATH");
    let mut paths = Vec::new();
    if let Some(parent) = binary.parent() {
        paths.push(parent.to_path_buf());
    }
    if let Some(path) = &inherited {
        paths.extend(std::env::split_paths(path));
    }
    #[cfg(unix)]
    paths.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    std::env::join_paths(paths).unwrap_or_else(|_| {
        #[cfg(unix)]
        {
            "/usr/bin:/bin".into()
        }
        #[cfg(windows)]
        {
            inherited.unwrap_or_default()
        }
    })
}

pub fn version(tool: &str) -> Result<String> {
    let binary = binary(tool)?;
    let mut child = Command::new(&binary)
        .env("PATH", cli_path(&binary))
        .arg("--version")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20))
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match result {
                    Err(error) => format!("Cannot read {tool} version: {error}"),
                    _ => format!("{tool} --version timed out; check the installed CLI and retry"),
                });
            }
        }
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    let v = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() || v.is_empty() {
        return Err(format!("Cannot determine installed {tool} version"));
    }
    Ok(v)
}
pub fn session_sources(db: &rusqlite::Connection, project: &str, session: &str) -> Result<Value> {
    let mut sources = db::get(db, &format!("sessionSources:{project}:{session}"))?
        .as_array()
        .cloned()
        .unwrap_or_default();
    for active in db::rows(
        db,
        "SELECT value FROM active WHERE native_id=? AND json_extract(value,'$.project')=?",
        &[&session, &project],
    )? {
        for source in active["contextSources"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            if !sources.contains(&source) {
                sources.push(source);
            }
        }
    }
    Ok(json!(sources))
}
/// Local-only record of memories delivered to a non-governed session. It only
/// orders Browser Handoff memories; sync, sharing and governance never read it.
const HANDOFF_MEMORIES_INDEX: &str = "handoffSessionMemoriesIndex";
pub(crate) const HANDOFF_MEMORIES_LIMIT: usize = 500;

pub(crate) fn handoff_memories_key(project: &str, session: &str) -> String {
    format!("handoffSessionMemories:{project}:{session}")
}

fn record_handoff_memories(
    db: &rusqlite::Connection,
    project: &str,
    session: &str,
    delivered: &[Value],
) -> Result<()> {
    let key = handoff_memories_key(project, session);
    let mut known = db::get(db, &key)?.as_array().cloned().unwrap_or_default();
    let before = known.len();
    for source in delivered.iter().filter(|source| source.is_string()) {
        if !known.contains(source) {
            known.push(source.clone());
        }
    }
    let mut index = db::get(db, HANDOFF_MEMORIES_INDEX)?
        .as_array()
        .cloned()
        .unwrap_or_default();
    let indexed = json!(key);
    if known.len() == before && index.last() == Some(&indexed) {
        return Ok(());
    }
    db::set(db, &key, &json!(known))?;
    index.retain(|entry| entry != &indexed);
    index.push(indexed);
    // Keep the most recently updated sessions; this state is a convenience only.
    let excess = index.len().saturating_sub(HANDOFF_MEMORIES_LIMIT);
    for stale in index.drain(..excess) {
        if let Some(stale) = stale.as_str() {
            db.execute("DELETE FROM meta WHERE key=?", [stale])
                .map_err(|e| e.to_string())?;
        }
    }
    db::set(db, HANDOFF_MEMORIES_INDEX, &json!(index))
}

/// Memories a session received: governed provenance plus the local-only
/// non-governed record, deduplicated in delivery order.
pub(crate) fn handoff_session_memories(
    db: &rusqlite::Connection,
    project: &str,
    session: &str,
) -> Result<Vec<String>> {
    let governed = session_sources(db, project, session)?;
    let local = db::get(db, &handoff_memories_key(project, session))?;
    let mut memories = Vec::new();
    for id in governed
        .as_array()
        .into_iter()
        .chain(local.as_array())
        .flatten()
        .filter_map(Value::as_str)
    {
        if !memories.iter().any(|known| known == id) {
            memories.push(id.to_owned());
        }
    }
    Ok(memories)
}

pub(crate) fn unpublished_native_session(resource: &Value) -> bool {
    resource["nativeSession"] == true && resource["revision"].as_u64().unwrap_or(0) == 0
}

pub fn record_handoff(
    db: &rusqlite::Connection,
    project: &Value,
    resource: &Value,
    path: &Path,
    decision_sources: &[Value],
) -> Result<Vec<Value>> {
    if project["governed"] != true {
        return Ok(Vec::new());
    }
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let id = resource["resourceId"].as_str().ok_or("Missing source")?;
    let mut sources = resource["contextSources"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // An unpublished original has a local identity. Its inherited and
    // decision sources still constrain any continuation shared with the team.
    let parent = (!unpublished_native_session(resource)).then_some(&resource["resourceId"]);
    for source in parent.into_iter().chain(decision_sources) {
        if !sources.contains(source) {
            sources.push(source.clone());
        }
    }
    db::set(
        db,
        &format!(
            "handoff:{project_id}:{id}:{}",
            db::digest(path.to_string_lossy().as_bytes())
        ),
        &json!({"path":path,"resource":resource,"sources":sources,"hash":db::digest(&fs::read(path).map_err(|e|e.to_string())?)}),
    )?;
    let mut pending = db::get(db, &format!("pendingHandoffSources:{project_id}"))?
        .as_array()
        .cloned()
        .unwrap_or_default();
    for id in &sources {
        if !pending.contains(id) {
            pending.push(id.clone());
        }
    }
    db::set(
        db,
        &format!("pendingHandoffSources:{project_id}"),
        &json!(pending),
    )?;
    Ok(sources)
}
pub fn bind_handoff(
    db: &rusqlite::Connection,
    project: &str,
    session: &str,
    records: &[Value],
) -> Result<()> {
    fn mentions(v: &Value, path: &str) -> bool {
        match v {
            Value::String(s) => s.contains(path),
            Value::Array(a) => a.iter().any(|v| mentions(v, path)),
            Value::Object(o) => o.values().any(|v| mentions(v, path)),
            _ => false,
        }
    }
    let mut known = session_sources(db, project, session)?
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut pending = db::get(db, &format!("pendingHandoffSources:{project}"))?
        .as_array()
        .cloned()
        .unwrap_or_default();
    for handoff in db::rows(
        db,
        "SELECT value FROM meta WHERE key GLOB ?",
        &[&format!("handoff:{project}:*")],
    )? {
        let path = handoff["path"].as_str().ok_or("Invalid handoff path")?;
        if !records.iter().any(|v| mentions(v, path)) {
            continue;
        }
        for source in handoff["sources"].as_array().cloned().unwrap_or_default() {
            if !known.contains(&source) {
                known.push(source.clone());
            }
            pending.retain(|id| id != &source);
        }
    }
    db::set(
        db,
        &format!("sessionSources:{project}:{session}"),
        &json!(known),
    )?;
    db::set(
        db,
        &format!("pendingHandoffSources:{project}"),
        &json!(pending),
    )
}
pub fn codex_home() -> Result<PathBuf> {
    Ok(std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or(db::home()?.join(".codex")))
}

/// Codex keeps thread names in its append-only session index, not the rollout,
/// so the last entry for a thread is its current name.
pub fn codex_thread_name(id: &str) -> Option<String> {
    type Index = (PathBuf, std::time::SystemTime, u64, HashMap<String, String>);
    static INDEX: std::sync::Mutex<Option<Index>> = std::sync::Mutex::new(None);
    let path = codex_home().ok()?.join("session_index.jsonl");
    let meta = fs::metadata(&path).ok()?;
    let (modified, len) = (meta.modified().ok()?, meta.len());
    let mut index = INDEX.lock().unwrap_or_else(|error| error.into_inner());
    if !index
        .as_ref()
        .is_some_and(|(cached, at, size, _)| *cached == path && *at == modified && *size == len)
    {
        let names = String::from_utf8_lossy(&fs::read(&path).ok()?)
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|entry| {
                Some((
                    entry["id"].as_str()?.to_owned(),
                    entry["thread_name"].as_str()?.trim().to_owned(),
                ))
            })
            .collect();
        *index = Some((path, modified, len, names));
    }
    index
        .as_ref()?
        .3
        .get(id)
        .filter(|name| !name.is_empty())
        .cloned()
}

/// Redacted once the line is plain text, since escaped Markdown can hide a secret
/// from recognition, and before clipping, which can cut one short of it.
fn redacted_title(text: &str, line: fn(&str) -> Option<String>) -> Option<String> {
    let line = crate::session_redaction::SessionRedactor::text(&line(text)?);
    crate::session_presentation::title_line(&line)
}

/// A native session name prepared like any other uploaded session title.
fn native_title(name: &str) -> Option<String> {
    redacted_title(name, crate::session_presentation::name_line)
}

pub fn codex_thread_title(id: &str) -> Option<String> {
    native_title(&codex_thread_name(id)?)
}

pub(crate) fn codex_memory_stores(home: &Path) -> [PathBuf; 2] {
    [home.join("memories"), home.join("memories_v2")]
}

pub fn claude_home() -> Result<PathBuf> {
    Ok(std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or(db::home()?.join(".claude")))
}
pub struct Rpc {
    child: std::process::Child,
    input: mpsc::Sender<(Value, mpsc::Sender<Result<()>>)>,
    rx: mpsc::Receiver<Value>,
    next: u64,
    deadline: Option<std::time::Instant>,
}
impl Rpc {
    fn spawn(proxy: bool) -> Result<Self> {
        let binary = binary("codex")?;
        let mut command = Command::new(&binary);
        command.env("PATH", cli_path(&binary));
        command.args(if proxy {
            vec!["app-server", "proxy"]
        } else {
            vec!["app-server"]
        });
        command.env("CODEX_HOME", codex_home()?);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut stdin = child.stdin.take().ok_or("No app-server stdin")?;
        let output = child.stdout.take().ok_or("No app-server stdout")?;
        let (input, requests) = mpsc::channel::<(Value, mpsc::Sender<Result<()>>)>();
        std::thread::spawn(move || {
            for (value, complete) in requests {
                let result = writeln!(stdin, "{value}")
                    .and_then(|()| stdin.flush())
                    .map_err(|e| e.to_string());
                if complete.send(result).is_err() {
                    break;
                }
            }
        });
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                if let Ok(v) = serde_json::from_str(&line) {
                    if tx.send(v).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            input,
            rx,
            next: 0,
            deadline: None,
        })
    }
    pub fn connect() -> Result<Self> {
        version("codex")?;
        Self::connect_with(&[true, false], None)
    }
    pub fn connect_for_trust() -> Result<Self> {
        Self::connect_with(
            &[false],
            Some(std::time::Instant::now() + Duration::from_secs(8)),
        )
    }
    fn connect_with(modes: &[bool], deadline: Option<std::time::Instant>) -> Result<Self> {
        let mut failures = Vec::new();
        for &proxy in modes {
            let mut rpc = Self::spawn(proxy)?;
            rpc.deadline = deadline;
            let initialized = match rpc.call("initialize",json!({"clientInfo":{"name":"orka","version":"0.1.0"},"capabilities":{"experimentalApi":true}})) {
                Ok(value) if value.is_object() => value,
                Ok(_) => { failures.push("invalid app-server initialization response".into()); continue; }
                Err(error) => { failures.push(error); continue; }
            };
            let expected = codex_home()?;
            let actual = initialized["codexHome"].as_str().map(PathBuf::from);
            if actual.as_ref().map_or(proxy, |home| {
                match (home.canonicalize(), expected.canonicalize()) {
                    (Ok(actual), Ok(expected)) => actual != expected,
                    _ => true,
                }
            }) {
                failures
                    .push("app-server reported a different or unverifiable Codex home".to_owned());
                continue;
            }
            rpc.send(json!({"method":"initialized"}))?;
            return Ok(rpc);
        }
        Err(format!(
            "Codex app server unavailable: {}",
            failures.join("; ")
        ))
    }
    fn send(&mut self, value: Value) -> Result<()> {
        let remaining = self.remaining();
        if remaining.is_zero() {
            return Err("Codex app server request timed out".into());
        }
        let (complete, result) = mpsc::channel();
        self.input
            .send((value, complete))
            .map_err(|_| "Codex app server closed stdin")?;
        result
            .recv_timeout(remaining)
            .map_err(|_| "Codex app server did not accept the request")?
    }
    fn remaining(&self) -> Duration {
        self.deadline.map_or(Duration::from_secs(20), |deadline| {
            deadline.saturating_duration_since(std::time::Instant::now())
        })
    }
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.call_optional(method, params)?
            .ok_or_else(|| format!("Installed Codex does not support {method}"))
    }
    pub fn call_optional(&mut self, method: &str, params: Value) -> Result<Option<Value>> {
        let response = self.request(method, params)?;
        if unsupported_method(&response["error"], method) {
            return Ok(None);
        }
        if !response["error"].is_null() {
            return Err(format!(
                "Codex {method}: {}",
                response["error"]["message"]
                    .as_str()
                    .unwrap_or("request failed")
            ));
        }
        Ok(Some(response["result"].clone()))
    }
    pub fn supports_pagination(&mut self) -> Result<bool> {
        let method = "thread/turns/list";
        let response = self.request(
            method,
            json!({"threadId":Uuid::nil().to_string(),"limit":1}),
        )?;
        if unsupported_method(&response["error"], method) {
            return Ok(false);
        }
        if response["error"].is_null() {
            return Ok(true);
        }
        let message = response["error"]["message"].as_str().unwrap_or_default();
        if message.to_ascii_lowercase().contains("not found")
            || message.contains("no rollout found")
            || message.starts_with("thread not loaded:")
        {
            return Ok(true);
        }
        Err(format!("Cannot detect Codex pagination support: {message}"))
    }
    pub(crate) fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next += 1;
        let id = self.next;
        let deadline = std::time::Instant::now() + self.remaining();
        self.send(json!({"id":id,"method":method,"params":params}))?;
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            let v = self
                .rx
                .recv_timeout(remaining)
                .map_err(|_| format!("Codex {method} did not respond"))?;
            if v["id"].as_u64() != Some(id) {
                continue;
            }
            if v.get("result").is_none() && v["error"].is_null() {
                return Err(format!("Codex {method} returned an invalid RPC response"));
            }
            return Ok(v);
        }
    }
}
pub(crate) fn unsupported_method(error: &Value, method: &str) -> bool {
    error["code"] == -32601
        || (error["code"] == -32600
            && error["message"]
                .as_str()
                .is_some_and(|message| message.contains(&format!("unknown variant `{method}`"))))
}
impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
pub(crate) fn complete_record_iter(
    bytes: &[u8],
) -> impl Iterator<Item = (usize, Result<Value>)> + '_ {
    let mut start = 0;
    memchr::memchr_iter(b'\n', bytes).filter_map(move |newline| {
        let line = &bytes[start..newline];
        start = newline + 1;
        if line.is_empty() {
            return None;
        }
        let value = serde_json::from_slice(line)
            .map_err(|_| "Unknown or corrupt native transcript; source preserved".into());
        Some((start, value))
    })
}

pub fn complete_records(bytes: &[u8]) -> Result<Vec<Value>> {
    complete_record_iter(bytes)
        .map(|(_, record)| record)
        .collect()
}
pub fn encode(records: &[Value]) -> Vec<u8> {
    let mut b = Vec::new();
    for r in records {
        b.extend_from_slice(r.to_string().as_bytes());
        b.push(b'\n');
    }
    b
}
pub fn session_cwd(tool: &str, records: &[Value]) -> Result<PathBuf> {
    let metadata = session_translation::metadata(tool, records)?;
    let cwd = PathBuf::from(metadata["cwd"].as_str().ok_or("Missing session cwd")?);
    if !cwd.is_absolute() {
        return Err("Session cwd must be absolute".into());
    }
    if matches!(tool, "pi" | "opencode" | "antigravity")
        && cwd
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err("Session cwd cannot contain parent components".into());
    }
    Ok(cwd)
}
pub fn session_info(tool: &str, records: &[Value]) -> Result<(String, PathBuf, String)> {
    let metadata = session_translation::metadata(tool, records)?;
    let cwd = session_cwd(tool, records)?;
    session_translation::format(tool, records)?;
    let id = metadata[if tool == "claude" { "sessionId" } else { "id" }]
        .as_str()
        .ok_or("Missing native ID")?;
    let title = if tool == "pi" {
        crate::pi_sessions::branch(records)?
            .into_iter()
            .filter(|record| record["type"] == "message")
            .find_map(title_from_record)
            .unwrap_or_else(|| "Pi session".into())
    } else if tool == "opencode" {
        crate::session_presentation::title(records).unwrap_or_else(|| "OpenCode session".into())
    } else if tool == "antigravity" {
        crate::session_presentation::title(records)
            .or_else(|| records.iter().find_map(title_from_record))
            .unwrap_or_else(|| "Antigravity conversation".into())
    } else {
        transcript_title(records)
    };
    Ok((id.into(), cwd, title))
}
pub fn validate_session_import(tool: &str, records: &[Value]) -> Result<()> {
    session_info(tool, records)?;
    Ok(())
}
fn transcript_title(records: &[Value]) -> String {
    crate::session_presentation::native_name(records)
        .and_then(|name| native_title(&name))
        .or_else(|| records.iter().find_map(title_from_record))
        .unwrap_or_else(|| crate::session_presentation::UNTITLED.into())
}
fn title_from_record(record: &Value) -> Option<String> {
    let text = session_translation::user_text(record)?;
    redacted_title(&text, crate::session_presentation::request_line)
}
pub fn transcript_messages(records: &[Value]) -> Vec<Value> {
    session_translation::messages(records)
        .into_iter()
        .map(|message| json!({"role":message.role,"content":message.full_text}))
        .collect()
}
pub fn transcript(records: &[Value]) -> String {
    transcript_messages(records)
        .iter()
        .map(|message| {
            format!(
                "## {}\n\n{}\n\n",
                message["role"].as_str().unwrap_or_default(),
                message["content"].as_str().unwrap_or_default()
            )
        })
        .collect()
}

/// How long an OpenCode or Antigravity turn counts as running without hearing
/// its Stop.
const TURN_LEASE: chrono::Duration = chrono::Duration::minutes(30);

fn active_record(db: &rusqlite::Connection, id: &str) -> bool {
    if let Ok(rows) = db::rows(db, "SELECT value FROM active WHERE native_id=?", &[&id]) {
        if let Some(v) = rows.first() {
            // OpenCode's hooks run under a background service that every
            // session shares and that outlives them, and it reports a
            // session's end only when the session is deleted. Antigravity's
            // app runs every conversation's hooks from one language server,
            // and neither it nor the CLI reports an end. Their rows therefore
            // cover one turn: from the prompt to Stop, while that process
            // runs, and for at most the lease if Stop never arrives.
            let per_turn = matches!(v["source"].as_str(), Some("opencode" | "antigravity"));
            // Pi doesn't report its end when it is interrupted or crashes, so
            // its row, like OpenCode's, counts only while its process runs.
            let process_only = per_turn || v["source"] == "pi";
            let current = !per_turn
                || v["updatedAt"]
                    .as_str()
                    .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                    .is_some_and(|at| chrono::Utc::now() - at.to_utc() < TURN_LEASE);
            if let Some(pid) = v["pid"].as_u64().filter(|_| current) {
                #[cfg(unix)]
                let running = Command::new("/bin/ps")
                    .args(["-p", &pid.to_string(), "-o", "pid="])
                    .output()
                    .is_ok_and(|o| !o.stdout.is_empty());
                #[cfg(windows)]
                let running = u32::try_from(pid).is_ok_and(crate::windows_platform::process_alive);
                if running {
                    return true;
                }
            }
            if v["pid"].is_null() && !process_only {
                return true;
            }
            let _ = db.execute("DELETE FROM active WHERE native_id=?", [id]);
        }
    }
    false
}

pub fn active_for_resume(
    db: &rusqlite::Connection,
    id: &str,
    tool: &str,
    paths: &[PathBuf],
) -> bool {
    if tool == "codex" {
        return active(db, id, tool);
    }
    if active_record(db, id) {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        crate::linux_platform::active_files::any(paths)
    }
    #[cfg(target_os = "macos")]
    {
        !paths.is_empty()
            && Command::new("/usr/sbin/lsof")
                .args(["-t", "--"])
                .args(paths)
                .output()
                .is_ok_and(|output| !output.stdout.is_empty())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = paths;
        false
    }
}

pub fn active(db: &rusqlite::Connection, id: &str, tool: &str) -> bool {
    if active_record(db, id) {
        return true;
    }
    if crate::agent_sessions::snapshot_source(tool) {
        // The probe below watches Claude's folder, which says nothing about
        // another agent's session.
        return false;
    }
    if tool == "codex" {
        return match Rpc::connect().and_then(|mut r| r.call("thread/loaded/list", json!({}))) {
            Ok(v) => v["data"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == id)),
            Err(_) => true,
        };
    }
    #[cfg(target_os = "linux")]
    {
        claude_home().map_or(true, |home| {
            crate::linux_platform::active_files::within(&home.join("projects"))
        })
    }
    #[cfg(target_os = "macos")]
    {
        let home = claude_home().ok();
        if let Some(home) = home {
            let root = home.join("projects");
            if let Ok(output) = Command::new("/usr/sbin/lsof")
                .args(["-t", "+D", &root.to_string_lossy()])
                .output()
            {
                if !output.stdout.is_empty() {
                    return true;
                }
            }
        }
        false
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        false
    }
}
pub fn materialize(
    db: &rusqlite::Connection,
    project: &Value,
    resource: &Value,
    old: &Value,
) -> Result<Value> {
    let tool = resource["source"].as_str().ok_or("Missing session tool")?;
    version(tool)?;
    let files = resource["files"]
        .as_array()
        .ok_or("Missing session files")?;
    let source = files
        .iter()
        .find(|f| f["path"] == "session.jsonl")
        .ok_or("Missing transcript")?;
    let records = complete_records(&db::blob_read(
        source["hash"].as_str().ok_or("Missing hash")?,
    )?)?;
    validate_session_import(tool, &records)?;
    if let Some(id) = old["nativeId"].as_str() {
        if active(db, id, tool) {
            return Err("Open session: incoming version staged until it closes".into());
        }
    }
    let (id, path) = if tool == "codex" {
        crate::codex_import::materialize(db, project, resource, old)?
    } else {
        crate::claude_import::materialize(db, project, resource, old, &records)?
    };
    Ok(
        json!({"nativeId":id,"paths":[path],"base":resource,"writeGuard":db::digest(&json!(files).to_string().into_bytes())}),
    )
}
pub fn fork_session(db: &rusqlite::Connection, project: &Value, resource: &Value) -> Result<Value> {
    let mut fork = resource.clone();
    fork["resourceId"] = json!(Uuid::new_v4().to_string());
    fork["owner"] = db::get(db, "user")?;
    materialize(db, project, &fork, &Value::Null)
}

#[derive(Debug, PartialEq, Eq)]
pub enum HookState {
    Configured,
    Missing,
    Partial,
    WrongProfile,
    WrongExecutable,
    Malformed,
    Unreadable,
}
#[derive(Debug)]
pub struct HookFileStatus {
    pub tool: &'static str,
    pub file: PathBuf,
    pub state: HookState,
}
#[derive(Debug)]
pub struct HookStatus {
    pub files: [HookFileStatus; 2],
}
pub struct Hooks;
impl Hooks {
    pub(crate) const FILES: [(&'static str, &'static str); 2] = [
        ("claude", ".claude/settings.local.json"),
        ("codex", ".codex/hooks.json"),
    ];
    pub(crate) const EVENTS: [&'static str; 4] =
        ["SessionStart", "UserPromptSubmit", "Stop", "SessionEnd"];
    const FLAG: &'static str = "--orka-hook";

    fn quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
    fn command(executable: &Path, tool: &str) -> String {
        format!(
            "{} --profile {} {} {tool}",
            Self::quote(&executable.to_string_lossy()),
            Self::quote(crate::host::get().profile()),
            Self::FLAG
        )
    }
    pub(crate) fn claude_worktree_plugin() -> Result<PathBuf> {
        let scope = db::CacheScope::current()?
            .claude_worktree_scope()
            .ok_or("Sign in to Orka before setting up its Claude worktree plugin")?;
        let executable = crate::host::get().executable().map_err(|e| e.to_string())?;
        let executable = executable
            .to_str()
            .ok_or("Orka's installation path is not valid UTF-8")?;
        let root = db::root()?;
        let directory = root.join("claude-worktree-plugins").join(&scope);
        let manifest = directory.join(".claude-plugin");
        packages::safe_directory(&root, &manifest)?;
        let command = format!(
            "{} --profile {} --orka-claude-worktree-hook {scope}",
            Self::quote(executable),
            Self::quote(crate::host::get().profile()),
        );
        let handler = json!([{"hooks":[{"type":"command","command":command,"timeout":3}]}]);
        let contents = json!({
            "name":"orka-worktree-context",
            "version":env!("CARGO_PKG_VERSION"),
            "description":"Load shared Orka context when resuming or prompting in a connected Git worktree.",
            "hooks":{
                "SessionStart":[{"matcher":"resume","hooks":handler[0]["hooks"]}],
                "UserPromptSubmit":handler,
                "SessionEnd":handler
            }
        });
        let bytes = serde_json::to_vec_pretty(&contents).map_err(|e| e.to_string())?;
        db::atomic(&manifest.join("plugin.json"), &bytes)?;
        Ok(directory)
    }

    fn parts<'a>(hook: &'a Value, tool: &str) -> Option<(&'a str, &'a str)> {
        if hook["type"] != "command" {
            return None;
        }
        let command = hook["command"].as_str()?;
        let prefix = [Self::FLAG, "--workspace-hook"]
            .into_iter()
            .find_map(|flag| command.strip_suffix(&format!(" {flag} {tool}")))?;
        let (executable, profile) = prefix.rsplit_once(" --profile ").unwrap_or((prefix, ""));
        let literal = executable.strip_prefix("'/")?.strip_suffix('\'')?;
        (!literal.replace("'\\''", "").contains('\'')).then_some((executable, profile))
    }
    pub fn current_command(executable: &Path, tool: &str) -> String {
        Self::command(executable, tool)
    }
    pub fn owns(command: &Value, tool: &str) -> bool {
        Self::parts(&json!({"type":"command","command":command}), tool).is_some()
    }
    fn configure(cfg: &mut Value, executable: &Path, tool: &str) {
        if cfg["hooks"].is_null() {
            cfg["hooks"] = json!({});
        }
        for event in Self::EVENTS {
            if cfg["hooks"][event].is_null() {
                cfg["hooks"][event] = json!([]);
            }
            cfg["hooks"][event].as_array_mut().expect("validated hook event").push(json!({"hooks":[{"type":"command","command":Self::command(executable, tool),"timeout":3}]}));
        }
    }
    fn strip_orka(cfg: &mut Value, tool: &str) -> Result<bool> {
        Self::strip_hooks(cfg, |hook| Self::parts(hook, tool).is_some(), false)
    }
    fn strip_hooks(
        cfg: &mut Value,
        should_remove: impl Fn(&Value) -> bool,
        keep_group_metadata: bool,
    ) -> Result<bool> {
        if !cfg.is_object() || (!cfg["hooks"].is_null() && !cfg["hooks"].is_object()) {
            return Err("Hook config must be an object".into());
        }
        let Some(events) = cfg.get_mut("hooks").and_then(Value::as_object_mut) else {
            return Ok(false);
        };
        let mut owned = false;
        for event in Self::EVENTS {
            let Some(value) = events.get_mut(event).filter(|value| !value.is_null()) else {
                continue;
            };
            let groups = value.as_array_mut().ok_or("Hook event must be an array")?;
            let mut stripped = false;
            groups.retain_mut(|group| {
                let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                    return true;
                };
                let before = hooks.len();
                hooks.retain(|hook| !should_remove(hook));
                let removed = hooks.len() != before;
                let empty = hooks.is_empty();
                stripped |= removed;
                !removed
                    || !empty
                    || (keep_group_metadata
                        && group.as_object().is_some_and(|fields| fields.len() > 1))
            });
            if stripped && groups.is_empty() {
                events.remove(event);
            }
            owned |= stripped;
        }
        if owned && events.is_empty() {
            cfg.as_object_mut()
                .expect("validated config")
                .remove("hooks");
        }
        Ok(owned)
    }

    pub(crate) fn worktree_config(
        old: Option<&[u8]>,
        executable: &Path,
        tool: &str,
    ) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
        let mut cfg: Value = old
            .map(serde_json::from_slice)
            .transpose()
            .map_err(|e| format!("Existing hook config conflict: {e}"))?
            .unwrap_or_else(|| json!({}));
        if !Self::strip_orka(&mut cfg, tool)? && old.is_some() {
            return Err("Existing hook config has no recognized Orka command".into());
        }
        let restore = (!cfg.as_object().expect("validated config").is_empty())
            .then(|| serde_json::to_vec_pretty(&cfg))
            .transpose()
            .map_err(|e| e.to_string())?;
        Self::configure(&mut cfg, executable, tool);
        Ok((
            serde_json::to_vec_pretty(&cfg).map_err(|e| e.to_string())?,
            restore,
        ))
    }
    pub(crate) fn install_for_connection(root: &Path) -> Result<()> {
        if cfg!(windows) {
            // Windows attachment leaves provider configuration alone until native hooks are supported.
            return Ok(());
        }
        Self::install(root)
    }

    fn lock_checkout(root: &Path) -> Result<Option<(PathBuf, crate::git_artifacts::Excludes)>> {
        use crate::{git_artifacts::Excludes, onboarding::discovery};
        let home = crate::worktrees::home()?;
        discovery::enclosing_checkout(root, &home)
            .map(|checkout| {
                let common = discovery::registered_worktree(&checkout)
                    .map(|(_, common)| common)
                    .or_else(|| discovery::primary_common_dir(&checkout))
                    .ok_or("Cannot validate hook destination's Git checkout")?;
                Ok::<_, String>((checkout, Excludes::open(&common)?))
            })
            .transpose()
    }

    pub fn install(root: &Path) -> Result<()> {
        use crate::git_artifacts::{self, ProtectionError};
        let base = root.canonicalize().map_err(|e| e.to_string())?;
        let executable = crate::host::get().executable().map_err(|e| e.to_string())?;
        let mut git = Self::lock_checkout(&base)?;
        let mut failures = Vec::new();
        for (tool, relative) in Self::FILES {
            let path = base.join(relative);
            let result = (|| -> std::result::Result<(), ProtectionError> {
                let prepared = (|| -> Result<_> {
                    packages::safe_directory(&base, path.parent().ok_or("Missing parent")?)?;
                    let old = match fs::symlink_metadata(&path) {
                        Ok(metadata) if metadata.is_file() => {
                            Some(fs::read(&path).map_err(|e| e.to_string())?)
                        }
                        Ok(_) => return Err("Hook destination is not a regular file".into()),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                        Err(error) => return Err(error.to_string()),
                    };
                    let mut cfg: Value = old
                        .as_deref()
                        .map(serde_json::from_slice)
                        .transpose()
                        .map_err(|e| e.to_string())?
                        .unwrap_or_else(|| json!({}));
                    if Self::state(&cfg, &executable, tool) == HookState::Configured {
                        return Ok((old, None));
                    }
                    if let Some(events) = cfg.get_mut("hooks").and_then(Value::as_object_mut) {
                        for event in Self::EVENTS {
                            if events.get(event).is_some_and(|value| !value.is_array()) {
                                events.remove(event);
                            }
                        }
                    }
                    Self::strip_orka(&mut cfg, tool)?;
                    Self::configure(&mut cfg, &executable, tool);
                    let bytes = serde_json::to_vec_pretty(&cfg).map_err(|e| e.to_string())?;
                    Ok((old, Some(bytes)))
                })();
                if let Some((checkout, excludes)) = &mut git {
                    let relative = path
                        .strip_prefix(checkout.as_path())
                        .map_err(|e| e.to_string())?;
                    if prepared.is_ok() {
                        excludes.protect(checkout, relative, true)?;
                    } else {
                        git_artifacts::check_hook_ownership(checkout, relative)?;
                    }
                }
                let (old, Some(bytes)) = prepared? else {
                    return Ok(());
                };
                let mut save = |path: &Path,
                                bytes: &[u8],
                                replacing|
                 -> std::result::Result<(), ProtectionError> {
                    let Some((checkout, excludes)) = &mut git else {
                        return db::atomic(path, bytes).map_err(Into::into);
                    };
                    let relative = path
                        .strip_prefix(checkout.as_path())
                        .map_err(|e| e.to_string())?;
                    let scratch = git_artifacts::scratch(relative);
                    excludes.protect(checkout, relative, true)?;
                    excludes.protect(checkout, &scratch, false)?;
                    let scratch_path = checkout.join(&scratch);
                    let result =
                        git_artifacts::publish(path, &scratch_path, bytes, 0o600, replacing);
                    if matches!(fs::symlink_metadata(scratch_path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
                    {
                        excludes.release(&scratch)?;
                    }
                    result.map_err(Into::into)
                };
                let backup = path.with_extension("json.orka-backup");
                if let Some(old) = &old {
                    match fs::symlink_metadata(&backup) {
                        Ok(_) => (),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            save(&backup, old, false)?
                        }
                        Err(error) => return Err(error.to_string().into()),
                    }
                }
                save(&path, &bytes, old.is_some())
            })();
            match result {
                Ok(()) => (),
                Err(ProtectionError::Refused(reason)) => {
                    eprintln!("Skipped {tool} hook setup at {}: {reason}", path.display());
                }
                Err(ProtectionError::Failed(error)) => {
                    failures.push(format!("{}: {error}", path.display()));
                }
            }
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }
    // Best effort: a file that can't be edited safely must not block a disconnect.
    pub(crate) fn uninstall(root: &Path) -> Result<()> {
        let executable = crate::host::get().executable().map_err(|e| e.to_string())?;
        let git = Self::lock_checkout(root)?;
        let checkout = git.as_ref().map(|(checkout, _)| checkout.as_path());
        for (tool, relative) in Self::FILES {
            let command = Self::command(&executable, tool);
            if let Err(error) = Self::uninstall_file(root, relative, &command, checkout) {
                let path = root.join(relative);
                eprintln!("Kept {tool} hooks at {}: {error}", path.display());
            }
        }
        Ok(())
    }
    fn uninstall_file(
        root: &Path,
        relative: &str,
        command: &str,
        checkout: Option<&Path>,
    ) -> Result<()> {
        let path = root.join(relative);
        match path.canonicalize() {
            // A symlink on the way points at configuration this folder doesn't own.
            Ok(real) if real != path || !real.is_file() => {
                return Err("Hook destination is not a regular file".into())
            }
            Ok(_) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
        }
        if let Some(checkout) = checkout {
            let relative = path.strip_prefix(checkout).map_err(|e| e.to_string())?;
            crate::git_artifacts::untracked(checkout, relative)?;
        }
        let before = fs::read(&path).map_err(|e| e.to_string())?;
        let mut cfg: Value = serde_json::from_slice(&before).map_err(|e| e.to_string())?;
        if !Self::strip_hooks(
            &mut cfg,
            |hook| hook["type"] == "command" && hook["command"] == command,
            true,
        )? {
            return Ok(());
        }
        let bytes = serde_json::to_vec_pretty(&cfg).map_err(|e| e.to_string())?;
        if fs::read(&path).map_err(|e| e.to_string())? != before {
            return Err("Hook file changed while preparing cleanup".into());
        }
        db::atomic(&path, &bytes)
    }
    pub fn inspect(root: &Path) -> Result<HookStatus> {
        let executable = crate::host::get().executable().map_err(|e| e.to_string())?;
        Ok(HookStatus {
            files: Self::FILES.map(|(tool, file)| {
                let file = root.join(file);
                let state = match fs::read(&file) {
                    Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
                        .map_or(HookState::Malformed, |cfg| {
                            Self::state(&cfg, &executable, tool)
                        }),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        HookState::Missing
                    }
                    Err(_) => HookState::Unreadable,
                };
                HookFileStatus { tool, file, state }
            }),
        })
    }
    fn state(cfg: &Value, executable: &Path, tool: &str) -> HookState {
        if !cfg.is_object() || (!cfg["hooks"].is_null() && !cfg["hooks"].is_object()) {
            return HookState::Malformed;
        }
        let mut configured = 0;
        let mut owned = false;
        for event in Self::EVENTS {
            if cfg["hooks"][event].is_null() {
                continue;
            }
            let Some(groups) = cfg["hooks"][event].as_array() else {
                return HookState::Malformed;
            };
            let mut found = false;
            for group in groups {
                let Some(hooks) = group["hooks"].as_array() else {
                    continue;
                };
                for hook in hooks {
                    if let Some((path, profile)) = Self::parts(hook, tool) {
                        owned = true;
                        if profile != Self::quote(crate::host::get().profile()) {
                            return HookState::WrongProfile;
                        }
                        if path != Self::quote(&executable.to_string_lossy()) {
                            return HookState::WrongExecutable;
                        }
                        found |= hook["command"] == Self::command(executable, tool)
                            && group.get("matcher").is_none_or(|v| v == "");
                    }
                }
            }
            configured += usize::from(found);
        }
        if configured == Self::EVENTS.len() {
            HookState::Configured
        } else if !owned {
            HookState::Missing
        } else {
            HookState::Partial
        }
    }
}
#[cfg(test)]
#[path = "hook_tests.rs"]
mod hook_tests;
fn hook_project(
    db: &rusqlite::Connection,
    cwd: &str,
    tool: &str,
    id: &str,
    worktree_only: bool,
) -> Result<Option<(Value, PathBuf, bool)>> {
    let home = crate::worktrees::home()?;
    if crate::worktrees::is_stale(db, Path::new(cwd), &home)? {
        return Ok(None);
    }
    let pinned = crate::worktrees::pinned_session(db, tool, id)?;
    for (predicate, capture_only) in [
        (crate::projects::ACTIVE, false),
        (crate::projects::CAPTURE_ONLY, true),
    ] {
        let views = crate::worktrees::source_views(db, predicate)?;
        let resolver = crate::worktrees::Resolver::new(&views, &home);
        if let Some(route) = resolver.resolve(Path::new(cwd)) {
            if worktree_only && (route.observed.is_none() || capture_only) {
                return Ok(None);
            }
            if pinned
                .as_ref()
                .is_some_and(|pin| !pin.matches(route.source))
            {
                return Ok(None);
            }
            if let Some(observed) = route.observed {
                if !worktree_only {
                    observed.remember(db)?;
                }
                observed.pin(db, tool, id)?;
            }
            return Ok(Some((route.source.clone(), route.equivalent, capture_only)));
        }
    }
    Ok(None)
}

pub fn hook_seen_key(tool: &str, source: &Value) -> Option<String> {
    let id = source["sourceId"].as_str().or(source["id"].as_str())?;
    Some(format!("hookSeen:{tool}:{id}"))
}

pub fn hook(tool: &str, input: Value) -> Result<Value> {
    if tool == "antigravity" {
        return antigravity_hook(&input);
    }
    run_hook(tool, input, None)
}

/// Antigravity's hooks, run as the events Orka handles for the other
/// assistants. Antigravity has no prompt or end event, and a conversation
/// resumed in a new process gets no SessionStart, so:
///
/// - `SessionStart` starts a new conversation;
/// - the first model call of a turn, the `PreInvocation` numbered 0, submits
///   the turn's prompt, after what a resume delivers when Orka has delivered
///   nothing to the conversation yet;
/// - `Stop` ends the turn, unless the conversation is waiting for a subagent,
///   after which a new first model call continues it.
///
/// Other model calls answer before Orka opens its database. Subagents run the
/// same hooks in their own conversations, which Orka leaves alone. Antigravity
/// keeps what a hook injects in the conversation, so only new context is sent.
fn antigravity_hook(input: &Value) -> Result<Value> {
    let event = input["hookEventName"].as_str().unwrap_or_default();
    let Some(id) = input["conversationId"]
        .as_str()
        .filter(|id| !id.is_empty() && *id != "unknown")
    else {
        return Ok(json!({}));
    };
    let subagent = input["rootConversationId"]
        .as_str()
        .is_some_and(|root| !root.is_empty() && root != id);
    let first_call = input["invocationNum"].as_u64() == Some(0);
    let waiting = input["fullyIdle"] == false;
    if subagent || (event == "PreInvocation" && !first_call) || (event == "Stop" && waiting) {
        return Ok(json!({}));
    }
    let Some(cwd) = input["cwd"]
        .as_str()
        .filter(|cwd| !cwd.is_empty())
        .or_else(|| input["workspacePaths"][0].as_str())
    else {
        return Ok(json!({}));
    };
    let run = |event: &str, extra: Value| {
        let mut translated = json!({"cwd":cwd,"session_id":id,"hook_event_name":event,"transcript_path":input["transcriptPath"]});
        for (key, value) in extra.as_object().into_iter().flatten() {
            translated[key] = value.clone();
        }
        run_hook("antigravity", translated, None)
    };
    let delivered = match event {
        "SessionStart" => vec![run("SessionStart", json!({"source":"startup"}))?],
        "PreInvocation" => {
            let resume = if delivered_to("antigravity", id)? {
                None
            } else {
                Some(run("SessionStart", json!({"source":"resume"}))?)
            };
            let prompt = run(
                "UserPromptSubmit",
                json!({"prompt":input["lastUserInput"].as_str().unwrap_or_default()}),
            );
            with_resume(resume, prompt)?
        }
        "Stop" => {
            run("Stop", json!({}))?;
            return Ok(json!({}));
        }
        _ => return Ok(json!({})),
    };
    let steps: Vec<_> = delivered
        .iter()
        .filter_map(|output| output["hookSpecificOutput"]["additionalContext"].as_str())
        .map(|text| json!({"systemMessage":{"systemMessage":text}}))
        .collect();
    Ok(if steps.is_empty() {
        json!({})
    } else {
        json!({"injectSteps":steps})
    })
}

/// The context of a turn's first model call, after the resume step for a
/// conversation Orka reaches mid-way. That step has already recorded its
/// delivery, so its context goes out even when the prompt's step fails,
/// whose error goes to stderr like any other hook's.
fn with_resume(resume: Option<Value>, prompt: Result<Value>) -> Result<Vec<Value>> {
    match (resume, prompt) {
        (resume, Ok(prompt)) => Ok(resume.into_iter().chain([prompt]).collect()),
        (Some(resume), Err(error)) => {
            eprintln!("Orka hook: {error}");
            Ok(vec![resume])
        }
        (None, Err(error)) => Err(error),
    }
}

/// Whether Orka has delivered context to `tool`'s session `id` in any project.
fn delivered_to(tool: &str, id: &str) -> Result<bool> {
    let db = db::CacheScope::current()?.open()?;
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key LIKE 'contextDelivery:%' AND substr(key,-length(?1))=?1 AND value<>'null')",
        [format!(":{tool}:{id}")],
        |row| row.get(0),
    )
    .map_err(|e| e.to_string())
}

pub(crate) fn claude_worktree_hook(scope: &str, input: Value) -> Result<Value> {
    let event = input["hook_event_name"].as_str();
    let resume = event == Some("SessionStart") && input["source"] == "resume";
    if !(resume || matches!(event, Some("UserPromptSubmit" | "SessionEnd")))
        || !input["session_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && id != "unknown")
    {
        return Ok(json!({}));
    }
    run_hook("claude", input, Some(scope))
}

fn run_hook(tool: &str, input: Value, worktree_scope: Option<&str>) -> Result<Value> {
    let scope = db::CacheScope::current()?;
    if worktree_scope
        .is_some_and(|expected| scope.claude_worktree_scope().as_deref() != Some(expected))
    {
        return Ok(json!({}));
    }
    let mut connection = scope.open()?;
    let Some(cwd) = input["cwd"].as_str() else {
        return Ok(json!({}));
    };
    let id = input["session_id"].as_str().unwrap_or("unknown");
    let worktree_only = worktree_scope.is_some();
    let file_route = if worktree_only {
        None
    } else {
        let Some(route) = hook_project(&connection, cwd, tool, id, false)? else {
            return Ok(json!({}));
        };
        Some(route)
    };
    let event = input["hook_event_name"].as_str().unwrap_or("SessionStart");
    // OpenCode reports a session's end only when it is deleted, and
    // Antigravity never does, so each Stop closes their session the way
    // SessionEnd does for the other tools.
    let ends =
        event == "SessionEnd" || (matches!(tool, "opencode" | "antigravity") && event == "Stop");
    let pid = if worktree_only || ends {
        Value::Null
    } else {
        hook_parent_pid(tool)?
    };
    let transaction = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let db = &*transaction;
    let (project, equivalent_cwd, capture_only) = match file_route {
        Some(route) => route,
        None => {
            let Some(route) = hook_project(db, cwd, tool, id, true)? else {
                return Ok(json!({}));
            };
            route
        }
    };
    let project = &project;
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    if matches!(tool, "claude" | "codex" | "opencode" | "pi" | "antigravity") {
        let now = json!(db::now());
        db::set(db, &format!("hookSeen:{tool}"), &now)?;
        if let Some(key) = hook_seen_key(tool, project) {
            db::set(db, &key, &now)?;
        }
    }
    if !worktree_only {
        if ends {
            if !capture_only || id != "unknown" {
                db::set(
                    db,
                    &format!("sessionSources:{project_id}:{id}"),
                    &session_sources(db, project_id, id)?,
                )?;
            }
            db.execute("DELETE FROM active WHERE native_id=?", [id])
                .map_err(|e| e.to_string())?;
        } else {
            let known = session_sources(db, project_id, id)?;
            let mut value = json!({"contextSources":known,"nativeId":id,"project":project["id"],"source":tool,"pid":pid,"ended":false,"updatedAt":db::now(),"transcriptPath":input["transcript_path"]});
            // Pi's Stop and SessionEnd run detached and race, and a hook that
            // outlives Pi finds no Pi above it. So Stop only refreshes a
            // session that is still open, and no hook forgets a known process.
            let stored = if tool == "pi" {
                db::rows(db, "SELECT value FROM active WHERE native_id=?", &[&id])?
                    .into_iter()
                    .next()
            } else {
                None
            };
            if let Some(stored) = stored.as_ref().filter(|_| pid.is_null()) {
                value["pid"] = stored["pid"].clone();
            }
            if tool != "pi" || event != "Stop" || stored.is_some() {
                db.execute("INSERT INTO active VALUES(?,?) ON CONFLICT(native_id) DO UPDATE SET value=excluded.value",params![id,value.to_string()]).map_err(|e|e.to_string())?;
            }
            for mut binding in db::rows(
                db,
                "SELECT value FROM bindings WHERE json_extract(value,'$.nativeId')=?",
                &[&id],
            )? {
                if binding["base"]["owner"] != db::get(db, "user")?
                    && !binding["base"]["owner"].is_null()
                {
                    binding["needsCopy"] = json!(true);
                    db::upsert(
                        db,
                        "bindings",
                        binding["base"]["resourceId"]
                            .as_str()
                            .ok_or("Missing resource")?,
                        project["id"].as_str().ok_or("Missing project")?,
                        &binding,
                    )?;
                }
            }
        }
    }
    if capture_only {
        transaction.commit().map_err(|e| e.to_string())?;
        return Ok(json!({}));
    }
    let delivery_key = format!("contextDelivery:{project_id}:{tool}:{id}");
    if matches!(event, "Stop" | "SessionEnd") {
        // Pi keeps the context it was given in the session, which a resume
        // reopens, so what it already holds isn't delivered again.
        if event == "SessionEnd" && tool != "pi" {
            db::set(db, &delivery_key, &Value::Null)?;
        }
        transaction.commit().map_err(|e| e.to_string())?;
        return Ok(json!({}));
    }
    transaction.commit().map_err(|e| e.to_string())?;
    let context = deliver_hook_context(
        &mut connection,
        tool,
        &input,
        project,
        &equivalent_cwd,
        worktree_only,
    )?;
    if worktree_only && db::CacheScope::current()? != scope {
        return Ok(json!({}));
    }
    Ok(context)
}

/// The most hook context, in bytes, one session receives from an assistant
/// that keeps every turn's context, such as OpenCode, Pi and Antigravity: the
/// bridge note (about 1 KB) and three full deliveries of four 1,000-character
/// excerpts, or roughly 4,000 tokens re-sent on every call. Later prompts get no new
/// excerpts; the bridge note says how to ask Orka for more.
const HOOK_CONTEXT_BUDGET: usize = 16_000;
const HOOK_CONTEXT_USED: &str = "hookContextBytes";

fn deliver_hook_context(
    db: &mut rusqlite::Connection,
    tool: &str,
    input: &Value,
    project: &Value,
    equivalent_cwd: &Path,
    worktree_only: bool,
) -> Result<Value> {
    let id = input["session_id"].as_str().unwrap_or("unknown");
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let event = input["hook_event_name"].as_str().unwrap_or("SessionStart");
    let delivery_key = format!("contextDelivery:{project_id}:{tool}:{id}");
    // Team and Only me entries each carry their own label.
    let header =
        "Orka project memory. Source labels are preserved; consult linked files for details.\n";
    let trailer = format!("\nNative provider: {tool}; sessionId: {id}.\n");
    for _ in 0..2 {
        let delivered = db::get(db, &delivery_key)?;
        // OpenCode, Pi and Antigravity keep every turn's context and send all
        // of it on every model call, so a session gets a fixed total instead
        // of a per-turn one.
        let used = delivered[HOOK_CONTEXT_USED].as_u64().unwrap_or(0) as usize;
        let limit = matches!(tool, "opencode" | "pi" | "antigravity")
            .then(|| HOOK_CONTEXT_BUDGET.saturating_sub(used + header.len() + trailer.len()));
        let (text, sources, mut fingerprints) = crate::governance::prepare_context(
            db,
            project,
            equivalent_cwd,
            Some(input["prompt"].as_str().unwrap_or("")),
            (id != "unknown").then_some(&delivered),
            Some(crate::governance::Prompt {
                resume: event == "SessionStart" && input["source"] == "resume",
                limit,
            }),
        )?;
        if limit.is_some() && !text.is_empty() {
            fingerprints[HOOK_CONTEXT_USED] =
                json!(used + header.len() + text.len() + trailer.len());
        }
        let transaction = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        if id != "unknown" && db::get(&transaction, &delivery_key)? != delivered {
            continue;
        }
        if crate::worktrees::pinned_session(&transaction, tool, id)?
            .is_some_and(|pinned| !pinned.matches(project))
        {
            return Ok(json!({}));
        }
        if worktree_only {
            let cwd = input["cwd"].as_str().ok_or("Missing worktree")?;
            let current = hook_project(&transaction, cwd, tool, id, true)?;
            if !current
                .is_some_and(|(source, path, _)| source == *project && path == equivalent_cwd)
            {
                return Ok(json!({}));
            }
        }
        crate::governance::record_context_sources(&transaction, project, &sources)?;
        if project["governed"] == true {
            let mut active = db::rows(
                &transaction,
                "SELECT value FROM active WHERE native_id=? AND json_extract(value,'$.project')=?",
                &[&id, &project_id],
            )?
            .into_iter()
            .next();
            let mut known = session_sources(&transaction, project_id, id)?
                .as_array()
                .cloned()
                .unwrap_or_default();
            for source in sources {
                if !known.contains(&source) {
                    known.push(source);
                }
            }
            let known = json!(known);
            db::set(
                &transaction,
                &format!("sessionSources:{project_id}:{id}"),
                &known,
            )?;
            if let Some(active) = &mut active {
                active["contextSources"] = known;
                transaction
                    .execute(
                        "UPDATE active SET value=? WHERE native_id=?",
                        params![active.to_string(), id],
                    )
                    .map_err(|e| e.to_string())?;
            }
        } else if id != "unknown" && !sources.is_empty() {
            record_handoff_memories(&transaction, project_id, id, &sources)?;
        }
        if id != "unknown" {
            db::set(&transaction, &delivery_key, &fingerprints)?;
        }
        transaction.commit().map_err(|e| e.to_string())?;
        if text.is_empty() {
            return Ok(json!({}));
        }
        return Ok(
            json!({"hookSpecificOutput":{"hookEventName":event,"additionalContext":format!("{header}{text}{trailer}")}}),
        );
    }
    Ok(json!({}))
}

#[cfg(unix)]
fn hook_parent_pid(tool: &str) -> Result<Value> {
    let mut pid = std::process::id();
    let mut found = false;
    for _ in 0..8 {
        let output = Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "ppid="])
            .output()
            .map_err(|e| e.to_string())?;
        let Ok(parent) = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<u32>()
        else {
            break;
        };
        pid = parent;
        let command = Command::new("/bin/ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output()
            .map_err(|e| e.to_string())?;
        if runs_hooks(tool, String::from_utf8_lossy(&command.stdout).trim()) {
            found = true;
            break;
        }
    }
    Ok(if found { json!(pid) } else { Value::Null })
}

#[cfg(windows)]
fn hook_parent_pid(tool: &str) -> Result<Value> {
    Ok(json!(crate::windows_platform::hook_parent_pid(tool)))
}

/// Whether the process `ps` names `command` is the one that runs `tool`'s
/// hooks. Antigravity's CLI is installed as `agy`, and its release archive
/// names it `antigravity`; the app runs hooks from its language server.
#[cfg(unix)]
fn runs_hooks(tool: &str, command: &str) -> bool {
    if tool != "antigravity" {
        return command.contains(tool);
    }
    let name = Path::new(command)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    matches!(name, "agy" | "antigravity") || name.starts_with("language_server")
}
