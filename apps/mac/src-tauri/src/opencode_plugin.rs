//! Orka's setup for OpenCode 2.4 or later. One explicit Install in Settings →
//! Connections writes, under OpenCode's global configuration folder:
//!
//! - `plugins/orka/index.ts`, the context plugin that runs Orka's hooks, and
//!   its `plugins/orka/orka-hook.json` sidecar, which names Orka's executable
//!   and profile and records every file Orka wrote with its digest;
//! - the plugin package's workflow skills as `skills/<name>/`, OpenCode's own
//!   global skills folder (not `~/.agents/skills`, which Codex also reads).
//!
//! It registers Orka's `orka` connector with the found CLI's own
//! `mcp add --global`: a remote server at the service's Hosted MCP URL where
//! the service accepts OpenCode, or else this app as a local server. Orka
//! reads OpenCode's JSON configuration to find that entry, and any other server
//! already at the Hosted MCP URL, but never edits it, and never reads
//! OpenCode's data. Update and Remove act only on files the sidecar records,
//! with the rules in `global_setup.rs`. OpenCode has no command that removes
//! an MCP server, so Remove leaves the connector registration in place, and
//! once the person deletes it Orka doesn't add it back.
use super::{
    global::{self, bundled_files, jsonc, Assistant, Connector, Problem, Words},
    Transport,
};
use crate::{
    db::{self, Result},
    native, opencode_sessions, profiles,
    session_launcher::{self, Tool},
};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const PLUGIN_FILE: &str = "plugins/orka/index.ts";
const SIDECAR: &str = "plugins/orka/orka-hook.json";
const BUNDLED_PLUGIN: &str = "orka/opencode/index.ts";
const SERVER: &str = "orka";
/// The global configuration files OpenCode reads, in the order its
/// `mcp add --global` picks the one to write.
const CONFIGS: [&str; 4] = [
    "opencode.json",
    "opencode.jsonc",
    ".opencode/opencode.json",
    ".opencode/opencode.jsonc",
];

/// The Hosted MCP URL Orka registered as OpenCode's connector, once Orka has
/// moved OpenCode to Hosted MCP, while OpenCode's `orka` server is still that
/// remote server, turned on.
pub(super) fn hosted_url() -> Option<reqwest::Url> {
    let folder = config_dir().ok()?;
    let url = global::hosted_url(&folder.join(SIDECAR))?;
    (entry(&folder) == Some(Some(Connector::Hosted(url.clone())))).then_some(url)
}

/// OpenCode's global configuration files in `folder` that Orka can read, in
/// the order of `CONFIGS`.
fn configs(folder: &Path) -> impl Iterator<Item = Value> + '_ {
    CONFIGS
        .iter()
        .filter_map(|name| jsonc(&fs::read_to_string(folder.join(name)).ok()?))
}

/// The `orka` entry in OpenCode's global configuration in `folder`, if any:
/// a local server's command, or a remote server's URL. An entry the person
/// turned off is theirs: `mcp add` would replace it whole and turn it back
/// on. The configuration is only read.
fn entry(folder: &Path) -> Option<Option<Connector>> {
    configs(folder).find_map(|config| {
        let mcp = &config["mcp"];
        // `mcp.<name>` is the shape OpenCode 1.x wrote, which 2.4 still reads.
        let entry = [&mcp["servers"][SERVER], &mcp[SERVER]]
            .into_iter()
            .find(|entry| entry.is_object())?;
        Some(if entry["enabled"] == false {
            None
        } else if entry["type"] == "remote" {
            entry["url"]
                .as_str()
                .and_then(|url| reqwest::Url::parse(url).ok())
                .map(Connector::Hosted)
        } else {
            entry["command"]
                .as_array()
                .and_then(|parts| {
                    parts
                        .iter()
                        .map(|part| part.as_str().map(str::to_owned))
                        .collect()
                })
                .map(Connector::Local)
        })
    })
}

/// OpenCode's global configuration folder for this environment.
pub(super) fn config_dir() -> Result<PathBuf> {
    // Tests never read the developer's own configuration.
    let test_home = cfg!(debug_assertions) && std::env::var_os("ORKA_TEST_HOME").is_some();
    let configured = std::env::var_os("XDG_CONFIG_HOME").filter(|_| !test_home);
    Ok(config_folder(&db::home()?, configured))
}

/// `$XDG_CONFIG_HOME/opencode`, or `~/.config/opencode`. A relative
/// `XDG_CONFIG_HOME` would resolve against wherever Orka started, so
/// OpenCode's default stands instead.
fn config_folder(home: &Path, configured: Option<std::ffi::OsString>) -> PathBuf {
    configured
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
        .join("opencode")
}

pub(super) struct OpenCode {
    /// The CLI is OpenCode 2.4 or later; older copies cannot load the plugin.
    /// The folder is OpenCode's configuration folder.
    setup: global::Setup,
}

impl OpenCode {
    /// OpenCode's setup with the connector `transport` asks for.
    pub(super) fn current(transport: Transport) -> Result<Self> {
        let executable = crate::updates::executable()
            .map_err(|_| "Thencee couldn’t find its own app. Reopen Thencee and try again.")?;
        let command = executable.to_str().ok_or(
            "OpenCode can’t run Thencee from its current folder. Move Thencee to Applications and reopen it.",
        )?;
        Self::new(
            opencode_sessions::binary(),
            opencode_sessions::only_unsupported(),
            config_dir()?,
            command,
            profiles::current(),
            transport,
        )
    }

    fn new(
        cli: Option<PathBuf>,
        outdated: bool,
        config: PathBuf,
        command: &str,
        profile: &str,
        transport: Transport,
    ) -> Result<Self> {
        let (mut archive, version) = super::bundle()?;
        Ok(Self {
            setup: global::Setup {
                cli,
                outdated,
                folder: config,
                command: command.to_owned(),
                profile: profile.to_owned(),
                version,
                files: bundled_files(&mut archive, BUNDLED_PLUGIN, PLUGIN_FILE)
                    .map_err(|problem| problem.explain(&Self::WORDS, false))?,
                transport,
            },
        })
    }
}

impl Assistant for OpenCode {
    const TOOL: Tool = Tool::OpenCode;
    const WORDS: Words = Words {
        name: "OpenCode",
        plugin: "a plugin",
        minimum: "OpenCode 2.4",
    };
    const SIDECAR: &'static str = SIDECAR;

    fn setup(&self) -> &global::Setup {
        &self.setup
    }

    fn registered(&self) -> Option<Option<Connector>> {
        entry(&self.setup.folder)
    }

    /// Every turned-on remote server but `orka`, in either shape, in every
    /// global configuration file.
    fn remote_servers(&self) -> Vec<(String, String)> {
        let mut servers = Vec::new();
        for config in configs(&self.setup.folder) {
            let mcp = &config["mcp"];
            let current = mcp["servers"].as_object().into_iter().flatten();
            let legacy = mcp.as_object().into_iter().flatten();
            for (name, entry) in current.chain(legacy.filter(|(name, _)| *name != "servers")) {
                match entry["url"].as_str() {
                    Some(url) if name != SERVER && entry["enabled"] != false => {
                        servers.push((name.clone(), url.to_owned()))
                    }
                    _ => {}
                }
            }
        }
        servers
    }

    /// Adds the `orka` server, or replaces it, which `mcp add` does without
    /// asking. Every OpenCode that Orka supports (`opencode_sessions::supported`)
    /// can add a remote one, so Hosted MCP needs no version floor of its own:
    /// 2.2.0, the earliest 2.x release on GitHub, has `mcp add --url` and the
    /// `mcp auth` sign-in, and 2.2.0, 2.3.0, 2.4.0 and 2.5.1 each signed in to
    /// a self-hosted Orka service's Hosted MCP. OpenCode 1.x, which Orka
    /// doesn't support, has a different `mcp add`.
    fn register(&self, cli: &Path, connector: &Connector) -> std::result::Result<(), Problem> {
        let config_home = self.setup.folder.parent().ok_or(Problem::Register)?;
        let mut process = Command::new(cli);
        process.args(["mcp", "add", "--global", SERVER]);
        match connector {
            Connector::Local(command) => process.arg("--").args(command),
            Connector::Hosted(url) => process.args(["--url", url.as_str()]),
        };
        process
            // The same folders Orka reads, so OpenCode writes the file Orka
            // checks. OpenCode prefers `OPENCODE_CONFIG_DIR` to both.
            .env("XDG_CONFIG_HOME", config_home)
            .env("XDG_DATA_HOME", opencode_sessions::data_home()?)
            .env_remove("OPENCODE_CONFIG_DIR")
            .env("PATH", native::cli_path(cli))
            .current_dir("/");
        let output = session_launcher::output(&mut process, Duration::from_secs(12))
            .map_err(|_| Problem::Register)?;
        if !output.status.success() {
            return Err(Problem::Register);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "opencode_plugin_tests.rs"]
mod tests;
