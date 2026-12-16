use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use uuid::Uuid;
pub type Result<T> = std::result::Result<T, String>;
static BASE_ROOT: OnceLock<PathBuf> = OnceLock::new();
static ROOT: OnceLock<PathBuf> = OnceLock::new();
/// The outbox path of a snapshot queued for one-off sharing.
pub const SELECTED_SHARE_PATH: &str = "/local/selected-share";
pub use orka_core::{digest, hex};
pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
pub fn executable_identity() -> Result<String> {
    let path = std::env::current_exe().map_err(|e| e.to_string())?;
    let metadata = fs::metadata(&path).map_err(|e| e.to_string())?;
    let modified = metadata
        .modified()
        .map_err(|e| e.to_string())?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    Ok(digest(
        format!("{}:{}:{modified}", path.display(), metadata.len()).as_bytes(),
    ))
}
pub fn home() -> Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var_os("ORKA_TEST_HOME") {
        return Ok(p.into());
    }
    dirs::home_dir().ok_or("Home directory unavailable".into())
}
/// The folder where Orka keeps the data of every profile on this machine.
pub fn default_base_root() -> Option<PathBuf> {
    dirs::data_local_dir().map(|data| data.join("com.orka.v1"))
}
/// Sets the folder that holds the data of every profile. Each entry point
/// calls this once at startup, before any data access.
pub fn set_base_root(path: PathBuf) {
    let _ = BASE_ROOT.set(path);
}
/// Sets the folder that holds this process's profile data, which is the
/// base root for the default profile. Each entry point calls this once at
/// startup, after `set_base_root`.
pub fn set_root(path: PathBuf) {
    let _ = ROOT.set(path);
}
/// The folder that holds this process's profile data. Data access fails
/// until an entry point sets it, so a host that sets only the base root
/// never reads the default profile's data by mistake.
pub fn root() -> Result<PathBuf> {
    debug_assert!(
        crate::host::registered(),
        "Register the host before reading Thencee data"
    );
    if let Some(root) = ROOT.get() {
        return Ok(root.clone());
    }
    // Tests have no entry point to set it, so they use the test home.
    #[cfg(test)]
    if std::env::var_os("ORKA_TEST_HOME").is_some() {
        return base_root();
    }
    Err(if BASE_ROOT.get().is_some() {
        "Set the profile's data folder before reading Thencee data".into()
    } else {
        "Application data unavailable".into()
    })
}
pub fn base_root() -> Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var_os("ORKA_TEST_HOME") {
        return Ok(PathBuf::from(p).join("orka"));
    }
    BASE_ROOT
        .get()
        .cloned()
        .ok_or_else(|| "Application data unavailable".into())
}
pub fn daemon_lock() -> Result<fs::File> {
    let root = root()?;
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("daemon.lock"))
        .map_err(|e| e.to_string())
}
pub fn daemon_running() -> Result<bool> {
    use fs2::FileExt;
    let lock = daemon_lock()?;
    // Polling commands can probe together. Only the worker holds an exclusive lock.
    match FileExt::try_lock_shared(&lock) {
        Ok(()) => {
            FileExt::unlock(&lock).map_err(|e| e.to_string())?;
            Ok(false)
        }
        Err(e) if crate::compat::lock_is_contended(&e) => Ok(true),
        Err(e) => Err(e.to_string()),
    }
}
pub fn profile(id: &str) -> Result<()> {
    Uuid::parse_str(id).map_err(|e| e.to_string())?;
    let r = root()?;
    fs::create_dir_all(&r).map_err(|e| e.to_string())?;
    let account = r.join("account");
    if fs::read_to_string(&account).ok().as_deref() == Some(id) {
        return atomic(&account, id.as_bytes());
    }
    crate::host::get().account_changing("The Thencee account changed. Reconnect the plugin.")?;
    change_account(|| atomic(&account, id.as_bytes()))
}
pub fn guest() -> Result<()> {
    crate::host::get()
        .account_changing("You signed out of Thencee. Sign in and reconnect the plugin.")?;
    let account = root()?.join("account");
    change_account(|| {
        if account.exists() {
            fs::remove_file(&account).map_err(|e| e.to_string())?;
        }
        Ok(())
    })
}
/// Makes an account change with `change`, after taking the Only me items
/// delivered here off this machine while the account leaving is still signed
/// in. Delivery waits until the change is made, so nothing arrives for that
/// account after. Switching or signing out goes ahead if withdrawing fails:
/// the next account's first sync removes what is left.
fn change_account(change: impl FnOnce() -> Result<()>) -> Result<()> {
    let delivery = crate::private_cloud::delivery::hold();
    let withdrawn = delivery
        .as_ref()
        .map_err(String::clone)
        .and_then(crate::private_cloud::delivery::withdraw_everything);
    if let Err(error) = withdrawn {
        eprintln!("Thencee Only me delivery: {error}");
    }
    change()?;
    crate::onboarding::discovery::invalidate_cache();
    drop(delivery);
    crate::host::get().account_changed();
    Ok(())
}
#[derive(PartialEq, Eq)]
pub(crate) struct CacheScope {
    root: PathBuf,
    account: String,
    origin: String,
}

impl CacheScope {
    pub(crate) fn current() -> Result<Self> {
        let root = root()?;
        let account = fs::read_to_string(root.join("account")).unwrap_or("guest".into());
        if account != "guest" {
            Uuid::parse_str(&account).map_err(|e| e.to_string())?;
        }
        let config = global_setting("config")?;
        let origin = config["apiUrl"].as_str().unwrap_or("").to_owned();
        Ok(Self {
            root,
            account,
            origin,
        })
    }

    pub(crate) fn open_blob(&self, hash: &str) -> Result<fs::File> {
        let path = checked_blob_path(&blob_dir(&self.root, &self.origin), hash)?;
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = options.open(path).map_err(|error| error.to_string())?;
        let metadata = file.metadata().map_err(|error| error.to_string())?;
        #[cfg(windows)]
        if crate::windows_platform::is_reparse_point(&metadata) {
            return Err("Blob is a reparse point".into());
        }
        if !metadata.is_file() {
            return Err("Blob is not a regular file".into());
        }
        Ok(file)
    }

    pub(crate) fn record_usage(&self, name: &'static str) {
        self.record_usages(&[name], None);
    }

    /// Records `names` and a limited signal in one batch.
    pub(crate) fn record_usages(
        &self,
        names: &[&str],
        limited: Option<crate::host::LimitedSignal>,
    ) {
        if self.account != "guest" && !self.origin.is_empty() {
            crate::host::get().record_usage(&self.account, &self.origin, names, limited);
        }
    }

    pub(crate) fn claude_worktree_scope(&self) -> Option<String> {
        self.account_scope_digest()
    }
    pub(crate) fn account_scope_digest(&self) -> Option<String> {
        (self.account != "guest" && !self.origin.is_empty()).then(|| {
            digest(
                json!([self.root, self.account, self.origin])
                    .to_string()
                    .as_bytes(),
            )
        })
    }

    /// The selected account, or `None` for a guest.
    pub(crate) fn account(&self) -> Option<&str> {
        (self.account != "guest").then_some(self.account.as_str())
    }

    /// The configured service URL, or an empty string before one is set.
    pub(crate) fn origin(&self) -> &str {
        &self.origin
    }

    pub(crate) fn matches_account(&self, account: &str, origin: &str) -> bool {
        self.account != "guest" && self.account == account && self.origin == origin
    }

    pub(crate) fn open(&self) -> Result<Connection> {
        let legacy = self.root.join("legacy-service.json");
        if !self.origin.is_empty() && !legacy.exists() {
            fs::create_dir_all(&self.root).map_err(|e| e.to_string())?;
            atomic(&legacy, json!(self.origin).to_string().as_bytes())?;
        }
        open_at(&self.path()?)
    }

    pub(crate) fn path(&self) -> Result<PathBuf> {
        if self.account == "guest" {
            Ok(self.root.join(&self.account))
        } else {
            profile_path(&self.account, &self.origin)
        }
    }

    pub(crate) fn open_read_only(&self) -> Result<Connection> {
        Connection::open_with_flags(
            self.path()?.join("sync.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| e.to_string())
    }

    pub(crate) fn blob_reader(&self) -> impl Fn(&str) -> Result<Vec<u8>> {
        let dir = blob_dir(&self.root, &self.origin);
        move |hash| read_blob(&dir, hash)
    }
}

pub fn open() -> Result<Connection> {
    CacheScope::current()?.open()
}
pub fn profile_path(id: &str, origin: &str) -> Result<PathBuf> {
    Uuid::parse_str(id).map_err(|e| e.to_string())?;
    let root = root()?;
    let legacy: Value = fs::read(root.join("legacy-service.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    if legacy.as_str() == Some(origin) && root.join(id).is_dir() {
        return Ok(root.join(id));
    }
    Ok(root
        .join("services")
        .join(digest(origin.as_bytes()))
        .join(id))
}
/// Hook commands name the profile but do not identify its account or service.
pub(crate) fn has_other_connected_cache(db: &Connection) -> Result<bool> {
    let root = root()?.canonicalize().map_err(|error| error.to_string())?;
    let current = fs::canonicalize(db.path().ok_or("Missing active cache path")?)
        .map_err(|error| error.to_string())?;
    let services = root.join("services");
    let account_dir = |name: &str| name == "guest" || Uuid::parse_str(name).is_ok();
    let entries = walkdir::WalkDir::new(&root)
        .max_depth(4)
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_str().unwrap_or_default();
            match entry.depth() {
                0 => true,
                1 => name == "services" || account_dir(name),
                2 if entry.path().parent() == Some(services.as_path()) => {
                    name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
                }
                3 if entry.path().starts_with(&services) => account_dir(name),
                2 | 4 => name == "sync.sqlite",
                _ => false,
            }
        });
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.path_is_symlink() {
            return Ok(true);
        }
        if entry.file_name() != "sync.sqlite" || entry.path() == current {
            continue;
        }
        let other =
            Connection::open_with_flags(entry.path(), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|error| error.to_string())?;
        // A connection in another cache makes ownership uncertain. Disconnected
        // projects and the empty guest cache created before sign-in have no hooks to keep.
        let has_connections = other
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM projects
                    WHERE json_type(value, '$.path') = 'text'
                       OR EXISTS(SELECT 1 FROM json_each(projects.value, '$.sources') AS source
                                 WHERE json_type(source.value, '$.path') = 'text')
                )",
                [],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|error| error.to_string())?;
        if has_connections {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn open_at(root: &Path) -> Result<Connection> {
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    crate::compat::set_permissions_owner_rwx(root)?;
    let db = Connection::open(root.join("sync.sqlite")).map_err(|e| e.to_string())?;
    db.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| e.to_string())?;
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY,value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY,value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS resources(id TEXT PRIMARY KEY,project TEXT NOT NULL,value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS bindings(id TEXT PRIMARY KEY,project TEXT NOT NULL,value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS outbox(id TEXT PRIMARY KEY,project TEXT NOT NULL,path TEXT NOT NULL,value TEXT NOT NULL,error TEXT); CREATE TABLE IF NOT EXISTS cursors(project TEXT PRIMARY KEY,cursor INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS conflicts(id TEXT PRIMARY KEY,project TEXT NOT NULL,value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS activity(id TEXT PRIMARY KEY,value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS active(native_id TEXT PRIMARY KEY,value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS errors(source TEXT PRIMARY KEY,error TEXT NOT NULL); CREATE TABLE IF NOT EXISTS drafts(id TEXT PRIMARY KEY,project TEXT NOT NULL,value TEXT NOT NULL);").map_err(|e|e.to_string())?;
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS resources_project ON resources(project);
         CREATE INDEX IF NOT EXISTS outbox_project ON outbox(project);
         CREATE TRIGGER IF NOT EXISTS clear_reviewed_memory_push AFTER DELETE ON outbox BEGIN
           DELETE FROM meta WHERE key='reviewed-memory-push:'||OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS clear_memory_edit_time AFTER DELETE ON outbox BEGIN
           DELETE FROM meta WHERE key='memory-edit-time:'||OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS clear_replaced_memory_edit_time AFTER UPDATE OF id ON outbox
         WHEN OLD.id<>NEW.id BEGIN
           DELETE FROM meta WHERE key='memory-edit-time:'||OLD.id;
         END;
         DROP TRIGGER IF EXISTS prune_hook_activity;
         DROP TRIGGER IF EXISTS prune_hook_seen;
         DROP TRIGGER IF EXISTS prune_hook_seen_v2;
         CREATE TRIGGER IF NOT EXISTS prune_hook_seen_v3 AFTER UPDATE OF value ON projects BEGIN
            DELETE FROM meta WHERE key IN (
                SELECT tool.prefix || source.id FROM
                (SELECT 'hookSeen:claude:' AS prefix UNION ALL SELECT 'hookSeen:codex:'
                    UNION ALL SELECT 'hookSeen:opencode:' UNION ALL SELECT 'hookSeen:pi:'
                    UNION ALL SELECT 'hookSeen:antigravity:') tool,
                (SELECT old.id AS id WHERE json_type(old.value,'$.sources') IS NOT 'array'
                    UNION SELECT json_extract(value,'$.id') FROM json_each(old.value,'$.sources')) source
                WHERE json_extract(new.value,'$.purged') = 1 OR NOT (
                    (source.id = new.id AND json_type(new.value,'$.sources') IS NOT 'array') OR
                    EXISTS (SELECT 1 FROM json_each(new.value,'$.sources')
                        WHERE json_extract(value,'$.id') = source.id
                          AND json_extract(value,'$.removedAt') IS NULL)
                )
            );
        END;",
    ).map_err(|e| e.to_string())?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS local_resources(id TEXT PRIMARY KEY,project TEXT NOT NULL,value TEXT NOT NULL);").map_err(|e|e.to_string())?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS worktree_routes(scope TEXT PRIMARY KEY,value TEXT NOT NULL); CREATE TABLE IF NOT EXISTS worktree_sessions(tool TEXT NOT NULL,native_id TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(tool,native_id));").map_err(|e| e.to_string())?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS sync_queue(project TEXT PRIMARY KEY,priority INTEGER NOT NULL,reason TEXT NOT NULL,requested_at INTEGER NOT NULL,not_before INTEGER NOT NULL,attempts INTEGER NOT NULL DEFAULT 0);").map_err(|e|e.to_string())?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS intake_receipts(
            id TEXT PRIMARY KEY, project TEXT NOT NULL, request TEXT NOT NULL,
            value TEXT NOT NULL, decided_at INTEGER, seen_at INTEGER NOT NULL, ack_token TEXT
         );
         CREATE INDEX IF NOT EXISTS intake_pending_acks ON intake_receipts(seen_at,id)
         WHERE ack_token IS NOT NULL;
         CREATE INDEX IF NOT EXISTS intake_receipts_decided
         ON intake_receipts(coalesce(decided_at,seen_at*1000000),project);
         CREATE TRIGGER IF NOT EXISTS clear_intake_dispatch AFTER DELETE ON outbox BEGIN
            DELETE FROM meta WHERE key='intake-dispatch:'||OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS clear_replaced_intake_dispatch AFTER UPDATE OF id ON outbox
         WHEN OLD.id<>NEW.id BEGIN
            DELETE FROM meta WHERE key='intake-dispatch:'||OLD.id;
         END;",
    )
    .map_err(|e| e.to_string())?;
    migrate_share_destinations(&db)?;
    Ok(db)
}

/// The hash a selected share's receipt records for its queued change.
pub(crate) fn payload_hash(
    change: &Value,
    require_approval: bool,
    legacy_review: Option<&str>,
) -> String {
    if let Some(confirmation) = legacy_review {
        digest(
            json!(["reconcile-before-review", confirmation, change])
                .to_string()
                .as_bytes(),
        )
    } else if require_approval {
        digest(
            json!(["submit-for-approval", change])
                .to_string()
                .as_bytes(),
        )
    } else {
        digest(change.to_string().as_bytes())
    }
}

fn migrate_share_destinations(db: &Connection) -> Result<()> {
    const LEGACY: &str = "key GLOB 'selected-share:*'
        AND json_extract(value,'$.status')='queued'
        AND json_type(value,'$.requireApproval') IS NULL";
    db.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS selected_share_missing_destination ON meta(key) WHERE {LEGACY}"
    ))
    .map_err(|e| e.to_string())?;
    let from = format!(
        "FROM (SELECT key,value FROM meta WHERE {LEGACY}) m
         JOIN outbox o ON o.id=substr(m.key,length('selected-share:')+1)
         LEFT JOIN projects p ON p.id=o.project WHERE o.path=?1"
    );
    let exists: bool = db
        .query_row(
            &format!("SELECT EXISTS(SELECT 1 {from})"),
            [SELECTED_SHARE_PATH],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !exists {
        return Ok(());
    }
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let rows = rows(
        &tx,
        &format!(
            "SELECT json_object(
            'id',o.id, 'project',o.project, 'change',json(o.value), 'receipt',json(m.value),
            'review',json_type(p.value,'$.governed') IS NOT 'false') {from}"
        ),
        &[&SELECTED_SHARE_PATH],
    )?;
    for row in rows {
        let change = &row["change"];
        let mut receipt = row["receipt"].clone();
        if receipt["requestId"] != row["id"]
            || change["id"] != row["id"]
            || receipt["projectId"] != row["project"]
            || change["projectId"] != row["project"]
            || receipt["payloadHash"] != payload_hash(change, false, None)
        {
            continue;
        }
        let review = row["review"] != 0;
        receipt["requireApproval"] = json!(review);
        if review {
            receipt["legacyReview"] = json!("inferred");
        }
        receipt["payloadHash"] = json!(payload_hash(
            change,
            review,
            receipt["legacyReview"].as_str()
        ));
        set(
            &tx,
            &format!(
                "selected-share:{}",
                row["id"].as_str().ok_or("Missing share request")?
            ),
            &receipt,
        )?;
    }
    tx.commit().map_err(|e| e.to_string())
}
pub(crate) fn global_setting(key: &str) -> Result<Value> {
    match fs::read(root()?.join(format!("{key}.json"))) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
        Err(e) => Err(e.to_string()),
    }
}

pub(crate) fn service_config() -> Result<Value> {
    global_setting("config")
}

pub(crate) fn matches_cloud_account(account: &str, origin: &str) -> Result<bool> {
    if Uuid::parse_str(account).is_err() || origin.is_empty() {
        return Ok(false);
    }
    let config = service_config()?;
    Ok(config["apiUrl"] == origin
        && (config["mode"].is_null() || config["mode"] == "cloud")
        && fs::read_to_string(root()?.join("account")).is_ok_and(|selected| selected == account))
}

pub fn get(db: &Connection, key: &str) -> Result<Value> {
    if matches!(
        key,
        "config" | "background" | "memoryNewestEditWins" | "preAuthAnalyticsOptOut"
    ) {
        return global_setting(key);
    }
    let raw = db.query_row("SELECT value FROM meta WHERE key=?", [key], |r| {
        r.get::<_, String>(0)
    });
    match raw {
        Ok(s) => serde_json::from_str(&s).map_err(|e| e.to_string()),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(Value::Null),
        Err(e) => Err(e.to_string()),
    }
}
pub fn set(db: &Connection, key: &str, value: &Value) -> Result<()> {
    if matches!(
        key,
        "config" | "background" | "memoryNewestEditWins" | "preAuthAnalyticsOptOut"
    ) {
        let r = root()?;
        fs::create_dir_all(&r).map_err(|e| e.to_string())?;
        let service_changed = key == "config" && global_setting(key)?["apiUrl"] != value["apiUrl"];
        if service_changed {
            crate::host::get()
                .account_changing("The Thencee service changed. Reconnect the plugin.")?;
        }
        atomic(&r.join(format!("{key}.json")), value.to_string().as_bytes())?;
        if service_changed {
            crate::onboarding::discovery::invalidate_cache();
            crate::host::get().account_changed();
        }
        return Ok(());
    }
    let encoded = value.to_string();
    let existing = db
        .query_row("SELECT value FROM meta WHERE key=?", [key], |r| {
            r.get::<_, String>(0)
        })
        .ok();
    if existing.as_deref() == Some(encoded.as_str()) {
        return Ok(());
    }
    db.execute(
        "INSERT INTO meta VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key, encoded],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
pub fn rows(db: &Connection, sql: &str, values: &[&dyn rusqlite::ToSql]) -> Result<Vec<Value>> {
    let mut q = db.prepare(sql).map_err(|e| e.to_string())?;
    let rows = q
        .query_map(values, |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.map(|r| serde_json::from_str(&r.map_err(|e| e.to_string())?).map_err(|e| e.to_string()))
        .collect()
}
pub fn upsert(db: &Connection, table: &str, id: &str, project: &str, value: &Value) -> Result<()> {
    if ![
        "projects",
        "resources",
        "bindings",
        "conflicts",
        "drafts",
        "local_resources",
    ]
    .contains(&table)
    {
        return Err("Invalid table".into());
    }
    let sql = if table == "projects" {
        format!(
            "INSERT INTO {table} VALUES(?1,?3) ON CONFLICT(id) DO UPDATE SET value=json_set(excluded.value,'$.localName',json_extract(projects.value,'$.localName'))"
        )
    } else {
        format!("INSERT INTO {table} VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET value=excluded.value")
    };
    db.execute(&sql, params![id, project, value.to_string()])
        .map_err(|e| e.to_string())?;
    Ok(())
}
pub fn device(db: &Connection) -> Result<String> {
    let v = get(db, "device")?;
    if let Some(s) = v.as_str() {
        return Ok(s.into());
    }
    let account = db
        .path()
        .and_then(|path| Path::new(path).parent()?.file_name()?.to_str())
        .and_then(|name| Uuid::parse_str(name).ok());
    let id = account
        .and_then(|account| crate::device_metadata::stable_id(&account))
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    // The worker and the sync heartbeat may both get here on a new profile.
    // The ID stored first stays, so both use it.
    db.execute(
        "INSERT INTO meta VALUES('device',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE json_type(meta.value)<>'text'",
        [json!(id).to_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(get(db, "device")?.as_str().map_or(id, str::to_owned))
}
pub fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or("Missing parent")?;
    if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Destination is a symlink".into());
    }
    let mut staged = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    use std::io::Write;
    staged.write_all(bytes).map_err(|e| e.to_string())?;
    staged.as_file().sync_all().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        crate::windows_platform::persist_file(staged, path).map_err(|e| e.to_string())
    }
    #[cfg(unix)]
    {
        staged.persist(path).map_err(|e| e.to_string())?;
        fs::File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())
    }
}
pub(crate) fn checked_blob_path(dir: &Path, hash: &str) -> Result<PathBuf> {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid hash".into());
    }
    Ok(dir.join(hash))
}

fn blob_dir(root: &Path, origin: &str) -> PathBuf {
    let legacy: Value = fs::read(root.join("legacy-service.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let digest =
        (!origin.is_empty() && legacy.as_str() != Some(origin)).then(|| digest(origin.as_bytes()));
    blob_dir_in_scope(root, digest.as_deref())
}

pub(crate) fn blob_dir_in_scope(root: &Path, service_digest: Option<&str>) -> PathBuf {
    match service_digest {
        Some(digest) => root.join("services").join(digest).join("blobs"),
        None => root.join("blobs"),
    }
}

pub(crate) struct BlobStore {
    dir: PathBuf,
}

impl BlobStore {
    pub(crate) fn current() -> Result<Self> {
        let config = global_setting("config")?;
        let dir = blob_dir(&root()?, config["apiUrl"].as_str().unwrap_or(""));
        Ok(Self { dir })
    }

    pub(crate) fn present(&self, hash: &str, expected_size: u64) -> bool {
        use crate::scan_cache::FileStamp;
        use std::{
            collections::HashMap,
            sync::{LazyLock, Mutex},
        };

        static VERIFIED: LazyLock<Mutex<HashMap<PathBuf, FileStamp>>> =
            LazyLock::new(|| Mutex::new(HashMap::new()));

        let Ok(path) = checked_blob_path(&self.dir, hash) else {
            return false;
        };
        let Some(stamp) = FileStamp::of(&path) else {
            return false;
        };
        if stamp.length != expected_size {
            return false;
        }
        if !crate::scan_cache::is_reconciling()
            && VERIFIED
                .lock()
                .is_ok_and(|cache| cache.get(&path) == Some(&stamp))
        {
            return true;
        }
        let Some(verified) = crate::scan_cache::verified_stamp(&path, hash, expected_size) else {
            return false;
        };
        if let Ok(mut cache) = VERIFIED.lock() {
            if cache.len() >= 8192 {
                cache.clear();
            }
            cache.insert(path, verified);
        }
        true
    }

    pub(crate) fn all_present(&self, files: &[Value]) -> bool {
        files.iter().all(|file| {
            file["hash"]
                .as_str()
                .zip(file["size"].as_u64())
                .is_some_and(|(hash, size)| self.present(hash, size))
        })
    }
}

pub fn blob_path(hash: &str) -> Result<PathBuf> {
    let config = global_setting("config")?;
    let dir = blob_dir(&root()?, config["apiUrl"].as_str().unwrap_or(""));
    let path = checked_blob_path(&dir, hash)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(path)
}
pub fn blob(bytes: &[u8]) -> Result<String> {
    let h = digest(bytes);
    let p = blob_path(&h)?;
    if !fs::read(&p).is_ok_and(|cached| digest(&cached) == h) {
        atomic(&p, bytes)?;
    }
    Ok(h)
}
pub fn blob_read(hash: &str) -> Result<Vec<u8>> {
    let config = global_setting("config")?;
    read_blob(
        &blob_dir(&root()?, config["apiUrl"].as_str().unwrap_or("")),
        hash,
    )
}

fn read_blob(dir: &Path, hash: &str) -> Result<Vec<u8>> {
    let b = fs::read(checked_blob_path(dir, hash)?).map_err(|e| e.to_string())?;
    if digest(&b) != hash {
        return Err("Blob hash mismatch".into());
    }
    Ok(b)
}
pub fn validate_url(raw: &str) -> Result<reqwest::Url> {
    let u = reqwest::Url::parse(raw).map_err(|e| e.to_string())?;
    if u.scheme() != "https"
        && !(u.scheme() == "http" && matches!(u.host_str(), Some("127.0.0.1" | "localhost")))
    {
        return Err("Use HTTPS; localhost HTTP is allowed for development".into());
    }
    if !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err("Invalid service URL".into());
    }
    Ok(u)
}

pub(crate) fn is_managed_origin(origin: &str) -> bool {
    matches!(origin, "https://api.thencee.com" | "https://api.tryorka.ai")
}
