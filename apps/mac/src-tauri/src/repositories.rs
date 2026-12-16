use crate::{
    db::{self, Result},
    host::Completion,
    projects, sources, sync,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::io::AsyncReadExt;
use uuid::Uuid;
use zeroize::Zeroizing;

static JOBS: LazyLock<Mutex<HashMap<String, Arc<AtomicBool>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
mod access;
pub(crate) mod recovery;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Context {
    user: String,
    service: String,
}
impl Context {
    fn check(&self) -> Result<()> {
        let db = db::open()?;
        if db::get(&db, "user")? != self.user || db::get(&db, "config")?["apiUrl"] != self.service {
            return Err("Account or service changed; reopen repository setup".into());
        }
        Ok(())
    }
    fn database(&self) -> Result<rusqlite::Connection> {
        db::open_at(&db::profile_path(&self.user, &self.service)?)
    }
    async fn api(&self, action: &str, input: Value) -> Result<Value> {
        self.check()?;
        let result = sync::api_at(
            &self.user,
            &self.service,
            "POST",
            "/v2/github/action",
            Some(&json!({"action":action,"input":input})),
        )
        .await?;
        self.check()?;
        Ok(result)
    }
}

pub(crate) fn verify_remote(root: &Path, expected: &str) -> Result<()> {
    use crate::onboarding::discovery::{key_for_remote, remote_keys};
    let key = key_for_remote(expected).ok_or("Invalid repository URL")?;
    let keys = remote_keys(root)?;
    if keys.contains(&key) {
        Ok(())
    } else if keys.is_empty() {
        Err("This folder has no Git remote, so Thencee can't confirm it is the linked repository. Choose the checkout cloned from GitHub, or add its remote.".into())
    } else {
        Err("This folder's Git remote does not match the linked repository. Choose the correct checkout in Source folders.".into())
    }
}
fn matching_source(project: &Value, selected: &Value) -> Result<Value> {
    use crate::onboarding::discovery::key_for_remote;
    let clone_url = selected["cloneUrl"].as_str().ok_or("Invalid repository")?;
    let key = key_for_remote(clone_url).ok_or("Invalid repository")?;
    let matches: Vec<_> = sources::views(project)
        .into_iter()
        .filter(|source| {
            if source["repository"].is_object() {
                return selected["id"].is_string() && source["repository"]["id"] == selected["id"];
            }
            source["sourceRemoteKey"] == key
                || source["path"].as_str().is_some_and(|path| {
                    sources::validate(source).is_ok()
                        && verify_remote(Path::new(path), clone_url).is_ok()
                })
        })
        .collect();
    match matches.as_slice() {
        [] => Ok(Value::Null),
        [source] => Ok(json!({"sourceId":source["sourceId"]})),
        _ => Err("Several connected folders match this repository. Use Link GitHub repository beside the intended folder.".into()),
    }
}
fn clone_url(value: &str) -> Result<()> {
    let url = reqwest::Url::parse(value).map_err(|_| "Invalid clone URL")?;
    let parts: Vec<_> = url.path().trim_start_matches('/').split('/').collect();
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || parts.len() != 2
        || !parts[1].ends_with(".git")
        || parts.iter().any(|part| {
            part.is_empty()
                || *part == "."
                || *part == ".."
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
    {
        return Err("Choose a GitHub.com HTTPS repository".into());
    }
    Ok(())
}
fn source(context: &Context, project: &str, id: &str) -> Result<Value> {
    let db = context.database()?;
    let project = crate::governance::project(&db, project)?;
    project["sources"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["id"] == id && sources::is_active_source(item))
        })
        .cloned()
        .ok_or("Source no longer belongs to this project".into())
}
fn save(context: &Context, job: &Value) -> Result<()> {
    db::set(
        &context.database()?,
        &format!(
            "repository-job:{}",
            job["id"].as_str().ok_or("Missing clone job")?
        ),
        job,
    )
}
fn active(id: &str) -> bool {
    JOBS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(id)
}
fn list(context: &Context) -> Result<Value> {
    let db = context.database()?;
    let mut jobs = db::rows(&db, "SELECT value FROM meta WHERE key LIKE 'repository-job:%' ORDER BY json_extract(value,'$.createdAt') DESC LIMIT 100", &[])?;
    for job in &mut jobs {
        if matches!(
            job["state"].as_str(),
            Some("queued" | "cloning" | "connecting")
        ) && !active(job["id"].as_str().unwrap_or(""))
        {
            job["state"] = json!("interrupted");
            job["message"] = json!(
                "Clone interrupted. Retry connecting a completed checkout, or start a new clone."
            );
            save(context, job)?;
        }
    }
    Ok(json!(jobs))
}

fn git_command() -> tokio::process::Command {
    let mut command = tokio::process::Command::new("/usr/bin/git");
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        .args([
            "-c",
            "credential.helper=",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "protocol.file.allow=never",
            "-c",
            "http.followRedirects=false",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

fn checkout_needs_setup(root: &Path) -> bool {
    if root.join(".gitmodules").symlink_metadata().is_ok() {
        return true;
    }
    let entries = walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| entry.file_name() != ".git");
    for (index, entry) in entries.enumerate() {
        if index >= 20_000 {
            return true;
        }
        let Ok(entry) = entry else {
            return true;
        };
        if entry.file_name() != ".gitattributes" {
            continue;
        }
        if !entry.file_type().is_file()
            || entry
                .metadata()
                .map_or(true, |metadata| metadata.len() > 65_536)
        {
            return true;
        }
        match fs::read_to_string(entry.path()) {
            Ok(attributes) if !attributes.contains("filter=lfs") => {}
            _ => return true,
        }
    }
    false
}

#[cfg(unix)]
fn move_checkout(from: &Path, to: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes()).map_err(|_| "Invalid clone path")?;
    let to = CString::new(to.as_os_str().as_bytes()).map_err(|_| "Invalid clone path")?;
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let result = -1;
    if result != 0 {
        return Err(
            "Destination already exists or cannot be created. Choose another location.".into(),
        );
    }
    Ok(())
}
#[cfg(not(unix))]
fn move_checkout(_from: &Path, _to: &Path) -> Result<()> {
    Err("Cloning is not supported on this platform".into())
}

async fn run_git(
    mut command: tokio::process::Command,
    canceled: Arc<AtomicBool>,
    context: Option<&Context>,
    mut progress: impl FnMut(u8),
) -> Result<()> {
    let mut child = command.spawn().map_err(|_| {
        "Git is unavailable. Install Git or Apple's Command Line Tools, then try again."
    })?;
    let mut stderr = child.stderr.take().ok_or("Cannot read Git progress")?;
    let deadline = Instant::now() + Duration::from_secs(1800);
    let mut next_scope_check = Instant::now();
    let mut stop = || {
        let now = Instant::now();
        if canceled.load(Ordering::Relaxed) || now > deadline {
            return true;
        }
        if now >= next_scope_check {
            next_scope_check = now + Duration::from_millis(150);
            return context.is_some_and(|scope| scope.check().is_err());
        }
        false
    };
    let mut buffer = [0u8; 2048];
    loop {
        if stop() {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err("Clone canceled, timed out, or the account/service changed".into());
        }
        tokio::select! {
            read = stderr.read(&mut buffer) => {
                let size = read.map_err(|_| "Cannot read Git progress")?;
                if size == 0 { break; }
                let output = String::from_utf8_lossy(&buffer[..size]);
                for part in output.split('%').rev().skip(1) {
                    let number: String = part.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<String>().chars().rev().collect();
                    if let Ok(percent) = number.parse::<u8>() { if percent <= 100 { progress(percent); break; } }
                }
            },
            _ = tokio::time::sleep(Duration::from_millis(150)) => {}
        }
    }
    let status = loop {
        if stop() {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err("Clone canceled, timed out, or the account/service changed".into());
        }
        tokio::select! {
            status = child.wait() => break status.map_err(|_| "Cannot finish Git clone")?,
            _ = tokio::time::sleep(Duration::from_millis(150)) => {}
        }
    };
    if canceled.load(Ordering::Relaxed) || context.is_some_and(|scope| scope.check().is_err()) {
        return Err("Clone canceled or the account/service changed".into());
    }
    if !status.success() {
        return Err("Git clone failed. Check repository access, Git installation, disk space and folder permissions, then retry.".into());
    }
    Ok(())
}

pub(crate) fn binding_matches(source: &Value, repository_id: &str, revision: u64) -> bool {
    source["repository"]["id"] == repository_id
        && source["repository"]["revision"] == revision
        && source["repositoryRevision"]
            .as_u64()
            .is_none_or(|cached| cached == revision)
}

async fn attach(context: &Context, job: &Value) -> Result<bool> {
    let project = job["projectId"].as_str().ok_or("Missing project")?;
    let source_id = job["sourceId"].as_str().ok_or("Missing source")?;
    let repository_id = job["repositoryId"]
        .as_str()
        .ok_or("Missing clone repository")?;
    let revision = job["bindingRevision"]
        .as_u64()
        .filter(|revision| *revision > 0)
        .ok_or("Missing clone repository link revision")?;
    let lock = projects::wait_for_lock_async(projects::FOREGROUND_LOCK_WAIT).await?;
    context.check()?;
    let current = context
        .api("access", json!({"projectId":project,"sourceId":source_id}))
        .await?;
    let changed = "Repository link or GitHub access changed. Review this source before connecting.";
    if current["state"] != "ready"
        || current["repository"]["id"] != repository_id
        || current["bindingRevision"] != revision
    {
        return Err(changed.into());
    }
    if let Err(error) = refresh_catalog(context).await {
        let temporary = error == "Cloud unavailable; local work stays queued"
            || matches!(
                error.split_once(':').map(|(status, _)| status),
                Some("408" | "429" | "502" | "503" | "504")
            );
        if !temporary {
            return Err(error);
        }
        eprintln!("clone catalog refresh unavailable: {error}");
    }
    let cached = source(context, project, source_id)?;
    if !binding_matches(&cached, repository_id, revision) {
        return Err(changed.into());
    }
    let path = job["destination"]
        .as_str()
        .ok_or("Missing clone destination")?;
    if !crate::indexer::folder_identity_matches(
        Path::new(path),
        job["folderIdentity"]
            .as_str()
            .ok_or("Clone did not finish; start a new clone")?,
    )? {
        return Err("Cloned folder was replaced; locate and verify it again".into());
    }
    let current_key = current["repository"]["cloneUrl"]
        .as_str()
        .and_then(crate::onboarding::discovery::key_for_remote);
    let clone_proof = job["checkoutRemoteKey"]
        .as_str()
        .filter(|key| Some(*key) == current_key.as_deref())
        .zip(job["checkoutGitIdentity"].as_str());
    sources::connect_sources_locked(
        project.into(),
        vec![path.into()],
        Some(source_id.into()),
        Some((&context.user, &context.service)),
        None,
        Some(sources::CloneBinding {
            repository_id,
            revision,
            checkout: clone_proof,
        }),
        sources::FirstSync::AfterDelay,
        lock,
        sources::FolderOptions::default(),
    )
    .await
}

async fn clone_job(
    context: Context,
    mut job: Value,
    canceled: Arc<AtomicBool>,
    completion: Option<Completion>,
) {
    let mut cloned = false;
    let result: Result<bool> = async {
        let project = job["projectId"].as_str().ok_or("Missing project")?.to_owned();
        let source_id = job["sourceId"].as_str().ok_or("Missing source")?.to_owned();
        let mut response = context.api("clone-credentials", json!({"projectId":project,"sourceId":source_id})).await?;
        let token = Zeroizing::new(response["token"].as_str().ok_or("Connect GitHub before cloning")?.to_owned());
        response.as_object_mut().ok_or("Invalid clone response")?.remove("token");
        let url = response["repository"]["cloneUrl"].as_str().ok_or("Missing clone URL")?;
        clone_url(url)?;
        if response["repository"]["id"] != job["repositoryId"] || response["bindingRevision"] != job["bindingRevision"] { return Err("Repository link changed. Refresh before cloning.".into()); }
        let destination = PathBuf::from(job["destination"].as_str().ok_or("Missing destination")?);
        if destination.symlink_metadata().is_ok() { return Err("Destination already exists; locate it or choose another folder".into()); }
        let stage = tempfile::Builder::new().prefix(".orka-clone-").tempdir_in(destination.parent().ok_or("Missing parent folder")?).map_err(|_| "Cannot create the clone directory; check folder permissions")?;
        let checkout = stage.path().join("checkout");
        let askpass = stage.path().join("askpass");
        fs::write(&askpass, "#!/bin/sh\ncase \"$1\" in\n*Username*) printf '%s\\n' x-access-token ;;\n*Password*) printf '%s\\n' \"$ORKA_GITHUB_CLONE_TOKEN\" ;;\n*) exit 1 ;;\nesac\n").map_err(|_| "Cannot prepare Git authentication")?;
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; fs::set_permissions(&askpass, fs::Permissions::from_mode(0o700)).map_err(|_| "Cannot prepare Git authentication")?; }
        let mut command = git_command();
        command.env("GIT_ASKPASS", &askpass).env("ORKA_GITHUB_CLONE_TOKEN", token.as_str()).args(["clone", "--progress", "--", url]).arg(&checkout);
        job["state"] = json!("cloning"); save(&context, &job)?;
        let mut updated = Instant::now();
        run_git(command, canceled.clone(), Some(&context), |percent| {
            if updated.elapsed() > Duration::from_millis(250) { job["message"] = json!(format!("Git transfer: {percent}%")); let _ = save(&context, &job); updated = Instant::now(); }
        }).await?;
        drop(token);
        context.check()?;
        if canceled.load(Ordering::Relaxed) { return Err("Clone canceled".into()); }
        verify_remote(&checkout, url)?;
        job["checkoutRemoteKey"] = json!(crate::onboarding::discovery::key_for_remote(url));
        job["checkoutGitIdentity"] = json!(crate::onboarding::discovery::github_checkout_identity(&checkout)?);
        let incomplete = checkout_needs_setup(&checkout);
        move_checkout(&checkout, &destination)?;
        cloned = true;
        job["folderIdentity"] = json!(crate::indexer::folder_identity(&destination)?);
        {
            let _jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            if canceled.load(Ordering::Relaxed) { return Err("Clone canceled; the completed checkout was preserved".into()); }
            job["state"] = json!("connecting");
            job["message"] = json!("Clone complete; connecting this source"); save(&context, &job)?;
        }
        let connected = attach(&context, &job).await?;
        job["state"] = json!("connected");
        job["message"] = json!(if incomplete { "Connected. Review submodule or Git LFS setup before using this checkout." } else { "Cloned and connected" });
        Ok(connected)
    }.await;
    if context.check().is_ok() {
        let name = if cloned {
            "repository_clone_completed"
        } else if canceled.load(Ordering::Relaxed) {
            "repository_clone_cancelled"
        } else {
            "repository_clone_failed"
        };
        crate::host::get().record_usage(&context.user, &context.service, &[name], None);
    }
    settle(
        &context,
        &mut job,
        result,
        canceled.load(Ordering::Relaxed),
        completion,
    );
    JOBS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(job["id"].as_str().unwrap_or(""));
}

/// Saves how a clone ended and, once it is saved as connected, tells the app.
fn settle(
    context: &Context,
    job: &mut Value,
    result: Result<bool>,
    canceled: bool,
    completion: Option<Completion>,
) {
    let connected = result.as_ref().is_ok_and(|connected| *connected);
    if let Err(error) = result {
        job["state"] = json!(if canceled { "canceled" } else { "failed" });
        job["message"] = json!(error);
    }
    if save(context, job).is_ok() && connected {
        if let Some(completion) = completion {
            completion();
        }
    }
}

#[cfg(any(debug_assertions, test))]
pub(crate) async fn repository_command(
    action: String,
    input: Value,
    context: Context,
) -> Result<Value> {
    run_repository_command(action, input, context, None).await
}

pub(crate) async fn run_repository_command(
    action: String,
    input: Value,
    context: Context,
    completion: Option<Completion>,
) -> Result<Value> {
    context.check()?;
    if action == "capabilities" {
        let (instance, projects) = tokio::join!(
            sync::api_at(&context.user, &context.service, "GET", "/v2/instance", None),
            sync::api_at(
                &context.user,
                &context.service,
                "GET",
                "/v2/projects/capabilities",
                None
            )
        );
        context.check()?;
        return instance.map(|value| {
            let enabled = value["repositories"]["github"] == 1;
            json!({"enabled":enabled,"recovery":enabled && projects.is_ok_and(|value| value["sourceRepositoryRecovery"] == 1)})
        });
    }
    if action == "jobs" {
        return list(&context);
    }
    if action == "access-status" {
        return access::status(&context, input).await;
    }
    if matches!(
        action.as_str(),
        "verify-source-folder" | "repair-source-folder"
    ) {
        return recovery::folder_command(&context, &action, input).await;
    }
    if action == "review-source-folders" {
        return recovery::review_folders(&context.database()?, input);
    }
    if action == "connect-source-folder" {
        let project = input["projectId"].as_str().ok_or("Missing project")?;
        let path = input["path"].as_str().ok_or("Choose a folder")?;
        return sources::connect_sources_with_options(
            project.into(),
            vec![path.into()],
            input["sourceId"].as_str().map(str::to_owned),
            Some((&context.user, &context.service)),
            None,
            sources::FirstSync::AfterDelay,
            sources::FolderOptions {
                remember_github: input["rememberGitHub"] == true,
                separate_on_unavailable: input["separateOnUnavailable"] == true,
                allow_remote_mismatch: input["allowRemoteMismatch"] == true,
            },
        )
        .await
        .map(Value::Bool);
    }
    if action == "default-directory" {
        return Ok(json!(dirs::home_dir()
            .ok_or("Cannot locate your home folder")?
            .join("Orka")));
    }
    if action == "matching-source" {
        let project_id = input["projectId"].as_str().ok_or("Missing project")?;
        let repository = context
            .api("repository", json!({"repositoryId":input["repositoryId"]}))
            .await?;
        let _lock = projects::wait_for_lock_async(projects::FOREGROUND_LOCK_WAIT).await?;
        context.check()?;
        let project = crate::governance::project(&context.database()?, project_id)?;
        return matching_source(&project, &repository);
    }
    if action == "open-github" {
        let raw = input["url"].as_str().ok_or("Missing GitHub URL")?;
        let url = reqwest::Url::parse(raw).map_err(|_| "Invalid GitHub URL")?;
        if url.scheme() != "https"
            || url.host_str() != Some("github.com")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
        {
            return Err("Choose a GitHub.com URL".into());
        }
        tokio::task::spawn_blocking(move || crate::native::open_default(url.as_str()))
            .await
            .map_err(|_| "Cannot open GitHub in your browser")?
            .map_err(|_| "Cannot open GitHub in your browser")?;
        return Ok(json!({"ok":true}));
    }
    if action == "cancel-clone" || action == "retry-connect" {
        let id = Uuid::parse_str(input["id"].as_str().ok_or("Missing clone job")?)
            .map_err(|_| "Invalid clone job")?
            .to_string();
        let mut job = db::get(&context.database()?, &format!("repository-job:{id}"))?;
        if job["id"] != id {
            return Err("Clone job not found for this account and service".into());
        }
        if action == "cancel-clone" {
            let jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            let current = db::get(&context.database()?, &format!("repository-job:{id}"))?;
            if current["state"] == "connecting" {
                return Err(
                    "Clone finished and the source is connecting. Wait for it to finish.".into(),
                );
            }
            if let Some(cancel) = jobs.get(&id) {
                cancel.store(true, Ordering::Relaxed);
            }
            return Ok(json!({"ok":true}));
        }
        if active(&id) {
            return Err("This clone job is still running".into());
        }
        attach(&context, &job).await?;
        job["state"] = json!("connected");
        job["message"] = json!("Checkout connected");
        save(&context, &job)?;
        return Ok(job);
    }
    if action == "clone" {
        let project = Uuid::parse_str(input["projectId"].as_str().ok_or("Missing project")?)
            .map_err(|_| "Invalid project")?
            .to_string();
        let source_id = Uuid::parse_str(input["sourceId"].as_str().ok_or("Missing source")?)
            .map_err(|_| "Invalid source")?
            .to_string();
        let current = source(&context, &project, &source_id)?;
        if current["path"].is_string() {
            return Err(
                "This source is already connected. Disconnect it before cloning another checkout."
                    .into(),
            );
        }
        clone_url(
            current["repository"]["cloneUrl"]
                .as_str()
                .ok_or("Link a GitHub repository first")?,
        )?;
        let directory = input["directory"]
            .as_str()
            .ok_or("Choose a destination folder")?;
        let parent = PathBuf::from(directory);
        if !parent.is_absolute() {
            return Err("Choose an absolute destination folder".into());
        }
        fs::create_dir_all(&parent).map_err(|_| "Cannot create the workspace folder")?;
        let parent = fs::canonicalize(parent).map_err(|_| "Destination folder is unavailable")?;
        let folder = input["folderName"]
            .as_str()
            .ok_or("Enter a checkout folder name")?;
        if folder.is_empty()
            || folder.len() > 160
            || folder.starts_with('.')
            || !folder
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(
                "Use a folder name containing letters, numbers, dots, underscores or hyphens"
                    .into(),
            );
        }
        let destination = parent.join(folder);
        if destination.symlink_metadata().is_ok() {
            return Err(
                "Destination exists. Locate that checkout or choose another folder name.".into(),
            );
        }
        for job in list(&context)?.as_array().into_iter().flatten() {
            if job["destination"] == json!(destination) && active(job["id"].as_str().unwrap_or(""))
            {
                return Err("A clone is already using this destination".into());
            }
        }
        let id = Uuid::new_v4().to_string();
        let canceled = Arc::new(AtomicBool::new(false));
        let job = json!({"id":id,"projectId":project,"sourceId":source_id,"repositoryId":current["repository"]["id"],"bindingRevision":current["repository"]["revision"],"destination":destination,"state":"queued","message":"Preparing clone","createdAt":chrono::Utc::now().to_rfc3339()});
        {
            let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
            if jobs.len() >= 4 {
                return Err("Four repositories are cloning. Wait for one to finish before starting another.".into());
            }
            jobs.insert(id, canceled.clone());
        }
        if let Err(error) = save(&context, &job) {
            JOBS.lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(job["id"].as_str().unwrap_or(""));
            return Err(error);
        }
        tokio::spawn(clone_job(context, job.clone(), canceled, completion));
        return Ok(job);
    }
    if matches!(action.as_str(), "bind" | "unlink" | "add-source") {
        return change_link(&context, &action, input).await;
    }
    if ![
        "status",
        "begin",
        "poll",
        "cancel-authorization",
        "disconnect",
        "installations",
        "repositories",
        "access",
        "request-access",
        "requests",
        "review",
    ]
    .contains(&action.as_str())
    {
        return Err("Unknown repository operation".into());
    }
    let result = context.api(&action, input).await?;
    if action == "disconnect" || (action == "poll" && result["connected"] == true) {
        let _lock = projects::wait_for_lock_async(projects::FOREGROUND_LOCK_WAIT).await?;
        context.check()?;
        let db = context.database()?;
        let revision = db::get(&db, "repository-auth-revision")?
            .as_u64()
            .unwrap_or(0);
        db::set(&db, "repository-auth-revision", &json!(revision + 1))?;
    }
    Ok(result)
}

async fn change_link(context: &Context, action: &str, input: Value) -> Result<Value> {
    let project_id = input["projectId"].as_str().ok_or("Missing project")?;
    let _lock = projects::wait_for_lock_async(projects::FOREGROUND_LOCK_WAIT).await?;
    context.check()?;
    if action == "bind" {
        let source_id = input["sourceId"].as_str().ok_or("Missing source")?;
        if let Some(path) = source(context, project_id, source_id)?["path"].as_str() {
            let repository = context
                .api("repository", json!({"repositoryId":input["repositoryId"]}))
                .await?;
            verify_remote(
                Path::new(path),
                repository["cloneUrl"]
                    .as_str()
                    .ok_or("Invalid repository")?,
            )?;
        }
    }
    let receipt = context.api(action, input.clone()).await?;
    let saved = context
        .database()
        .and_then(|db| cache_link(&db, action, project_id, &input, &receipt));
    if let Err(error) = saved {
        eprintln!("repository link receipt could not be cached: {error}");
        if let Err(error) = refresh_catalog(context).await {
            eprintln!("repository catalog refresh deferred to sync: {error}");
        }
    }
    if context.check().is_ok() {
        let queued = context.database().and_then(|db| {
            crate::sync_queue::SyncQueue::request(
                &db,
                crate::sync_queue::WORKSPACE,
                crate::sync_queue::Priority::User,
                "repository link",
            )
        });
        if let Err(error) = queued {
            eprintln!("repository catalog refresh could not be queued: {error}");
        }
    }
    Ok(receipt)
}

fn cache_link(
    db: &rusqlite::Connection,
    action: &str,
    project_id: &str,
    input: &Value,
    receipt: &Value,
) -> Result<()> {
    let adding = action == "add-source";
    let source_id = if adding {
        &receipt["sourceId"]
    } else {
        &input["sourceId"]
    };
    let id = source_id
        .as_str()
        .ok_or("Missing source ID in repository link")?;
    Uuid::parse_str(id).map_err(|_| "Invalid source ID in repository link")?;
    let revision = receipt["revision"]
        .as_u64()
        .filter(|revision| *revision > 0)
        .ok_or("Missing repository link revision")?;
    let mut repository = receipt
        .get("repository")
        .cloned()
        .ok_or("Missing repository link")?;
    if action == "unlink" {
        if !repository.is_null() {
            return Err("Invalid repository unlink response".into());
        }
    } else {
        clone_url(repository["cloneUrl"].as_str().ok_or("Missing clone URL")?)?;
        if repository["id"] != input["repositoryId"] {
            return Err("Repository identity changed".into());
        }
        repository["revision"] = json!(revision);
    }
    let mut project = crate::governance::project(db, project_id)?;
    let sources = project["sources"]
        .as_array_mut()
        .ok_or("Project sources are unavailable")?;
    if let Some(source) = sources.iter_mut().find(|source| source["id"] == id) {
        if !source["removedAt"].is_null()
            || source["repositoryRevision"]
                .as_u64()
                .or_else(|| source["repository"]["revision"].as_u64())
                .is_some_and(|current| current >= revision)
        {
            return Ok(());
        }
        source["repository"] = repository;
        source["repositoryRevision"] = json!(revision);
    } else if adding {
        let name = repository["fullName"]
            .as_str()
            .and_then(|name| name.split_once('/'))
            .map(|(_, name)| name)
            .ok_or("Missing repository name")?;
        sources.push(json!({
            "id":id,"name":name,"repository":repository,"repositoryRevision":revision
        }));
    } else {
        return Err("Source no longer belongs to this project".into());
    }
    db::upsert(db, "projects", project_id, project_id, &project)
}

async fn refresh_catalog(context: &Context) -> Result<()> {
    let catalog = sync::api_at(
        &context.user,
        &context.service,
        "GET",
        crate::projects::CATALOG_PATH,
        None,
    )
    .await?;
    context.check()?;
    projects::merge_catalog(&context.database()?, &catalog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_clone_reports_its_connection_once_and_a_failure_never() {
        use std::sync::atomic::AtomicUsize;
        /// A completion and how often it ran.
        fn counted() -> (Arc<AtomicUsize>, Option<Completion>) {
            let calls = Arc::new(AtomicUsize::new(0));
            let counter = calls.clone();
            let completion: Completion = Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            });
            (calls, Some(completion))
        }
        let f = crate::tests::Fixture::new();
        let context = Context {
            user: db::get(&f.db, "user").unwrap().as_str().unwrap().to_owned(),
            service: "http://127.0.0.1:1".into(),
        };
        let saved = |job: &Value| {
            let key = format!("repository-job:{}", job["id"].as_str().unwrap());
            db::get(&context.database().unwrap(), &key).unwrap()["state"].clone()
        };

        let job = json!({"id":Uuid::new_v4(),"state":"queued"});
        let (calls, completion) = counted();
        let stopped = Arc::new(AtomicBool::new(false));
        tokio::runtime::Runtime::new().unwrap().block_on(clone_job(
            context.clone(),
            job.clone(),
            stopped,
            completion,
        ));
        assert_eq!(saved(&job), "failed");
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        for (result, canceled, state, reports) in [
            (Ok(true), false, "connected", 1),
            (Ok(false), false, "connected", 0),
            (Err("Git transfer failed".to_owned()), false, "failed", 0),
            (Err("Clone canceled".to_owned()), true, "canceled", 0),
        ] {
            let mut job = json!({"id":Uuid::new_v4(),"state":"connected"});
            let (calls, completion) = counted();
            settle(&context, &mut job, result, canceled, completion);
            assert_eq!(saved(&job), state);
            assert_eq!(calls.load(Ordering::SeqCst), reports, "{state}");
        }

        let unsaved = Context {
            user: "not-an-account".into(),
            service: context.service.clone(),
        };
        let (calls, completion) = counted();
        settle(
            &unsaved,
            &mut json!({"id":Uuid::new_v4()}),
            Ok(true),
            false,
            completion,
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn matching_connected_checkout_reuses_its_source_and_rejects_ambiguity() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("renamed-checkout");
        fs::create_dir(&root).unwrap();
        for args in [
            vec!["init", "--quiet"],
            vec!["remote", "add", "origin", "git@github.com:team/repo.git"],
        ] {
            assert!(std::process::Command::new("/usr/bin/git")
                .current_dir(&root)
                .args(args)
                .status()
                .unwrap()
                .success());
        }
        let source = json!({"id":"local-source","name":"renamed-checkout","path":root,"folderIdentity":crate::indexer::folder_identity(&root).unwrap()});
        let mut project = json!({"id":"project","sources":[source.clone()]});
        let repo = json!({"id":"123","cloneUrl":"https://github.com/team/repo.git"});
        assert_eq!(
            matching_source(&project, &repo).unwrap(),
            json!({"sourceId":"local-source"})
        );
        assert!(matching_source(
            &project,
            &json!({"id":"456","cloneUrl":"https://github.com/team/other.git"})
        )
        .unwrap()
        .is_null());
        project["sources"][0]["removedAt"] = json!("2026-11-13T00:00:00Z");
        assert!(matching_source(&project, &repo).unwrap().is_null());
        project["sources"] = json!([source.clone(), source]);
        assert!(matching_source(&project, &repo)
            .unwrap_err()
            .contains("Several connected folders"));
        project["sources"][0]["repository"] = json!({"id":"456"});
        assert_eq!(
            matching_source(&project, &repo).unwrap()["sourceId"],
            "local-source"
        );
        project["sources"][1]["folderIdentity"] = json!("replaced");
        assert!(matching_source(&project, &repo).unwrap().is_null());
        project["sources"][0]["repository"]["id"] = json!("123");
        project["sources"][0]["path"] = Value::Null;
        assert_eq!(
            matching_source(&project, &repo).unwrap()["sourceId"],
            "local-source"
        );
    }
    #[tokio::test]
    async fn cancellation_works_during_continuous_progress_and_after_stderr_closes() {
        for script in [
            "while :; do printf 'transfer 1%%\\n' >&2; done",
            "exec 2>/dev/null; exec /bin/sleep 30",
        ] {
            let canceled = Arc::new(AtomicBool::new(false));
            let flag = canceled.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                flag.store(true, Ordering::Relaxed);
            });
            let mut command = tokio::process::Command::new("/bin/sh");
            command
                .args(["-c", script])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let result = tokio::time::timeout(
                Duration::from_secs(2),
                run_git(command, canceled, None, |_| {}),
            )
            .await;
            assert!(result.unwrap().is_err());
        }
    }
    #[test]
    fn checkout_setup_detects_nested_lfs_attributes() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!checkout_needs_setup(temp.path()));
        fs::create_dir(temp.path().join("assets")).unwrap();
        fs::write(
            temp.path().join("assets/.gitattributes"),
            "*.bin filter=lfs diff=lfs merge=lfs -text\n",
        )
        .unwrap();
        assert!(checkout_needs_setup(temp.path()));
        fs::remove_file(temp.path().join("assets/.gitattributes")).unwrap();
        fs::write(temp.path().join(".gitmodules"), "[submodule fixture]\n").unwrap();
        assert!(checkout_needs_setup(temp.path()));
    }
    #[test]
    fn clone_urls_reject_credentials_protocols_and_option_injection() {
        for url in [
            "https://github.com/team/repo.git",
            "https://github.com/team/my-repo.git",
        ] {
            assert!(clone_url(url).is_ok());
        }
        for url in [
            "file:///tmp/repo",
            "https://user:secret@github.com/team/repo.git",
            "https://github.com.evil.test/a/b.git",
            "https://github.com/a/b.git?x=1",
            "ext::sh x",
            "--upload-pack=sh",
            "https://github.com/a/../b.git",
        ] {
            assert!(clone_url(url).is_err(), "{url}");
        }
    }
    #[test]
    fn final_move_never_replaces_existing_checkout() {
        let temp = tempfile::tempdir().unwrap();
        let from = temp.path().join("staging");
        let to = temp.path().join("checkout");
        fs::create_dir(&from).unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(to.join("keep"), "user work").unwrap();
        assert!(move_checkout(&from, &to).is_err());
        assert_eq!(fs::read_to_string(to.join("keep")).unwrap(), "user work");
    }
    #[tokio::test]
    async fn real_git_clone_transfers_fixture_files_and_honors_cancellation() {
        let temp = tempfile::tempdir().unwrap();
        let origin = temp.path().join("origin");
        let checkout = temp.path().join("checkout");
        let git = |args: &[&str]| {
            let output = std::process::Command::new("/usr/bin/git")
                .env_clear()
                .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
                .env("LC_ALL", "C")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args(args)
                .current_dir(temp.path())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "origin"]);
        fs::write(origin.join("README.md"), "Repository fixture\n").unwrap();
        git(&["-C", "origin", "add", "."]);
        git(&[
            "-C",
            "origin",
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-m",
            "fixture",
        ]);
        let mut command = git_command();
        command
            .args([
                "-c",
                "protocol.file.allow=always",
                "clone",
                "--progress",
                "--",
            ])
            .arg(&origin)
            .arg(&checkout);
        run_git(command, Arc::new(AtomicBool::new(false)), None, |_| {})
            .await
            .unwrap();
        assert_eq!(
            fs::read_to_string(checkout.join("README.md")).unwrap(),
            "Repository fixture\n"
        );
        let mut command = git_command();
        command
            .args(["-c", "protocol.file.allow=always", "clone", "--"])
            .arg(&origin)
            .arg(temp.path().join("canceled"));
        assert!(
            run_git(command, Arc::new(AtomicBool::new(true)), None, |_| {})
                .await
                .is_err()
        );
    }
}
