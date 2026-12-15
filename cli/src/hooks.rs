//! Install one local provider hook and run its offline prompt entry point.

use crate::{
    config, desktop,
    error::{Error, Result},
    files, git,
    hook_context::{self, Scope},
    paths,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

pub(crate) const RUN_FLAG: &str = "--thencee-prompt-hook";
const EVENT: &str = "UserPromptSubmit";
const CONFIG_BYTES: u64 = 1_048_576;
const INPUT_BYTES: u64 = 262_144;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Claude,
    Codex,
}

impl Provider {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    fn config(self) -> &'static str {
        match self {
            Self::Claude => ".claude/settings.local.json",
            Self::Codex => ".codex/hooks.json",
        }
    }
}

/// The private record remembers exact managed commands across an interrupted
/// install or a binary upgrade. Other tool entries never become ours.
#[derive(Deserialize, Serialize)]
struct Registration {
    id: String,
    scope: Scope,
    executable: PathBuf,
    commands: Vec<String>,
    created_file: bool,
}

fn registration(base: &Path, provider: Provider) -> Result<Option<Registration>> {
    hook_context::read(&record(base, provider), CONFIG_BYTES)
}

fn record(base: &Path, provider: Provider) -> PathBuf {
    base.join(format!("{}.json", provider.name()))
}

fn read_config(bytes: Option<&[u8]>) -> Result<Value> {
    let config: Value = bytes
        .map(serde_json::from_slice)
        .transpose()
        .map_err(|_| Error::failed("The provider's local hook file contains invalid JSON."))?
        .unwrap_or_else(|| json!({}));
    if !config.is_object()
        || (!config["hooks"].is_null() && !config["hooks"].is_object())
        || (!config["hooks"][EVENT].is_null() && !config["hooks"][EVENT].is_array())
    {
        return Err(Error::failed(
            "The provider's local prompt hooks have an unsupported configuration.",
        ));
    }
    Ok(config)
}

fn command_hooks(config: &Value) -> impl Iterator<Item = &str> {
    config["hooks"][EVENT]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter(|hook| hook["type"] == "command")
        .filter_map(|hook| hook["command"].as_str())
}

fn strip_ours(config: &mut Value, commands: &[String]) -> bool {
    let Some(events) = config.get_mut("hooks").and_then(Value::as_object_mut) else {
        return false;
    };
    let Some(groups) = events.get_mut(EVENT).and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    groups.retain_mut(|group| {
        let only_hooks = group.as_object().is_some_and(|fields| fields.len() == 1);
        let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
            return true;
        };
        let before = hooks.len();
        hooks.retain(|hook| {
            hook["type"] != "command" || !commands.iter().any(|command| hook["command"] == *command)
        });
        let removed = before != hooks.len();
        changed |= removed;
        !(removed && hooks.is_empty() && only_hooks)
    });
    if changed && groups.is_empty() {
        events.remove(EVENT);
        if events.is_empty() {
            config
                .as_object_mut()
                .expect("validated config")
                .remove("hooks");
        }
    }
    changed
}

fn add(config: &mut Value, command: &str) {
    if config["hooks"].is_null() {
        config["hooks"] = json!({});
    }
    if config["hooks"][EVENT].is_null() {
        config["hooks"][EVENT] = json!([]);
    }
    config["hooks"][EVENT]
        .as_array_mut()
        .expect("validated hook groups")
        .push(json!({"hooks":[{"type":"command","command":command,"timeout":3}]}));
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn command(executable: &Path, root: &Path, provider: Provider, id: &str) -> Result<String> {
    let executable = executable
        .to_str()
        .ok_or("The thencee executable path is not UTF-8.")?;
    let root = root.to_str().ok_or("The checkout path is not UTF-8.")?;
    Ok(format!(
        "{} {RUN_FLAG} {} {id} {}",
        quote(executable),
        provider.name(),
        quote(root)
    ))
}

fn existing(root: &Path, provider: Provider) -> Result<Option<Vec<u8>>> {
    let path = root.join(provider.config());
    let parent = path.parent().ok_or("Missing provider folder")?;
    match fs::symlink_metadata(parent) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string().into()),
    }
    files::check_existing_directory(root, parent)?;
    hook_context::read_bytes(&path, CONFIG_BYTES)
}

fn write_config(
    root: &Path,
    provider: Provider,
    previous: Option<&[u8]>,
    config: &Value,
) -> Result<()> {
    let path = root.join(provider.config());
    let parent = path.parent().ok_or("Missing provider folder")?;
    files::check_existing_directory(root, parent)?;
    let mut bytes = serde_json::to_vec_pretty(config).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    let wrote = match previous {
        None => files::create(&path, &bytes)?,
        Some(previous) => files::replace_if(&path, &bytes, &|| {
            Ok(existing(root, provider)?.as_deref() == Some(previous))
        })?,
    };
    if !wrote {
        return Err(Error::failed(
            "The provider's local hook file changed. Try the command again.",
        ));
    }
    Ok(())
}

fn protect(root: &Path, provider: Provider) -> Result<()> {
    let file = provider.config();
    if git::tracked(root, &BTreeSet::from([file.to_owned()]))?.contains(file) {
        return Err(Error::failed(format!(
            "{file} is tracked by Git. Use a local provider hook file."
        )));
    }
    Ok(())
}

pub(crate) fn hold(base: &Path) -> Result<crate::exclude::Lock> {
    paths::private_dir(base)?;
    crate::exclude::Lock::on(
        &base.join("install.lock"),
        crate::exclude::WAIT,
        false,
        "Another thencee command is updating this checkout's prompt hooks",
    )?
    .ok_or_else(|| {
        Error::failed("The prompt hook record needs a file system that supports locking.")
    })
}

pub(crate) fn install(root: &Path, link: &config::Link, provider: Provider) -> Result<bool> {
    if cfg!(windows) {
        return Err(Error::failed(
            "thencee prompt hook installation supports macOS and Linux.",
        ));
    }
    let (scope, _) = Scope::current(link)?.ok_or_else(|| {
        Error::failed("Sign in with a stored account that can read memory in the linked project.")
    })?;
    let base = hook_context::checkout_state(root)?;
    let _lock = hold(&base)?;
    protect(root, provider)?;
    let previous = existing(root, provider)?;
    let config = read_config(previous.as_deref())?;
    if command_hooks(&config).any(|command| {
        ["--orka-hook", "--workspace-hook"]
            .iter()
            .any(|flag| command.ends_with(&format!(" {flag} {}", provider.name())))
    }) {
        return Err(Error::failed(
            "Orka already manages the prompt hook in this checkout.",
        ));
    }
    // The hook runs the pinned copy, which stays where it is when npm moves
    // or removes the copy it ran.
    let executable = crate::pin::ensure()?.binary;

    let earlier = registration(&base, provider)?;
    let id = earlier
        .as_ref()
        .map_or_else(|| Uuid::new_v4().to_string(), |old| old.id.clone());
    let command = command(&executable, root, provider, &id)?;
    if let Some(old) = &earlier {
        if old.scope == scope
            && old.executable == executable
            && command_hooks(&config)
                .filter(|&existing| existing == command)
                .count()
                == 1
            && command_hooks(&config)
                .filter(|existing| old.commands.iter().any(|own| own == existing))
                .count()
                == 1
        {
            crate::exclude::protect_prompt_hook(root, provider.config(), true)?;
            return Ok(false);
        }
    }
    let hook = Hook {
        id,
        scope,
        executable,
        command,
    };
    put(
        root,
        &base,
        provider,
        earlier.as_ref(),
        hook,
        previous.as_deref(),
        config,
    )?;
    Ok(true)
}

/// A thencee hook for one checkout and provider.
struct Hook {
    id: String,
    scope: Scope,
    executable: PathBuf,
    command: String,
}

/// Puts `hook` in the provider's file in place of the one `earlier` records.
fn put(
    root: &Path,
    base: &Path,
    provider: Provider,
    earlier: Option<&Registration>,
    hook: Hook,
    previous: Option<&[u8]>,
    mut config: Value,
) -> Result<()> {
    let mut owned = Vec::new();
    if let Some(old) = earlier {
        owned.extend(
            old.commands
                .iter()
                .filter(|command| {
                    command_hooks(&config).any(|existing| command.as_str() == existing)
                })
                .cloned(),
        );
        strip_ours(&mut config, &old.commands);
    }
    if !owned.contains(&hook.command) {
        owned.push(hook.command.clone());
    }
    add(&mut config, &hook.command);
    let path = root.join(provider.config());
    files::safe_directory(root, path.parent().ok_or("Missing provider folder")?)?;
    crate::exclude::protect_prompt_hook(root, provider.config(), true)?;

    // Record the old and new command before changing the provider file so a
    // retry after any interruption can still identify exactly what it owns.
    // The record names the new executable only once the provider file runs
    // it: until then the hook still runs the old one, and answers as it.
    let mut registration = Registration {
        id: hook.id,
        scope: hook.scope,
        executable: earlier.map_or_else(|| hook.executable.clone(), |old| old.executable.clone()),
        commands: owned,
        created_file: earlier.map_or(previous.is_none(), |old| old.created_file),
    };
    let recorded = paths::write_json(&record(base, provider), &registration);
    if recorded.is_err() && previous.is_none() {
        let _ = crate::exclude::protect_prompt_hook(root, provider.config(), false);
    }
    recorded?;
    write_config(root, provider, previous, &config)?;
    if registration.executable != hook.executable {
        registration.executable = hook.executable;
        paths::write_json(&record(base, provider), &registration)?;
    }
    Ok(())
}

/// Every recorded prompt hook: the folder that holds its record, its
/// provider and the record.
fn registrations() -> Result<Vec<(PathBuf, Provider, Registration)>> {
    let folder = paths::state_root()?.join("prompt-hooks");
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(Error::failed(format!(
                "Can't read {}: {}",
                paths::display(&folder),
                paths::said(&error)
            )))
        }
    };
    let mut found = Vec::new();
    for base in entries.flatten().map(|entry| entry.path()) {
        for provider in [Provider::Claude, Provider::Codex] {
            if let Ok(Some(registration)) = registration(&base, provider) {
                found.push((base.clone(), provider, registration));
            }
        }
    }
    Ok(found)
}

/// The checkouts whose prompt hooks run `executable`, as their provider
/// files say. A checkout that is gone runs none. A hook whose provider file
/// thencee can't read counts when its record lists the command.
pub(crate) fn running(executable: &Path) -> Result<Vec<(PathBuf, Provider)>> {
    Ok(registrations()?
        .into_iter()
        .filter_map(|(_, provider, registration)| {
            let root = PathBuf::from(registration.scope.root());
            let command = command(executable, &root, provider, &registration.id).ok()?;
            let runs = match existing(&root, provider)
                .and_then(|previous| read_config(previous.as_deref()))
            {
                Ok(config) => command_hooks(&config).any(|existing| existing == command),
                Err(_) => registration.commands.contains(&command),
            };
            runs.then_some((root, provider))
        })
        .collect())
}

/// A prompt hook that `retarget` moved, or couldn't, with why.
pub(crate) struct Moved {
    pub root: PathBuf,
    pub provider: Provider,
    pub error: Option<String>,
}

/// Points each prompt hook that runs another thencee, such as one an earlier
/// thencee installed from npm's copy, at `executable`, the pinned copy. Each
/// keeps its ID and scope. What the provider's file runs decides, so a move
/// cut short is finished, and a hook removed from the file stays removed.
pub(crate) fn retarget(executable: &Path) -> Result<Vec<Moved>> {
    let mut moved = Vec::new();
    for (base, provider, registration) in registrations()? {
        let root = PathBuf::from(registration.scope.root());
        match move_hook(&base, &root, provider, executable) {
            Ok(false) => {}
            Ok(true) => moved.push(Moved {
                root,
                provider,
                error: None,
            }),
            Err(error) => moved.push(Moved {
                root,
                provider,
                error: Some(error.message),
            }),
        }
    }
    Ok(moved)
}

fn move_hook(base: &Path, root: &Path, provider: Provider, executable: &Path) -> Result<bool> {
    // A hook runs only in its checkout while that is a Git checkout whose Git
    // folder is there, so one whose checkout is gone or isn't never runs.
    if !root.is_dir()
        || git::checkout_root(root, git::canonical_home().as_deref())?.as_deref() != Some(root)
        || !git::git_dir(root).is_some_and(|directory| directory.is_dir())
    {
        return Ok(false);
    }
    if hook_context::checkout_state(root)? != base {
        return Err(Error::failed(
            "The prompt hook's record doesn't match its checkout.",
        ));
    }
    let _lock = hold(base)?;
    let Some(earlier) = registration(base, provider)? else {
        return Ok(false);
    };
    // thencee can't change a provider file it can't read, nor tell what it
    // runs.
    let Ok(previous) = existing(root, provider) else {
        return Ok(false);
    };
    let Ok(config) = read_config(previous.as_deref()) else {
        return Ok(false);
    };
    let target = command(executable, root, provider, &earlier.id)?;
    let runs: Vec<&str> = command_hooks(&config)
        .filter(|existing| earlier.commands.iter().any(|own| own == existing))
        .collect();
    // Removed from the provider's file, or running the pinned copy already
    // with a record that says so.
    if runs.is_empty() || (runs == [target.as_str()] && earlier.executable == executable) {
        return Ok(false);
    }
    protect(root, provider)?;
    let hook = Hook {
        command: target,
        id: earlier.id.clone(),
        scope: earlier.scope.clone(),
        executable: executable.to_owned(),
    };
    put(
        root,
        base,
        provider,
        Some(&earlier),
        hook,
        previous.as_deref(),
        config,
    )?;
    Ok(true)
}

pub(crate) fn remove(root: &Path, provider: Provider) -> Result<bool> {
    let base = hook_context::checkout_state(root)?;
    if !base.is_dir() {
        return Ok(false);
    }
    let _lock = hold(&base)?;
    let Some(owned) = registration(&base, provider)? else {
        return Ok(false);
    };
    let previous = existing(root, provider)?;
    let mut config = read_config(previous.as_deref())?;
    if strip_ours(&mut config, &owned.commands) {
        protect(root, provider)?;
        if owned.created_file && config.as_object().is_some_and(|fields| fields.is_empty()) {
            if existing(root, provider)? != previous {
                return Err(Error::failed(
                    "The provider's local hook file changed. Try the command again.",
                ));
            }
            paths::remove_file(&root.join(provider.config()))?;
        } else {
            write_config(root, provider, previous.as_deref(), &config)?;
        }
    }
    crate::exclude::protect_prompt_hook(root, provider.config(), false)?;
    paths::remove_file(&record(&base, provider))?;
    paths::remove_file(&base.join(format!("{}-delivery.json", provider.name())))?;
    if !record(&base, Provider::Claude).exists() && !record(&base, Provider::Codex).exists() {
        paths::remove_file(&base.join("context.json"))?;
    }
    Ok(true)
}

pub(crate) fn installed_for(root: &Path, scope: &Scope) -> Result<bool> {
    let base = hook_context::checkout_state(root)?;
    for provider in [Provider::Claude, Provider::Codex] {
        if registration(&base, provider)?
            .is_some_and(|entry| scope.matches_registration(&entry.scope))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A failed or irrelevant hook returns empty JSON and leaves the prompt alone.
pub(crate) fn run(words: &[OsString]) {
    let output = response(words).unwrap_or_else(|| json!({}));
    let _ = writeln!(io::stdout().lock(), "{output}");
}

fn response(words: &[OsString]) -> Option<Value> {
    let [provider, install, root] = words else {
        return None;
    };
    let provider = Provider::parse(provider.to_str()?)?;
    let install = Uuid::parse_str(install.to_str()?).ok()?;
    let root = PathBuf::from(root);
    let stdin = io::stdin();
    if desktop::installed().is_some() || stdin.is_terminal() {
        return None;
    }
    let base = hook_context::checkout_state(&root).ok()?;

    let mut bytes = Vec::new();
    stdin
        .lock()
        .take(INPUT_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > INPUT_BYTES {
        return None;
    }
    let input: Value = serde_json::from_slice(&bytes).ok()?;
    if input["hook_event_name"] != EVENT {
        return None;
    }
    let cwd = paths::canonical(Path::new(input["cwd"].as_str()?)).ok()?;
    let home = git::canonical_home();
    if git::checkout_root(&cwd, home.as_deref()).ok()?? != root
        || git::checkout_root(&std::env::current_dir().ok()?, home.as_deref()).ok()?? != root
    {
        return None;
    }
    let _lock = crate::exclude::Lock::on(
        &base.join("install.lock"),
        Duration::ZERO,
        false,
        "Another thencee command is updating prompt context",
    )
    .ok()??;
    let installed = registration(&base, provider).ok()??;
    let executable = std::env::current_exe().ok()?;
    if Uuid::parse_str(&installed.id).ok()? != install
        || (executable != installed.executable
            && paths::canonical(&executable).ok()? != installed.executable)
    {
        return None;
    }
    let link = config::link_for(&root).ok()??;
    let scope = Scope::current(&link).ok()??;
    if !scope.0.matches_registration(&installed.scope) {
        return None;
    }
    let session = input["session_id"]
        .as_str()
        .filter(|id| !id.is_empty() && *id != "unknown" && id.len() <= 128)?;
    let text = hook_context::deliver(
        &root,
        &cwd,
        &scope,
        provider.name(),
        session,
        &link.project_name,
        input["prompt"].as_str()?,
    )
    .ok()??;
    let current_link = config::link_for(&root).ok()??;
    if Scope::current(&current_link).ok()?? != scope {
        return None;
    }
    Some(json!({"hookSpecificOutput":{"hookEventName":EVENT,"additionalContext":text}}))
}
