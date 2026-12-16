//! Run the optional native sync companion in an app-less linked checkout.

use super::{
    current_checkout, daemon::checkout_matches, only_me, projects, pull, sync, Output, Signed,
};
use crate::{
    apply, config, desktop,
    error::{Error, Result},
    hook_context, paths,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use uuid::Uuid;

const CONTRACT: u64 = 1;

pub(super) struct Companion {
    binary: PathBuf,
    prompt_context: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PromptContext {
    project_id: String,
    source_id: Option<String>,
    resources: Vec<Value>,
    texts: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PromptAccess {
    status: u16,
    project_id: String,
    kind: String,
}

pub(super) fn run(
    options: &sync::SyncOptions,
    wait: Option<u16>,
    json_mode: bool,
) -> Result<Output> {
    desktop::refuse_writes()?;
    let root = current_checkout()?;
    let link = pull::need_link(&root)?;
    if options
        .project
        .as_ref()
        .is_some_and(|target| target != &link.project_id)
    {
        return Err(Error::failed(
            "This checkout is linked to a different project.",
        ));
    }
    let mut signed = Signed::load(Some(&link.server))?;
    sync::scope(&mut signed, options)?;
    run_link(
        &link,
        &mut signed,
        options.publish,
        wait.unwrap_or(300),
        !json_mode,
        false,
        || Ok(()),
    )
}

pub(super) fn run_link(
    link: &config::Link,
    signed: &mut Signed,
    publish: bool,
    wait: u16,
    review: bool,
    require_owner: bool,
    before_apply: impl FnOnce() -> Result<()>,
) -> Result<Output> {
    desktop::refuse_writes()?;
    let root = Path::new(&link.root);
    let account = signed
        .account()?
        .ok_or("The saved sign-in did not identify an account.")?;
    let credential = signed
        .saved_session()
        .and_then(|session| session.credential_id.as_deref())
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or("The standalone engine needs a saved thencee sign-in. Sign in with a new ticket.")?;
    pull::check_link(link, signed, &account)?;
    sync::check_project_grant(signed, &account, &link.project_id)?;

    let companion = verify_companion()?;
    if review {
        only_me::review_before_full_sync(&signed.api, &signed.grant, false)?;
    }
    let device = signed.device()?;
    let record = apply::record_folder(root)?;
    if std::fs::symlink_metadata(&record).is_ok_and(|metadata| !metadata.is_dir()) {
        return Err(Error::failed(
            "The standalone engine needs a local Git checkout record.",
        ));
    }
    let _lock = apply::hold_for_engine(root)?;
    desktop::refuse_writes()?;
    sync::check_project_grant(signed, &account, &link.project_id)?;
    let catalog = projects(&signed.api)?;
    let project = catalog
        .iter()
        .find(|project| project["id"] == link.project_id)
        .ok_or("The linked project is unavailable to this sign-in.")?;
    if config::link_for(root)?.as_ref() != Some(link) || !checkout_matches(link, root, project) {
        return Err(Error::failed(
            "This checkout no longer matches its link. Run thencee link again.",
        ));
    }
    before_apply()?;
    let binding = link
        .checkout_binding
        .as_ref()
        .ok_or("Link this checkout again first.")?;
    let connection = signed.grant["connectionId"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or("The service did not confirm an assistant connection for this sign-in.")?;
    let owner = owner_scope(link, &account, binding);
    let launch = claim(root, &owner, connection, require_owner)?;
    let registered = if companion.prompt_context {
        hook_context::registered_authorization(root, link, &account)
    } else {
        Ok(None)
    };
    let mut hook_error = registered.is_err();
    let authorization = registered.unwrap_or_default();
    let hook_session = signed
        .saved_session()
        .filter(|_| authorization.is_some())
        .cloned();
    let mut request = owner;
    request["connection"] = json!(connection.to_string());
    request["launch"] = json!(launch.id.to_string());
    request["checkout"] = json!(root);
    request["credential"] = json!(credential.to_string());
    request["device"] = json!(device);
    request["bearer"] = json!(signed.credential.secret.expose());
    request["publish"] = json!(publish);
    request["wait"] = json!(wait);
    if authorization.is_some() {
        request["promptContext"] = json!(true);
    }

    let mut child = sanitized_command(&companion.binary)
        .arg("--thencee-engine")
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::failed("Couldn't start the standalone thencee engine."))?;
    let write = serde_json::to_writer(child.stdin.take().expect("piped stdin"), &request);
    let output = child
        .wait_with_output()
        .map_err(|_| Error::failed("Couldn't read the standalone thencee engine result."))?;
    write.map_err(|_| Error::failed("Couldn't send the standalone thencee engine request."))?;
    let mut body: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| Error::failed("The standalone thencee engine returned an invalid result."))?;
    let context = body
        .as_object_mut()
        .and_then(|data| data.remove("promptContext"));
    let evidence = body
        .as_object_mut()
        .and_then(|data| data.remove("promptAccess"));
    if let (Some(authorization), Some(session)) = (authorization.as_ref(), hook_session.as_ref()) {
        let refusal = prompt_denial(evidence, session, &link.project_id);
        if let Some((project, reply)) = &refusal {
            hook_error = hook_context::observe(session, *project, reply).is_err();
        }
        let live = sync::check_project_grant(signed, &account, &link.project_id);
        if refusal.is_none() && live.is_ok() {
            if let Some(context) = context.filter(|_| output.status.success()) {
                hook_error =
                    refresh_prompt(link, root, &account, project, authorization, context).is_err();
            }
        }
    }
    body["mode"] = json!("standalone-engine");
    if !output.status.success() || body["ok"] != true {
        let detail = body["error"]
            .as_str()
            .filter(|detail| !crate::error::may_hold_secret(detail));
        let detail =
            detail.unwrap_or("The standalone thencee engine could not finish this project.");
        let error = Error::failed(detail);
        return Ok(Output::new(format!("{detail}\n"), body).failing(error));
    }
    let row = &body["projects"][0];
    if row["id"] != link.project_id {
        return Err(Error::failed(
            "The standalone thencee engine returned a different project.",
        ));
    }
    let mut summary = format!("{} pulled, {} pushed.\n", row["pulled"], row["pushed"]);
    summary.push_str(&sync::held_back(row));
    if let Some(capture) = body["onlyMeCaptureError"].as_str() {
        summary.push_str(capture);
        summary.push('\n');
    }
    if hook_error {
        summary.push_str("Couldn't refresh local prompt context.\n");
    }
    Ok(Output::new(summary, body))
}

fn refresh_prompt(
    link: &config::Link,
    root: &Path,
    account: &str,
    project: &Value,
    authorization: &hook_context::Authorization,
    context: Value,
) -> Result<()> {
    let context: PromptContext =
        serde_json::from_value(context).map_err(|_| "Invalid native prompt context")?;
    let source = json!(context.source_id);
    if context.project_id != link.project_id
        || context.source_id != link.source_id
        || !context.resources.iter().all(|resource| {
            resource["projectId"] == context.project_id && resource["sourceId"] == source
        })
        || config::link_for(root)?.as_ref() != Some(link)
        || !checkout_matches(link, root, project)
    {
        return Err(Error::failed(
            "The prompt context no longer matches this checkout.",
        ));
    }
    hook_context::refresh(
        root,
        link,
        account,
        &context.resources,
        &BTreeSet::new(),
        &context.texts,
        Some(authorization),
    )
}

fn prompt_denial<'project>(
    evidence: Option<Value>,
    session: &config::Session,
    project: &'project str,
) -> Option<(Option<&'project str>, crate::api::Reply)> {
    let evidence: PromptAccess = serde_json::from_value(evidence?).ok()?;
    if evidence.project_id != project {
        return None;
    }
    let (scope, body) = match (evidence.status, evidence.kind.as_str()) {
        (403, "feed") => (Some(project), json!({"code":"not_granted"})),
        (403, "login") => (None, json!({"code":"cli_login_unavailable"})),
        (401, "credential") => (None, Value::Null),
        (200, "projectGrant" | "memoryGrant") => {
            let mut grant = session.grant.clone();
            if evidence.kind == "memoryGrant" {
                grant["kinds"] = json!([]);
            } else {
                grant["projectIds"]
                    .as_array_mut()?
                    .retain(|id| id != project);
            }
            (
                None,
                json!({"accountId":session.account_id,"credentialId":session.credential_id,"grant":grant}),
            )
        }
        _ => return None,
    };
    Some((
        scope,
        crate::api::Reply {
            status: evidence.status,
            body,
            content_type: String::new(),
        },
    ))
}

pub(super) fn verify_companion() -> Result<Companion> {
    check_companion(companion()?)
}

pub(super) fn check_companion(binary: PathBuf) -> Result<Companion> {
    let output = sanitized_command(&binary)
        .arg("--thencee-engine-version")
        .output()
        .map_err(|error| Error::failed(format!("Can't start the thencee engine: {error}")))?;
    // The dynamic loader explains a missing library or an older glibc on stderr.
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(Error::failed(if reason.is_empty() {
            format!(
                "The thencee engine can't run on this system ({}).",
                output.status
            )
        } else {
            format!("The thencee engine can't run on this system:\n{reason}")
        }));
    }
    let version = serde_json::from_slice::<Value>(&output.stdout).ok();
    if !version
        .as_ref()
        .is_some_and(|value| value["standaloneSync"] == CONTRACT && value["checkoutLease"] == 1)
    {
        return Err(Error::failed(
            "This thencee engine has an incompatible version.",
        ));
    }

    Ok(Companion {
        binary,
        prompt_context: version
            .as_ref()
            .is_some_and(|value| value["promptContext"] == 1),
    })
}

struct Launch {
    marker: PathBuf,
    id: Uuid,
    path: PathBuf,
    lock: Option<std::fs::File>,
}

impl Drop for Launch {
    fn drop(&mut self) {
        if paths::read_json::<Value>(&self.marker).is_ok_and(|state| {
            state.is_some_and(|state| {
                state["pending"] == true && state["launch"] == self.id.to_string()
            })
        }) {
            let _ = paths::remove_file(&self.marker);
        }
        drop(self.lock.take());
        let _ = paths::remove_file(&self.path);
    }
}

fn owner_scope(link: &config::Link, account: &str, binding: &config::CheckoutBinding) -> Value {
    json!({"account":account,"origin":link.server,"project":link.project_id,"source":link.source_id,
        "binding":binding.fingerprint,"primaryRemote":binding.primary_remote})
}

fn matching_owner(previous: &Value, proposed: &Value) -> bool {
    proposed
        .as_object()
        .is_some_and(|fields| fields.iter().all(|(key, value)| previous[key] == *value))
}

fn changed_link() -> Error {
    Error::failed("The standalone engine already owns this checkout. Link a fresh checkout to use a different account, service, project, or repository.")
}

/// A confirmed engine checkout keeps its original project and Git identity.
/// The same link can be refreshed after a credential or connection changes.
pub(super) fn guard_relink(root: &Path, link: &config::Link, locked: bool) -> Result<bool> {
    let path = owner_file(root)?;
    let Some(previous) = paths::read_json::<Value>(&path)? else {
        return Ok(false);
    };
    if !locked {
        return Err(Error::failed(
            "Relinking an engine checkout needs file locking.",
        ));
    }
    if previous["pending"] == true {
        paths::remove_file(&path)?;
        return Ok(false);
    }
    let proposed = link
        .account_id
        .as_deref()
        .zip(link.checkout_binding.as_ref())
        .map(|(account, binding)| owner_scope(link, account, binding));
    if !proposed
        .as_ref()
        .is_some_and(|scope| matching_owner(&previous, scope))
    {
        return Err(changed_link());
    }
    Ok(true)
}

fn claim(root: &Path, owner: &Value, connection: Uuid, require_owner: bool) -> Result<Launch> {
    let marker = owner_file(root)?;
    let previous: Option<Value> = paths::read_json(&marker)?;
    let already_owned = previous
        .as_ref()
        .is_some_and(|previous| previous["pending"] == false);
    if require_owner && !already_owned {
        return Err(Error::failed(
            "Run thencee sync --engine in this checkout to enable its full sync.",
        ));
    }
    if already_owned
        && previous
            .as_ref()
            .is_some_and(|previous| !matching_owner(previous, owner))
    {
        return Err(changed_link());
    }
    if !already_owned && apply::load(root)?.is_some() {
        return Err(Error::failed("Use a fresh linked checkout for the standalone engine. This checkout has a lightweight pull record."));
    }
    let id = Uuid::new_v4();
    let path = marker.with_file_name(format!("engine-launch-{id}.lock"));
    let lock = std::fs::OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&path)
        .map_err(|error| error.to_string())?;
    if lock.try_lock().is_err() {
        drop(lock);
        let _ = paths::remove_file(&path);
        return Err("Couldn't lock the standalone engine launch.".into());
    }
    let launch = Launch {
        marker,
        id,
        path,
        lock: Some(lock),
    };
    let mut state = owner.clone();
    state["connection"] = json!(connection.to_string());
    state["launch"] = json!(launch.id.to_string());
    state["pending"] = json!(!already_owned);
    paths::write_json(&launch.marker, &state)?;
    Ok(launch)
}

fn owner_file(root: &Path) -> Result<PathBuf> {
    Ok(apply::record_folder(root)?.join("engine.json"))
}

pub(super) fn check_basic_owner(root: &Path) -> Result<()> {
    if has_claim(root)? {
        return Err(Error::failed(
            "The standalone engine manages this checkout. Run thencee sync --engine.",
        ));
    }
    Ok(())
}

pub(super) fn is_managed(root: &Path) -> Result<bool> {
    Ok(paths::read_json::<Value>(&owner_file(root)?)?
        .is_some_and(|owner| owner["pending"] == false))
}

pub(super) fn has_claim(root: &Path) -> Result<bool> {
    Ok(owner_file(root)?.exists())
}

fn companion() -> Result<PathBuf> {
    let current = std::env::current_exe()
        .and_then(|path| paths::canonical(&path))
        .map_err(|_| Error::failed("Can't find the thencee executable."))?;
    let binary = current.with_file_name(if cfg!(windows) {
        "thencee-engine.exe"
    } else {
        "thencee-engine"
    });
    if paths::canonical(&binary).is_ok_and(|path| path == binary && path.is_file()) {
        return Ok(binary);
    }
    Err(Error::failed(
        "Install the optional thencee engine package for this platform.",
    ))
}

fn sanitized_command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env_remove("THENCEE_TOKEN")
        .env_remove("THENCEE_SERVER")
        .env_remove("ORKA_TEST_HOME");
    command
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn an_engine_that_cannot_start_shows_why() {
        let folder = tempfile::tempdir().unwrap();
        let engine = |name: &str, script: &str| {
            let path = folder.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            path
        };
        let start = |path: &Path| {
            for _ in 0..20 {
                match check_companion(path.to_path_buf()) {
                    Err(error) if error.message.contains("Text file busy") => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    result => return result,
                }
            }
            check_companion(path.to_path_buf())
        };
        let failure = |path: std::path::PathBuf| start(&path).err().unwrap().message;
        let loader = "thencee-engine: error while loading shared libraries: libgdk-3.so.0: cannot open shared object file: No such file or directory";
        assert_eq!(
            failure(engine(
                "missing-library",
                &format!("echo '{loader}' >&2\nexit 127")
            )),
            format!("The thencee engine can't run on this system:\n{loader}")
        );
        assert_eq!(
            failure(engine("silent", "exit 1")),
            "The thencee engine can't run on this system (exit status: 1)."
        );
        let unreadable = engine("unreadable", "exit 0");
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(failure(unreadable).starts_with("Can't start the thencee engine: "));
        assert_eq!(
            failure(engine(
                "older",
                r#"echo '{"standaloneSync":2,"checkoutLease":1}'"#
            )),
            "This thencee engine has an incompatible version."
        );
        let current = engine(
            "current",
            r#"echo '{"standaloneSync":1,"checkoutLease":1,"promptContext":1}'"#,
        );
        assert!(start(&current).unwrap().prompt_context);
    }
}
