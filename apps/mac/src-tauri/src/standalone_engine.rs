//! The optional thencee companion runs the same native sync cycle with its own
//! state and a short-lived, scoped bearer supplied on the parent's stdin pipe.

use crate::{db, host, indexer, projects, sources, sync};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{
    collections::BTreeSet,
    io::{IsTerminal, Read},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    time::Duration,
};
use uuid::Uuid;

const CONTRACT: u64 = 1;
const MAX_INPUT: u64 = 32_768;
const PROMPT_BYTES: usize = 1_048_576;
const PROMPT_BLOB_BYTES: u64 = 65_536;
const PROMPT_ITEMS: usize = 128;
const PROJECT_DENIED: u8 = 1;
const PROJECT_GRANT_REMOVED: u8 = 2;
const MEMORY_GRANT_REMOVED: u8 = 3;
const CLI_LOGIN_DISABLED: u8 = 4;
const CREDENTIAL_DENIED: u8 = 5;
const THENCEE: &str = if cfg!(windows) {
    "thencee.exe"
} else {
    "thencee"
};
const ENGINE: &str = if cfg!(windows) {
    "thencee-engine.exe"
} else {
    "thencee-engine"
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    account: String,
    origin: String,
    project: String,
    source: Option<String>,
    device: String,
    checkout: PathBuf,
    binding: String,
    primary_remote: Option<String>,
    credential: String,
    connection: String,
    launch: String,
    bearer: String,
    publish: bool,
    wait: u16,
    #[serde(default)]
    prompt_context: bool,
}

pub(crate) fn run(args: &[String]) -> Option<i32> {
    match args.get(1)?.as_str() {
        "--thencee-engine-version" if args.len() == 2 => {
            println!(
                "{}",
                json!({"standaloneSync":CONTRACT,"checkoutLease":1,"promptContext":1})
            );
            Some(0)
        }
        "--thencee-engine" if args.len() == 2 => {
            let input = match read_input() {
                Ok(input) => input,
                Err(error) => {
                    println!("{}", json!({"ok":false,"error":error}));
                    return Some(1);
                }
            };
            let bearer = input.bearer.clone();
            let project = input.project.clone();
            let wants_prompt = input.prompt_context;
            let refused = Arc::new(AtomicU8::new(0));
            let (code, mut result) = match execute(input, Arc::clone(&refused)) {
                Ok(result) => (0, result),
                Err(error) => (1, json!({"ok":false,"error":error})),
            };
            if wants_prompt {
                result["promptAccess"] = match refused.load(Ordering::Relaxed) {
                    PROJECT_DENIED => json!({"status":403,"projectId":project,"kind":"feed"}),
                    PROJECT_GRANT_REMOVED => {
                        json!({"status":200,"projectId":project,"kind":"projectGrant"})
                    }
                    MEMORY_GRANT_REMOVED => {
                        json!({"status":200,"projectId":project,"kind":"memoryGrant"})
                    }
                    CLI_LOGIN_DISABLED => json!({"status":403,"projectId":project,"kind":"login"}),
                    CREDENTIAL_DENIED => {
                        json!({"status":401,"projectId":project,"kind":"credential"})
                    }
                    _ => Value::Null,
                };
            }
            let output = result.to_string();
            if bearer.is_empty() {
                println!("{output}");
            } else {
                println!("{}", output.replace(&bearer, "[redacted]"));
            }
            Some(code)
        }
        "--thencee-engine" | "--thencee-engine-version" => Some(2),
        _ => None,
    }
}

fn read_input() -> db::Result<Input> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err("Run thencee sync --engine in your linked checkout.".into());
    }
    let mut raw = Vec::new();
    stdin
        .lock()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    if raw.len() as u64 > MAX_INPUT {
        return Err("The companion request is too large.".into());
    }
    serde_json::from_slice(&raw).map_err(|_| "Invalid thencee companion request.".into())
}

fn execute(input: Input, refused: Arc<AtomicU8>) -> db::Result<Value> {
    let origin = db::validate_url(&input.origin)?;
    if origin.as_str().trim_end_matches('/') != input.origin
        || !input.bearer.starts_with("thencee_cli_")
        || !input
            .bearer
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        || input.binding.len() != 64
        || !input.binding.bytes().all(|byte| byte.is_ascii_hexdigit())
        || [
            &input.account,
            &input.project,
            &input.device,
            &input.credential,
            &input.connection,
            &input.launch,
        ]
        .into_iter()
        .chain(input.source.as_ref())
        .any(|id| !Uuid::parse_str(id).is_ok_and(|value| value.to_string() == *id))
    {
        return Err("The companion needs a scoped thencee sign-in and a bound checkout.".into());
    }
    let home = standalone_home()?;
    reject_installed_desktop(&home)?;
    let (checkout, git_dir) = checked_checkout(
        &input.checkout,
        &input.binding,
        input.primary_remote.as_deref(),
    )?;
    let checkout_identity = indexer::folder_identity(&checkout)?;
    let state = json!([
        input.origin,
        input.account,
        input.connection,
        input.project,
        input.source,
        input.binding
    ]);
    let key = db::digest(state.to_string().as_bytes());
    let pinned = Pinned::watch(&home, std::env::current_exe().ok().as_deref());
    let host = Box::leak(Box::new(StandaloneHost {
        bearer: input.bearer,
        account: input.account,
        project: input.project,
        origin: input.origin,
        checkout: checkout.clone(),
        binding: input.binding.clone(),
        primary_remote: input.primary_remote.clone(),
        refused,
        pinned,
    }));
    host::register(host);
    tokio::runtime::Runtime::new()
        .map_err(|error| error.to_string())?
        .block_on(async {
            let account = host.account.as_str();
            let project = host.project.as_str();
            let origin = host.origin.as_str();
            let live = sync::api_at(account, origin, "GET", "/v2/cli/credential", None).await?;
            let grant = &live["grant"];
            let confirmed = live["accountId"] == account
                && live["credentialId"] == input.credential
                && grant["connectionId"] == input.connection;
            if confirmed {
                host.observe_current_grant(grant);
            }
            if !confirmed || grant["write"] != true
                || grant["personal"] != true
                || !grant["projectIds"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id == project))
                || !grant["kinds"].as_array().is_some_and(|kinds| {
                    ["memory", "skill", "session", "plan"]
                        .iter()
                        .all(|kind| kinds.iter().any(|allowed| allowed == *kind))
                })
            {
                return Err(
                    "The saved thencee connection no longer grants this project full sync access."
                        .into(),
                );
            }
            let catalog =
                sync::api_at(account, origin, "GET", projects::CATALOG_PATH, None).await?;
            let item = catalog
                .as_array()
                .and_then(|items| items.iter().find(|item| item["id"] == project))
                .ok_or("The linked project is unavailable to this connection.")?;

            // Verify the actual checkout and attachment before opening the cache.
            let mut project_view = item.clone();
            sources::attach_standalone(&mut project_view, input.source.as_deref(), &checkout, &checkout_identity)?;
            let claim = json!({"account":account,"origin":origin,"project":project,"source":input.source,
                "binding":input.binding,"primaryRemote":input.primary_remote,"connection":input.connection,"launch":input.launch});
            let _checkout_lock = hold_claim(&git_dir, &input.launch, &claim)?;
            checked_checkout(&checkout, &input.binding, input.primary_remote.as_deref())?;
            reject_installed_desktop(&home)?;
            let mut path = home;
            for component in [".thencee", "engine", &key] {
                push_private_dir(&mut path, component)?;
            }
            db::set_base_root(path.clone());
            db::set_root(path);
            let _daemon = db::daemon_lock()?;
            fs2::FileExt::try_lock_exclusive(&_daemon)
                .map_err(|_| "This checkout's companion is already running.")?;
            db::set(&db::open()?, "config", &json!({"apiUrl":origin}))?;
            db::profile(account)?;
            let db = db::open()?;
            db::set(&db, "user", &json!(account))?;
            db::set(&db, "device", &json!(input.device))?;
            projects::merge_catalog(&db, &json!([item]))?;
            let mut project_view =
                db::rows(&db, "SELECT value FROM projects WHERE id=?", &[&project])?
                    .into_iter()
                    .next()
                    .ok_or("The project is unavailable in the companion cache.")?;
            projects::active(&db, project)?;
            checked_checkout(&checkout, &input.binding, input.primary_remote.as_deref())?;
            sources::attach_standalone(&mut project_view, input.source.as_deref(), &checkout, &checkout_identity)?;
            project_view["sharing"] = if input.publish {
                json!(projects::Sharing::new_project())
            } else {
                json!(projects::Sharing::default())
            };
            db::upsert(&db, "projects", project, project, &project_view)?;
            drop(db);

            let owner_file = git_dir.join("thencee/engine.json");
            let mut owner = read_claim(&owner_file, &claim)?;
            owner["pending"] = json!(false);
            db::atomic(&owner_file, owner.to_string().as_bytes())?;
            let mut headless =
                sync::Headless::waiting(Duration::from_secs(u64::from(input.wait.min(3600))));
            sync::headless_once((account, origin), Some(project), &mut headless).await?;
            let mut result = crate::headless_sync::standalone_summary(account, origin, project, &headless).await?;
            host::get().check_checkout()?;
            if crate::private_cloud::capture::save_due(account, origin).await.is_err() {
                result["onlyMeCaptureError"] = json!("Automatic Only me saving could not finish this pass.");
            }
            host::get().check_checkout()?;
            if input.prompt_context && headless.project_feed_read {
                if let Ok(context) = prompt_context(project, input.source.as_deref()) {
                    result["promptContext"] = context;
                }
            }
            Ok(result)
        })
}

/// A projection of the successfully refreshed Team cache, sent only to the
/// parent CLI. Local drafts and private items cannot source a prompt snapshot.
fn prompt_context(project: &str, source: Option<&str>) -> db::Result<Value> {
    let db = db::open()?;
    let held = db::get(&db, &format!("held-memory-ids:{project}"))?;
    let resources = db::rows(
        &db,
        "SELECT value FROM resources WHERE project=? AND json_extract(value,'$.kind')='memory'
         ORDER BY json_extract(value,'$.updatedAt') DESC, id",
        &[&project],
    )?;
    let superseded: BTreeSet<_> = resources
        .iter()
        .filter(|item| item["deleted"] == false)
        .flat_map(|item| {
            item["memory"]["supersedes"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .filter_map(Value::as_str)
        .collect();
    let cache = db::BlobStore::current()?;
    let expected_source = json!(source);
    let mut visible = Vec::new();
    let mut texts = Map::new();
    let mut remaining = PROMPT_BYTES;
    for resource in &resources {
        let Some(id) = resource["resourceId"].as_str() else {
            continue;
        };
        if resource["projectId"] != project
            || resource["sourceId"] != expected_source
            || resource["deleted"] != false
            || resource["revision"].as_u64().unwrap_or(0) == 0
            || !matches!(
                resource["access"]["mode"].as_str(),
                Some("read" | "suggest" | "publish")
            )
            || !(resource["audience"].is_null() || resource["audience"] == "team")
            || superseded.contains(id)
            || held
                .as_array()
                .is_some_and(|ids| ids.iter().any(|held| held == id))
            || crate::governance::protected(resource)
        {
            continue;
        }
        let file = &resource["files"][0];
        let Some((hash, size)) = file["hash"].as_str().zip(file["size"].as_u64()) else {
            continue;
        };
        if size > PROMPT_BLOB_BYTES || !cache.present(hash, size) {
            continue;
        }
        let Ok(text) = db::blob_read(hash)
            .and_then(|bytes| String::from_utf8(bytes).map_err(|e| e.to_string()))
        else {
            continue;
        };
        let item = json!({"projectId":project,"sourceId":source,"resourceId":id,"kind":"memory",
            "title":resource["title"],"source":resource["source"],"logicalPath":resource["logicalPath"],
            "memory":resource["memory"],"revision":resource["revision"],"updatedAt":resource["updatedAt"],
            "deleted":false,"access":{"mode":resource["access"]["mode"]},"files":[{"hash":hash}]});
        let bytes = item.to_string().len() + json!({(hash):&text}).to_string().len() + 2;
        if bytes > remaining {
            continue;
        }
        remaining -= bytes;
        visible.push(item);
        texts.insert(hash.to_owned(), Value::String(text));
        if visible.len() == PROMPT_ITEMS {
            break;
        }
    }
    Ok(json!({"projectId":project,"sourceId":source,"resources":visible,"texts":texts}))
}

fn standalone_home() -> db::Result<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(home) = std::env::var_os("THENCEE_TEST_HOME") {
        return Ok(home.into());
    }
    dirs::home_dir().ok_or_else(|| "Can't find your home folder.".into())
}

fn reject_installed_desktop(home: &Path) -> db::Result<()> {
    let test = cfg!(debug_assertions) && std::env::var_os("THENCEE_TEST_HOME").is_some();
    let system = if test {
        home.join("system")
    } else {
        PathBuf::from("/")
    };
    let data = if test {
        Some(home.join("data/com.orka.v1"))
    } else {
        db::default_base_root()
    };
    let installed = if cfg!(target_os = "macos") {
        system.join("Applications/Orka.app").exists() || home.join("Applications/Orka.app").exists()
    } else if cfg!(target_os = "windows") {
        let local = if test {
            Some(home.join("data"))
        } else {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        };
        local.is_some_and(|path| path.join("Orka/uninstall.exe").exists())
    } else {
        system.join("usr/bin/orka").exists()
    };
    if installed || data.is_some_and(|path| path.exists()) {
        return Err("Orka desktop manages sync on this machine.".into());
    }
    Ok(())
}

fn checked_checkout(
    path: &Path,
    fingerprint: &str,
    primary: Option<&str>,
) -> db::Result<(PathBuf, PathBuf)> {
    use orka_core::checkout;

    let root = checkout::canonical(path).map_err(|error| error.to_string())?;
    let (current, git_dir) = checkout::fingerprint(&root)?;
    let (origin, remotes) = checkout::remote_urls(&root)?;
    if current != fingerprint || checkout::primary_remote(&origin, &remotes).as_deref() != primary {
        return Err(host::CHECKOUT_CHANGED.into());
    }
    Ok((root, git_dir))
}

fn hold_claim(git: &Path, launch: &str, expected: &Value) -> db::Result<std::fs::File> {
    let record = git.join("thencee");
    if !std::fs::symlink_metadata(&record).is_ok_and(|meta| meta.is_dir()) {
        return Err("Run thencee sync --engine in the original linked checkout.".into());
    }
    let native = open_lock(&record.join("engine-process.lock"))?;
    native
        .try_lock()
        .map_err(|_| "Another checkout operation is still running.")?;
    // Only this invocation's launcher holds this lease. Another checkout
    // command can acquire the primary lock after an earlier parent stops.
    let parent = open_lock(&record.join(format!("engine-launch-{launch}.lock")))?;
    if !matches!(parent.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
        return Err("The thencee engine launcher is no longer running.".into());
    }
    read_claim(&record.join("engine.json"), expected)?;
    Ok(native)
}

fn open_lock(path: &Path) -> db::Result<std::fs::File> {
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()) {
        return Err("The thencee checkout operation lock is required.".into());
    }
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| error.to_string())
}

fn read_claim(path: &Path, expected: &Value) -> db::Result<Value> {
    if !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_INPUT)
    {
        return Err("Run thencee sync --engine in the original linked checkout.".into());
    }
    let state: Value =
        serde_json::from_slice(&std::fs::read(path).map_err(|error| error.to_string())?)
            .map_err(|_| "Malformed thencee checkout claim.")?;
    if !expected
        .as_object()
        .is_some_and(|fields| fields.iter().all(|(key, value)| state[key] == *value))
    {
        return Err("The thencee checkout claim changed.".into());
    }
    Ok(state)
}

fn push_private_dir(path: &mut PathBuf, component: &str) -> db::Result<()> {
    path.push(component);
    match std::fs::create_dir(&path) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.to_string()),
    }
    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
        return Err("The companion's state folder must be local and cannot be linked.".into());
    }
    crate::compat::set_permissions_owner_rwx(path)
}

struct StandaloneHost {
    bearer: String,
    account: String,
    project: String,
    origin: String,
    checkout: PathBuf,
    binding: String,
    primary_remote: Option<String>,
    refused: Arc<AtomicU8>,
    pinned: Pinned,
}

/// The copy of thencee pinned in `~/.thencee/bin` for prompt hooks and
/// background sync, as this engine found it. thencee pins its engine beside
/// it, and replaces both when a newer one lands.
struct Pinned {
    /// The pinned thencee, as thencee names it.
    binary: PathBuf,
    /// `version.json`, which thencee writes once a copy is in place, and what
    /// it held as this engine started.
    record: PathBuf,
    seen: Option<Vec<u8>>,
    /// Whether this engine is the pinned one.
    here: bool,
}

impl Pinned {
    fn watch(home: &Path, engine: Option<&Path>) -> Self {
        let folder = home.join(".thencee").join("bin");
        let folder = std::fs::canonicalize(&folder).unwrap_or(folder);
        let record = folder.join("version.json");
        Self {
            here: engine
                .and_then(|engine| std::fs::canonicalize(engine).ok())
                .is_some_and(|engine| engine == folder.join(ENGINE)),
            seen: std::fs::read(&record).ok(),
            binary: folder.join(THENCEE),
            record,
        }
    }

    /// The program that hooks and agents run to call back: the pinned
    /// thencee, which stays where it is when npm moves its own copy. Without
    /// one, the thencee that `engine` came with, or `engine` itself.
    fn executable(&self, engine: &Path) -> PathBuf {
        let beside = engine.with_file_name(THENCEE);
        let found = [&self.binary, &beside]
            .into_iter()
            .find(|path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()))
            .cloned();
        found.unwrap_or_else(|| engine.to_owned())
    }

    /// Whether thencee pinned another copy since this engine, the pinned
    /// one, started. Its scheduler then starts the new one. A copy that was
    /// removed doesn't count: there is no new one to start.
    fn changed(&self) -> bool {
        self.here && std::fs::read(&self.record).is_ok_and(|now| self.seen.as_ref() != Some(&now))
    }
}

impl StandaloneHost {
    fn observe_current_grant(&self, grant: &Value) {
        let removed = |field: &Value, id: &str| {
            field.as_array().is_some_and(|ids| {
                ids.iter().all(Value::is_string) && !ids.iter().any(|value| value == id)
            })
        };
        if removed(&grant["kinds"], "memory") {
            self.refused
                .fetch_max(MEMORY_GRANT_REMOVED, Ordering::Relaxed);
        } else if removed(&grant["projectIds"], &self.project) {
            self.refused
                .fetch_max(PROJECT_GRANT_REMOVED, Ordering::Relaxed);
        }
    }
}

impl host::TokenSource for StandaloneHost {
    fn token<'a>(&'a self, owner: &'a str, origin: &'a str) -> host::TokenFuture<'a> {
        Box::pin(async move {
            self.fresh_token(owner, origin)?
                .ok_or_else(|| "Companion sign-in scope changed.".into())
        })
    }

    fn fresh_token(&self, owner: &str, origin: &str) -> db::Result<Option<String>> {
        Ok((self.account == owner && self.origin == origin).then(|| self.bearer.clone()))
    }
}

impl host::Host for StandaloneHost {
    fn tokens(&self) -> &dyn host::TokenSource {
        self
    }
    fn standalone_project(&self) -> Option<&str> {
        Some(&self.project)
    }
    fn check_checkout(&self) -> db::Result<()> {
        checked_checkout(
            &self.checkout,
            &self.binding,
            self.primary_remote.as_deref(),
        )
        .map(|_| ())
        .map_err(|_| host::CHECKOUT_CHANGED.into())
    }
    fn service_error_text(&self, message: &str) -> String {
        crate::session_redaction::SessionRedactor::text(
            &message.replace(&self.bearer, "[REDACTED]"),
        )
    }
    fn observe_service_refusal(&self, path: &str, status: u16, body: &Value) {
        let feed = path.split_once('?').is_some_and(|(path, query)| {
            path == "/v2/sync/pull"
                && query
                    .split('&')
                    .any(|param| param.strip_prefix("projectId=") == Some(&self.project))
        });
        if status == 401 && (path == "/v2/cli/credential" || feed) {
            self.refused.fetch_max(CREDENTIAL_DENIED, Ordering::Relaxed);
        } else if status == 403
            && path == "/v2/cli/credential"
            && body["code"] == "cli_login_unavailable"
        {
            self.refused
                .fetch_max(CLI_LOGIN_DISABLED, Ordering::Relaxed);
        } else if status == 403
            && feed
            && (body["code"] == "not_granted" || body["error"] == "Project access denied")
        {
            self.refused.fetch_max(PROJECT_DENIED, Ordering::Relaxed);
        }
    }
    fn account_changing(&self, _: &str) -> db::Result<()> {
        Ok(())
    }
    fn account_changed(&self) {}
    fn record_usage(&self, _: &str, _: &str, _: &[&str], _: Option<host::LimitedSignal>) {}
    fn update_pending(&self) -> bool {
        self.pinned.changed()
    }
    fn profile(&self) -> &str {
        "thencee"
    }
    fn executable(&self) -> std::io::Result<PathBuf> {
        Ok(self.pinned.executable(&std::env::current_exe()?))
    }
    fn capabilities(&self, origin: String) -> host::CapabilitiesFuture<'_> {
        Box::pin(
            async move { sync::api_at(&self.account, &origin, "GET", "/v2/instance", None).await },
        )
    }
    fn signed_in_user(&self) -> db::Result<Value> {
        Ok(json!({"id":self.account}))
    }
    fn record_outcome(&self, _: &str, _: &str, _: &'static str) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Host;
    use std::fs;

    /// The host `execute` makes for the engine at `engine`.
    fn host(home: &Path, engine: &Path) -> StandaloneHost {
        StandaloneHost {
            bearer: String::new(),
            account: String::new(),
            project: String::new(),
            origin: String::new(),
            checkout: PathBuf::new(),
            binding: String::new(),
            primary_remote: None,
            refused: Arc::default(),
            pinned: Pinned::watch(home, Some(engine)),
        }
    }

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn the_engine_calls_back_into_the_pinned_thencee_and_stops_waiting_once_another_lands() {
        let folder = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(folder.path()).unwrap();
        let pinned = home.join(".thencee/bin");
        write(&pinned.join(THENCEE), "thencee");
        write(&pinned.join(ENGINE), "engine");
        write(&pinned.join("version.json"), "first");
        let npm = home.join("npm").join(ENGINE);
        write(&npm, "engine");
        write(&npm.with_file_name(THENCEE), "thencee");

        let engine = host(&home, &pinned.join(ENGINE));
        let other = host(&home, &npm);
        // Hooks name the copy that stays where it is, whichever engine runs.
        for host in [&engine, &other] {
            assert_eq!(host.executable().unwrap(), pinned.join(THENCEE));
            assert!(!host.update_pending());
        }
        write(&pinned.join("version.json"), "second");
        assert!(engine.update_pending());
        // An engine npm runs isn't the one that was replaced.
        assert!(!other.update_pending());
        // A copy that was removed has nothing to start instead.
        fs::remove_file(pinned.join("version.json")).unwrap();
        assert!(!engine.update_pending());
    }

    #[test]
    fn without_a_pinned_thencee_hooks_call_the_thencee_the_engine_came_with() {
        let folder = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(folder.path()).unwrap();
        let npm = home.join("npm").join(ENGINE);
        write(&npm, "engine");
        let nothing = Pinned::watch(&home, Some(&npm));
        assert!(!nothing.here);
        assert_eq!(nothing.executable(&npm), npm);
        write(&npm.with_file_name(THENCEE), "thencee");
        assert_eq!(nothing.executable(&npm), npm.with_file_name(THENCEE));
        // Something that isn't a file, such as a folder, isn't a thencee.
        fs::create_dir_all(home.join(".thencee/bin").join(THENCEE)).unwrap();
        let folder = Pinned::watch(&home, Some(&npm));
        assert_eq!(folder.executable(&npm), npm.with_file_name(THENCEE));
        // With no record yet, the first copy pinned counts as another.
        write(&home.join(".thencee/bin").join(ENGINE), "engine");
        let unrecorded = Pinned::watch(&home, Some(&home.join(".thencee/bin").join(ENGINE)));
        assert!(unrecorded.here && !unrecorded.changed());
        write(&home.join(".thencee/bin/version.json"), "first");
        assert!(unrecorded.changed());
    }
}
