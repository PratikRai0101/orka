//! Orka's setup for Pi 1.6 or later. One explicit Install in Settings →
//! Connections writes, under Pi's agent folder (`PI_CODING_AGENT_DIR`, or
//! `~/.pi/agent`):
//!
//! - `extensions/orka/index.ts`, the extension that runs Orka's hooks, and
//!   its `extensions/orka/orka-hook.json` sidecar, which names Orka's
//!   executable and profile and records every file Orka wrote with its digest;
//! - the plugin package's workflow skills as `skills/<name>/`, Pi's own
//!   global skills folder.
//!
//! It registers Orka's connector with Pi's own `pi mcp add`, which writes
//! `mcp.json` in the same folder. Orka reads that file but never edits it.
//! Update and Remove act only on files the sidecar records, with the rules in
//! `global_setup.rs`. Remove runs `pi mcp remove` only while the entry runs an
//! Orka app for this profile, and once the person deletes it Orka doesn't add
//! it back. Pi loads extensions only when it starts or on `/reload`, so a
//! change takes effect there.
use super::{
    global::{self, bundled_files, Assistant, Connector, Problem, Recorded, Words},
    parse_version, HostStatus, Transport,
};
use crate::{
    db::Result,
    native, pi_sessions, profiles,
    session_launcher::{self, Tool},
};
use semver::Version;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const PLUGIN_FILE: &str = "extensions/orka/index.ts";
const SIDECAR: &str = "extensions/orka/orka-hook.json";
const BUNDLED_PLUGIN: &str = "orka/pi/index.ts";
const SERVER: &str = "orka";
/// Pi's global MCP configuration, which `pi mcp add` and `remove` change.
const MCP: &str = "mcp.json";
/// The first Pi this setup supports, as the plugin guide says.
const MINIMUM: Version = Version::new(1, 6, 0);

pub(super) struct Pi {
    /// The CLI is Pi 1.6 or later. The folder is Pi's agent folder.
    setup: global::Setup,
}

impl Pi {
    pub(super) fn current() -> Result<Self> {
        let executable = crate::updates::executable()
            .map_err(|_| "Thencee couldn’t find its own app. Reopen Thencee and try again.")?;
        let command = executable.to_str().ok_or(
            "Pi can’t run Thencee from its current folder. Move Thencee to Applications and reopen it.",
        )?;
        let agent = pi_sessions::agent_directory()?;
        let cli = native::binary("pi").ok();
        let outdated = cli.as_ref().is_some_and(|cli| {
            installed_version(cli, &agent)
                .is_some_and(|version| version.cmp_precedence(&MINIMUM).is_lt())
        });
        Self::new(
            cli.filter(|_| !outdated),
            outdated,
            agent,
            command,
            profiles::current(),
        )
    }

    fn new(
        cli: Option<PathBuf>,
        outdated: bool,
        agent: PathBuf,
        command: &str,
        profile: &str,
    ) -> Result<Self> {
        let (mut archive, version) = super::bundle()?;
        Ok(Self {
            setup: global::Setup {
                cli,
                outdated,
                folder: agent,
                command: command.to_owned(),
                profile: profile.to_owned(),
                version,
                files: bundled_files(&mut archive, BUNDLED_PLUGIN, PLUGIN_FILE)
                    .map_err(|problem| problem.explain(&Self::WORDS, false))?,
                // Orka connects Pi only through its local connector so far.
                transport: Transport::Local,
            },
        })
    }

    fn unregister(&self, cli: &Path) -> std::result::Result<(), Problem> {
        run(
            pi(cli, &self.setup.folder).args(["mcp", "remove", SERVER]),
            Problem::Unregister,
        )?;
        match self.registered() {
            None => Ok(()),
            Some(_) => Err(Problem::Unregister),
        }
    }
}

impl Assistant for Pi {
    const TOOL: Tool = Tool::Pi;
    const WORDS: Words = Words {
        name: "Pi",
        plugin: "an extension",
        minimum: "Pi 1.6",
    };
    const SIDECAR: &'static str = SIDECAR;

    fn setup(&self) -> &global::Setup {
        &self.setup
    }

    /// Orka sets up only the local connector for Pi.
    fn reported_transport(&self) -> Option<Transport> {
        Some(Transport::Local)
    }

    /// Orka's connector entry in Pi's global `mcp.json`, if any, as its
    /// command and arguments. The file is only read.
    fn registered(&self) -> Option<Option<Connector>> {
        let text = fs::read_to_string(self.setup.folder.join(MCP)).ok()?;
        // Pi accepts a leading byte order mark.
        let config: Value =
            serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text)).ok()?;
        let entry = config["mcpServers"]
            .get(SERVER)
            .filter(|entry| entry.is_object())?;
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

    /// Adds, or replaces, the user-level `orka` server. Its tools are
    /// declared to the model directly, as the plugin guide sets it up.
    fn register(&self, cli: &Path, connector: &Connector) -> std::result::Result<(), Problem> {
        // `new` sets up only the local connector.
        let Connector::Local(command) = connector else {
            return Err(Problem::Register);
        };
        let mut process = pi(cli, &self.setup.folder);
        process
            .args(["mcp", "add", SERVER, "--exposure", "direct", "--"])
            .args(command);
        run(&mut process, Problem::Register)
    }

    /// Removes the connector entry while it runs an Orka app for this
    /// profile, then Orka's files. The result lists what is left under Orka's
    /// names, and says whether the connector went or an `orka` one stays.
    fn remove(&self) -> Result<HostStatus> {
        let explain = |problem: Problem| problem.explain(&Self::WORDS, true);
        let mut unregistered = false;
        // First, so that a plugin folder Orka can't reach doesn't leave the
        // connector behind once the person moves it away.
        if let (Some(cli), Some(Some(Connector::Local(command)))) =
            (&self.setup.cli, self.registered())
        {
            if !matches!(self.recorded(), Recorded::Missing) && self.runs_orka(&command) {
                // Recorded before the connector goes, so that if a file then
                // can't be removed, Install or Update registers it again.
                self.record_connected(false).map_err(explain)?;
                if let Err(problem) = self.unregister(cli) {
                    // `pi mcp remove` can fail after removing the entry, so
                    // only an entry still there is recorded again. If that
                    // write fails, the next Install or Update records it.
                    if self.registered().is_some() {
                        let _ = self.record_connected(true);
                    }
                    return Err(explain(problem));
                }
                unregistered = true;
            }
        }
        let mut status = self.remove_files()?;
        status.connector_removed = unregistered;
        if self.registered().is_some() {
            status.message = Some(
                "The orka connector stays in Pi’s configuration until you remove it there.".into(),
            );
        }
        Ok(status)
    }
}

/// Pi's CLI, run directly rather than through a shell, with the agent folder
/// Orka reads so that `pi mcp` changes the `mcp.json` Orka checks.
fn pi(cli: &Path, agent: &Path) -> Command {
    let mut command = Command::new(cli);
    command
        .env("PI_CODING_AGENT_DIR", agent)
        // No version check or model catalogue refresh from pi.dev.
        .env("PI_OFFLINE", "1")
        .env("PATH", native::cli_path(cli))
        .current_dir("/");
    command
}

fn run(command: &mut Command, problem: Problem) -> std::result::Result<(), Problem> {
    match session_launcher::output(command, Duration::from_secs(12)) {
        Ok(output) if output.status.success() => Ok(()),
        _ => Err(problem),
    }
}

/// The version `pi --version` reports, if it runs.
fn installed_version(cli: &Path, agent: &Path) -> Option<Version> {
    let output = session_launcher::output(pi(cli, agent).arg("--version"), Duration::from_secs(12))
        .ok()
        .filter(|output| output.status.success())?;
    parse_version(
        String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .next()?,
    )
}

#[cfg(test)]
#[path = "pi_extension_tests.rs"]
mod tests;
