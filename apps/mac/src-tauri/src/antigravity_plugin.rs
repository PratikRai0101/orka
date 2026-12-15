//! Orka's setup for Antigravity. One explicit Install in Settings →
//! Connections writes one global plugin, `plugins/orka/` in Antigravity's
//! configuration folder `~/.gemini/config`, which its app, IDE and CLI share:
//!
//! - `plugin.json`, the manifest, and `assets/icon.png`, its icon;
//! - `hooks.json`, which runs Orka's hooks on SessionStart, PreInvocation and
//!   Stop;
//! - `mcp_config.json`, Orka's connector, unless the global `mcp_config.json`
//!   has an `orka` server that runs this Orka for this profile, which Orka
//!   leaves to the person;
//! - the plugin package's workflow skills as `skills/<name>/`;
//! - the `orka-hook.json` sidecar, which records every file Orka wrote with
//!   its digest.
//!
//! Antigravity is listed once its CLI or app is installed, or once it has
//! created its configuration or data folders.
//!
//! Antigravity names a plugin after its folder, so a plugin someone installed
//! as `orka`, such as Orka's package for Claude Code, stops the install, while
//! what an earlier Remove left there doesn't. Orka
//! reads the global `mcp_config.json` but never edits it, nor `config.json`,
//! where Antigravity keeps whether a plugin is turned on. Update and Remove act
//! only on files the sidecar records, with the rules in `global_setup.rs`.
use super::{
    global::{self, bundled_files, jsonc, Assistant, Connector, PluginFolder, Problem, Words},
    HostStatus, Transport,
};
use crate::{
    db::{self, Result},
    native, profiles,
    session_launcher::{shell_quote, Tool},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
};

const PLUGIN: &str = "plugins/orka";
const SIDECAR: &str = "plugins/orka/orka-hook.json";
const MANIFEST: &str = "plugins/orka/plugin.json";
const HOOKS: &str = "plugins/orka/hooks.json";
/// The plugin's own connector, which Antigravity names `orka_orka`.
const CONNECTOR: &str = "plugins/orka/mcp_config.json";
const LOGO: &str = "plugins/orka/assets/icon.png";
const BUNDLED_LOGO: &str = "orka/assets/icon.png";
/// The manifest of Orka's package, which holds the plugin's description.
const BUNDLED_MANIFEST: &str = "orka/.claude-plugin/plugin.json";
const SERVER: &str = "orka";
const SCHEMA: &str = "https://antigravity.google/schemas/v1/plugin.json";
/// Antigravity's global MCP configuration, shared by its app, IDE and CLI.
const MCP: &str = "mcp_config.json";
/// Antigravity kills a hook that runs longer, in seconds.
const HOOK_TIMEOUT: u64 = 5;

/// Antigravity's configuration folder, which every Antigravity creates when
/// it first runs.
fn config_dir() -> Result<PathBuf> {
    Ok(db::home()?.join(".gemini/config"))
}

/// Where Antigravity shows it is on this Mac, besides its CLI: the app, and
/// the folders only Antigravity creates, the configuration folder it loads
/// plugins from and the app's, CLI's and IDE's data folders. `~/.gemini`
/// alone may be Gemini CLI's.
fn signs() -> Result<Vec<PathBuf>> {
    let home = db::home()?;
    Ok(native::application_folders(&home)
        .into_iter()
        .map(|folder| folder.join("Antigravity.app"))
        .chain([config_dir()?])
        .chain(
            crate::antigravity_sessions::homes()?
                .into_iter()
                .map(|(folder, _)| folder),
        )
        .collect())
}

/// What shows that Antigravity is on this Mac: its CLI, or the first of
/// `signs` that exists.
fn found(cli: Option<PathBuf>, signs: Vec<PathBuf>) -> Option<PathBuf> {
    cli.or_else(|| signs.into_iter().find(|sign| sign.is_dir()))
}

pub(super) struct Antigravity {
    /// The folder is Antigravity's configuration folder.
    setup: global::Setup,
    /// The global `mcp_config.json` has an enabled `orka` server that runs
    /// this Orka app with this profile's arguments.
    shared_connector: bool,
}

impl Antigravity {
    pub(super) fn current() -> Result<Self> {
        let executable = crate::updates::executable()
            .map_err(|_| "Thencee couldn’t find its own app. Reopen Thencee and try again.")?;
        let command = executable.to_str().ok_or(
            "Antigravity can’t run Thencee from its current folder. Move Thencee to Applications and reopen it.",
        )?;
        let config = config_dir()?;
        let found = found(native::binary("antigravity").ok(), signs()?);
        Self::new(found, config, command, profiles::current())
    }

    fn new(found: Option<PathBuf>, config: PathBuf, command: &str, profile: &str) -> Result<Self> {
        let (mut archive, version) = super::bundle()?;
        let explain = |problem: Problem| problem.explain(&Self::WORDS, false);
        let mut files: BTreeMap<_, _> = bundled_files(&mut archive, BUNDLED_LOGO, LOGO)
            .map_err(explain)?
            .into_iter()
            .map(|(path, bytes)| {
                if path.starts_with("skills/") {
                    (format!("{PLUGIN}/{path}"), bytes)
                } else {
                    (path, bytes)
                }
            })
            .collect();
        let mut bundled = String::new();
        archive
            .by_name(BUNDLED_MANIFEST)
            .ok()
            .and_then(|mut file| file.read_to_string(&mut bundled).ok())
            .ok_or_else(|| explain(Problem::Package))?;
        let bundled: Value =
            serde_json::from_str(&bundled).map_err(|_| explain(Problem::Package))?;
        let mut manifest = json!({
            "$schema": SCHEMA,
            "name": SERVER,
            "displayName": "Orka",
            "version": version.to_string(),
            "logo": "assets/icon.png",
        });
        for key in ["description", "author", "homepage", "license"] {
            manifest[key] = bundled[key].clone();
        }
        let handler = json!([{
            "type": "command",
            "command": format!(
                "{} --profile {} --orka-hook antigravity",
                shell_quote(command),
                shell_quote(profile)
            ),
            "timeout": HOOK_TIMEOUT,
        }]);
        let hooks = json!({"orka-context": {
            "SessionStart": handler,
            "PreInvocation": handler,
            "Stop": handler,
        }});
        files.insert(MANIFEST.into(), pretty(&manifest)?);
        files.insert(HOOKS.into(), pretty(&hooks)?);
        let global = config.join(MCP);
        let mut antigravity = Self {
            setup: global::Setup {
                cli: found,
                outdated: false,
                folder: config,
                command: command.to_owned(),
                profile: profile.to_owned(),
                version,
                files,
                // Orka connects Antigravity only through its local connector
                // so far.
                transport: Transport::Local,
            },
            shared_connector: false,
        };
        let command = antigravity.local_command();
        antigravity.shared_connector = connector(&global) == Some(Some(command.clone()));
        if !antigravity.shared_connector {
            let server =
                json!({"mcpServers": {SERVER: {"command": command[0], "args": command[1..]}}});
            antigravity
                .setup
                .files
                .insert(CONNECTOR.into(), pretty(&server)?);
        }
        Ok(antigravity)
    }
}

impl Assistant for Antigravity {
    const TOOL: Tool = Tool::Antigravity;
    /// Orka doesn't check Antigravity's version. Hooks send the event details
    /// Orka reads from CLI 1.5.4 on; an older CLI runs the plugin's connector
    /// and skills, and its hooks deliver nothing.
    const WORDS: Words = Words {
        name: "Antigravity",
        plugin: "a plugin",
        minimum: "Antigravity CLI 1.5.4",
    };
    const SIDECAR: &'static str = SIDECAR;

    fn setup(&self) -> &global::Setup {
        &self.setup
    }

    /// Orka sets up only the local connector for Antigravity. A global `orka`
    /// server that runs this app is one too.
    fn reported_transport(&self) -> Option<Transport> {
        Some(Transport::Local)
    }

    /// The `orka` server Antigravity loads: the person's own in the global
    /// configuration, which Orka never changes, or the plugin's.
    fn registered(&self) -> Option<Option<Connector>> {
        if self.shared_connector {
            return Some(None);
        }
        connector(&self.setup.folder.join(CONNECTOR)).map(|entry| entry.map(Connector::Local))
    }

    /// The plugin's `mcp_config.json` is one of the files an install writes,
    /// so there is nothing to register.
    fn register(&self, _: &Path, _: &Connector) -> std::result::Result<(), Problem> {
        Ok(())
    }

    /// Antigravity names a plugin after its folder, so `plugins/orka` holds
    /// another plugin when its `plugin.json` isn't Orka's, such as Orka's
    /// package for Claude Code that `agy plugin install` copied there.
    /// Without a `plugin.json`, a folder that holds only names Orka writes,
    /// `orka-*` skill folders and Finder's `.DS_Store` is Orka's.
    fn plugin_folder(&self, base: &Path) -> Option<PluginFolder> {
        let folder = base.join(PLUGIN);
        let orkas = match std::fs::read_to_string(folder.join("plugin.json")) {
            Ok(manifest) => jsonc(&manifest).is_some_and(|manifest| {
                manifest["$schema"] == SCHEMA
                    && manifest["name"] == SERVER
                    && manifest["displayName"] == "Orka"
                    && manifest["logo"] == "assets/icon.png"
                    && manifest["author"]["name"] == "Orka"
            }),
            Err(_) => {
                // The connector's file counts even while a global server
                // leaves it out of this setup.
                let ours: Vec<_> = self
                    .setup
                    .files
                    .keys()
                    .map(String::as_str)
                    .chain([CONNECTOR])
                    .filter_map(|path| path.strip_prefix(PLUGIN)?.split('/').nth(1))
                    .collect();
                names(&folder).all(|name| {
                    name == ".DS_Store"
                        || (ours.contains(&name.as_str())
                            && (name != "skills"
                                || names(&folder.join("skills")).all(|skill| {
                                    skill == ".DS_Store" || skill.starts_with("orka-")
                                })))
                })
            }
        };
        Some(if orkas {
            PluginFolder::Orkas
        } else {
            PluginFolder::Other(folder)
        })
    }

    /// Removes Orka's files, the plugin's connector with them, and says when
    /// an `orka` server stays in Antigravity's global configuration.
    fn remove(&self) -> Result<HostStatus> {
        let connected = self.read(CONNECTOR).is_some();
        let mut status = self.remove_files()?;
        status.connector_removed = connected && self.read(CONNECTOR).is_none();
        if self.shared_connector {
            status.message = Some(
                "The orka connector stays in Antigravity’s configuration until you remove it there."
                    .into(),
            );
        }
        Ok(status)
    }
}

/// The `orka` server in an `mcp_config.json`, if any, as its command and
/// arguments, or none for a remote or turned-off server. Antigravity's agent
/// loads the file with comments, although `agy mcp` refuses to read it then.
fn connector(path: &Path) -> Option<Option<Vec<String>>> {
    let config = jsonc(&std::fs::read_to_string(path).ok()?)?;
    let entry = config["mcpServers"]
        .get(SERVER)
        .filter(|entry| entry.is_object())?;
    if entry["disabled"] == true {
        return Some(None);
    }
    let args = match &entry["args"] {
        Value::Null => Some(Vec::new()),
        Value::Array(parts) => parts
            .iter()
            .map(|part| part.as_str().map(str::to_owned))
            .collect(),
        _ => None,
    };
    Some(
        entry["command"]
            .as_str()
            .zip(args)
            .map(|(command, args)| [vec![command.to_owned()], args].concat()),
    )
}

/// The names in `folder`, or none when it can't be read.
fn names(folder: &Path) -> impl Iterator<Item = String> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
}

fn pretty(value: &Value) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(test)]
#[path = "antigravity_plugin_tests.rs"]
mod tests;
