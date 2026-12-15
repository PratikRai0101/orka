//! Orka's setup for OpenCode 2.4 or later. One explicit Install in Settings →
//! Connections writes, under OpenCode's global configuration folder:
//!
//! - `plugins/orka/index.ts`, the context plugin that runs Orka's hooks, and
//!   its `plugins/orka/orka-hook.json` sidecar, which names Orka's executable
//!   and profile and records every file Orka wrote with its digest;
//! - the plugin package's workflow skills as `skills/<name>/`, OpenCode's own
//!   global skills folder (not `~/.agents/skills`, which Codex also reads).
//!
//! It registers Orka's connector with the found CLI's own `mcp add --global`.
//! Orka reads OpenCode's JSON configuration to find that entry but never edits
//! it, and never reads OpenCode's data. Update and Remove act only on files the
//! sidecar records, with the rules in `global_setup.rs`. OpenCode has no
//! command that removes an MCP server, so Remove leaves the connector
//! registration in place, and once the person deletes it Orka doesn't add it
//! back.
use super::global::{self, bundled_files, jsonc, Assistant, Problem, Words};
use crate::{
    db::{self, Result},
    native, opencode_sessions, profiles,
    session_launcher::{self, Tool},
};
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
    pub(super) fn current() -> Result<Self> {
        let executable = crate::updates::executable()
            .map_err(|_| "Orka couldn’t find its own app. Reopen Orka and try again.")?;
        let command = executable.to_str().ok_or(
            "OpenCode can’t run Orka from its current folder. Move Orka to Applications and reopen it.",
        )?;
        Self::new(
            opencode_sessions::binary(),
            opencode_sessions::only_unsupported(),
            config_dir()?,
            command,
            profiles::current(),
        )
    }

    fn new(
        cli: Option<PathBuf>,
        outdated: bool,
        config: PathBuf,
        command: &str,
        profile: &str,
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

    /// Orka's connector entry in OpenCode's global configuration, if any, as
    /// its command. The configuration is only read.
    fn registered(&self) -> Option<Option<Vec<String>>> {
        CONFIGS.iter().find_map(|name| {
            let text = fs::read_to_string(self.setup.folder.join(name)).ok()?;
            let config = jsonc(&text)?;
            let mcp = &config["mcp"];
            // `mcp.<name>` is the shape OpenCode 1.x wrote, which 2.4 still reads.
            let entry = [&mcp["servers"][SERVER], &mcp[SERVER]]
                .into_iter()
                .find(|entry| entry.is_object())?;
            Some(entry["command"].as_array().and_then(|parts| {
                parts
                    .iter()
                    .map(|part| part.as_str().map(str::to_owned))
                    .collect()
            }))
        })
    }

    fn register(&self, cli: &Path, command: &[String]) -> std::result::Result<(), Problem> {
        let config_home = self.setup.folder.parent().ok_or(Problem::Register)?;
        let mut process = Command::new(cli);
        process
            .args(["mcp", "add", "--global", SERVER, "--"])
            .args(command)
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
