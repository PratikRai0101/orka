//! Orka's setup for Antigravity. One explicit Install in Settings →
//! Connections writes one global plugin, `plugins/orka/` in Antigravity's
//! configuration folder `~/.gemini/config`, which its app, IDE and CLI share:
//!
//! - `plugin.json`, the manifest, and `assets/icon.png`, its icon;
//! - `hooks.json`, which runs Orka's hooks on SessionStart, PreInvocation and
//!   Stop;
//! - `mcp_config.json`, Orka's connector: the service's Hosted MCP URL as
//!   `serverUrl` where the service accepts Antigravity, or else this app as a
//!   local server. Unless the global `mcp_config.json` has an `orka` server
//!   that is that connector, which Orka leaves to the person;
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
//! where Antigravity keeps whether a plugin is turned on. Once the plugin's
//! connector moves to Hosted MCP, `agy mcp remove` takes away a global `orka`
//! server that runs Orka, so that Antigravity doesn't list both. Update and
//! Remove act only on files the sidecar records, with the rules in
//! `global_setup.rs`.
use super::{
    global::{self, bundled_files, jsonc, Assistant, Connector, PluginFolder, Problem, Words},
    HostStatus, Transport,
};
use crate::{
    db::{self, Result},
    native, profiles,
    session_launcher::{self, shell_quote, Tool},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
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
pub(super) fn config_dir() -> Result<PathBuf> {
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

/// The Hosted MCP URL Orka registered as Antigravity's connector, once Orka
/// has moved Antigravity to Hosted MCP, while the plugin's `orka` server is
/// still that remote server, turned on.
pub(super) fn hosted_url() -> Option<reqwest::Url> {
    let folder = config_dir().ok()?;
    let url = global::hosted_url(&folder.join(SIDECAR))?;
    (connector(&folder.join(CONNECTOR)) == Some(Some(Connector::Hosted(url.clone()))))
        .then_some(url)
}

pub(super) struct Antigravity {
    /// The folder is Antigravity's configuration folder. The CLI is `agy`
    /// when Antigravity was found by it.
    setup: global::Setup,
    /// The global `mcp_config.json` has a turned-on `orka` server that is
    /// this Orka's connector.
    shared_connector: bool,
}

impl Antigravity {
    /// Antigravity's setup with the connector `transport` asks for.
    pub(super) fn current(transport: Transport) -> Result<Self> {
        let executable = crate::updates::executable()
            .map_err(|_| "Thencee couldn’t find its own app. Reopen Thencee and try again.")?;
        let command = executable.to_str().ok_or(
            "Antigravity can’t run Thencee from its current folder. Move Thencee to Applications and reopen it.",
        )?;
        let config = config_dir()?;
        let found = found(native::binary("antigravity").ok(), signs()?);
        Self::new(found, config, command, profiles::current(), transport)
    }

    fn new(
        found: Option<PathBuf>,
        config: PathBuf,
        command: &str,
        profile: &str,
        transport: Transport,
    ) -> Result<Self> {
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
                transport,
            },
            shared_connector: false,
        };
        let ours = antigravity.connector();
        antigravity.shared_connector = match (connector(&global), &ours) {
            // At the service's endpoint, compared as the duplicate check
            // compares other servers.
            (Some(Some(Connector::Hosted(theirs))), Connector::Hosted(url)) => {
                global::same_endpoint(theirs.as_str(), url)
            }
            (theirs, ours) => theirs == Some(Some(ours.clone())),
        };
        if !antigravity.shared_connector {
            let server = match &ours {
                Connector::Local(command) => json!({"command": command[0], "args": command[1..]}),
                Connector::Hosted(url) => json!({"serverUrl": url.as_str()}),
            };
            antigravity.setup.files.insert(
                CONNECTOR.into(),
                pretty(&json!({"mcpServers": {SERVER: server}}))?,
            );
        }
        Ok(antigravity)
    }

    /// A turned-on `orka` server in the global `mcp_config.json` that runs an
    /// Orka app with this profile's arguments, while the plugin's connector
    /// is Hosted MCP, which replaces it.
    fn global_orka(&self) -> Option<Vec<String>> {
        if self.setup.transport == Transport::Local {
            return None;
        }
        match connector(&self.setup.folder.join(MCP)) {
            Some(Some(Connector::Local(command))) if self.runs_orka(&command) => Some(command),
            _ => None,
        }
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

    /// The `orka` server Antigravity loads: the person's own in the global
    /// configuration while it is exactly Orka's connector, which Orka never
    /// changes, a global one that runs Orka, which the plugin's Hosted MCP
    /// connector replaces, or the plugin's. A plugin connector without Orka's
    /// record of it is one an install replaces, whatever it connects to.
    fn registered(&self) -> Option<Option<Connector>> {
        if self.shared_connector {
            return Some(Some(self.connector()));
        }
        if let Some(command) = self.global_orka() {
            return Some(Some(Connector::Local(command)));
        }
        let plugin = connector(&self.setup.folder.join(CONNECTOR));
        let unrecorded = !matches!(self.recorded(), global::Recorded::Found(_));
        if unrecorded && plugin != Some(Some(self.connector())) {
            return None;
        }
        plugin
    }

    /// `agy mcp remove` needs the CLI and refuses a file with comments, so
    /// either stops the move before the plugin's connector changes, while
    /// Antigravity still has the global server.
    fn can_register(&self, cli: &Path, _: &Connector) -> std::result::Result<(), Problem> {
        if self.global_orka().is_none() {
            return Ok(());
        }
        let global = self.setup.folder.join(MCP);
        let strict = std::fs::read_to_string(&global)
            .is_ok_and(|text| serde_json::from_str::<Value>(&text).is_ok());
        if cli.is_file() && strict {
            Ok(())
        } else {
            Err(Problem::LocalConnector(global))
        }
    }

    /// As for the other assistants, but never while the person's own global
    /// server is the connector. Also when no turned-on `orka` server is left
    /// and the update gives the plugin the other kind of connector than the
    /// one Orka last recorded: once the person deleted or turned off the
    /// plugin's, or removed a global one, such as a server that runs Orka
    /// that Orka couldn't take away.
    fn switches(&self) -> bool {
        if self.shared_connector {
            return false;
        }
        let gone = self.registered().flatten().is_none()
            && self
                .recorded()
                .sidecar()
                .and_then(global::Sidecar::hosted)
                .is_some_and(|hosted| hosted != self.connector().hosted());
        gone || global::moves_orkas_entry(self)
    }

    /// The plugin's connector moves before `agy` takes away a global server
    /// that runs Orka, so a move has begun once the plugin's connector is the
    /// new kind, even while that server stays.
    fn arrived(&self, entry: Option<&Connector>) -> bool {
        let hosted = self.connector().hosted();
        let plugin = connector(&self.setup.folder.join(CONNECTOR)).flatten();
        entry.is_some_and(|entry| entry.hosted() == hosted)
            || plugin.is_some_and(|plugin| plugin.hosted() == hosted)
    }

    /// The plugin's `mcp_config.json` is one of the files an install writes.
    /// Once it moves to Hosted MCP, `agy mcp remove` takes away a global
    /// `orka` server that runs Orka, which the person may have added by hand
    /// as Orka's earlier instructions said, so that Antigravity doesn't list
    /// both.
    fn register(&self, cli: &Path, _: &Connector) -> std::result::Result<(), Problem> {
        if self.global_orka().is_none() {
            return Ok(());
        }
        let global = self.setup.folder.join(MCP);
        let left = || Problem::LocalConnector(global.clone());
        // Antigravity's own folder, `~/.gemini/config`, is two levels below
        // the home folder `agy` reads it from.
        let Some(home) = self.setup.folder.parent().and_then(Path::parent) else {
            return Err(left());
        };
        let mut process = Command::new(cli);
        process
            .args(["mcp", "remove", SERVER])
            .env("HOME", home)
            .env("PATH", native::cli_path(cli))
            .current_dir("/");
        let removed = session_launcher::output(&mut process, Duration::from_secs(12))
            .is_ok_and(|output| output.status.success());
        if removed && self.global_orka().is_none() {
            Ok(())
        } else {
            Err(left())
        }
    }

    /// Every other turned-on server in the global `mcp_config.json` that
    /// Antigravity reaches at a URL.
    fn remote_servers(&self) -> Vec<(String, String)> {
        let config = std::fs::read_to_string(self.setup.folder.join(MCP))
            .ok()
            .and_then(|text| jsonc(&text));
        config.as_ref().map_or_else(Vec::new, |config| {
            config["mcpServers"]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(name, entry)| name.as_str() != SERVER && entry["disabled"] != true)
                .filter_map(|(name, entry)| {
                    let url = entry["serverUrl"].as_str().or(entry["url"].as_str())?;
                    Some((name.clone(), url.to_owned()))
                })
                .collect()
        })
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

/// The `orka` server in an `mcp_config.json`, if there is one: a remote
/// server's URL, as `serverUrl` or `url`, a local server's command and
/// arguments, or none for a server that is turned off or that Orka can't
/// read. Antigravity's agent loads the file with comments, although `agy mcp`
/// refuses to read it then.
fn connector(path: &Path) -> Option<Option<Connector>> {
    let config = jsonc(&std::fs::read_to_string(path).ok()?)?;
    let entry = config["mcpServers"]
        .get(SERVER)
        .filter(|entry| entry.is_object())?;
    if entry["disabled"] == true {
        return Some(None);
    }
    if let Some(url) = entry["serverUrl"].as_str().or(entry["url"].as_str()) {
        return Some(reqwest::Url::parse(url).ok().map(Connector::Hosted));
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
            .map(|(command, args)| Connector::Local([vec![command.to_owned()], args].concat())),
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
