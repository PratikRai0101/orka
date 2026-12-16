use crate::{
    db::{self, Result},
    native,
    plugin_process::AssistantApp,
    profiles,
    session_launcher::{self, Tool},
};
use fs2::FileExt;
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(target_os = "macos")]
use std::{ffi::CString, os::unix::ffi::OsStrExt};
use std::{
    fs::{self, File, OpenOptions},
    io::{Cursor, Read},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use uuid::Uuid;
use zip::ZipArchive;

#[path = "antigravity_plugin.rs"]
mod antigravity;
#[path = "global_setup.rs"]
mod global;
#[path = "opencode_plugin.rs"]
mod opencode;
#[path = "pi_extension.rs"]
mod pi;

use global::Assistant as _;

const BUNDLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/orka-plugin.zip"));
const MARKETPLACE: &str = "orka-production";
const PLUGIN_ID: &str = "orka@orka-production";
const PLUGIN_PATH: &str = "plugins/orka";
const CLAUDE_MANIFEST: &str = ".claude-plugin/plugin.json";
const CODEX_MANIFEST: &str = ".codex-plugin/plugin.json";
const CATALOGS: [&str; 2] = [
    ".claude-plugin/marketplace.json",
    ".agents/plugins/marketplace.json",
];
// Fixed-path bundles predate the runtime resolver on macOS. Linux still
// packages its installed bridge at a fixed path.
#[cfg(target_os = "linux")]
const LEGACY_BRIDGE: &str = env!("ORKA_LINUX_PLUGIN_BRIDGE");
#[cfg(not(target_os = "linux"))]
const LEGACY_BRIDGE: &str = "/Applications/Orka.app/Contents/MacOS/portable-workspace-mac";
const CLAUDE_BRIDGE: &str = "${CLAUDE_PLUGIN_ROOT}/libexec/orka-mcp";
const CLAUDE_MCP: &str = ".mcp.json";
const CODEX_MCP: &str = "./.codex-plugin/mcp.json";

/// How an assistant reaches Orka: through the service's Hosted MCP, or
/// through this app as its local connector.
#[derive(Clone, Debug, PartialEq)]
enum Transport {
    Local,
    Hosted(reqwest::Url),
}

/// The transport of each assistant that Orka can connect to Hosted MCP.
/// Codex and Claude Code read the shared plugin package, each its own MCP
/// manifest. OpenCode's and Pi's CLIs register their `orka` server, and
/// Antigravity's plugin carries it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Transports {
    codex: Transport,
    claude: Transport,
    opencode: Transport,
    pi: Transport,
    antigravity: Transport,
}

/// `hostedMcpServer` in `GET /v2/instance`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostedMcpServer {
    url: String,
    /// The assistants on a person's computer that can sign in to Hosted MCP
    /// on this service, when the service lists them.
    local_assistants: Option<Vec<String>>,
}

pub(crate) const USE_HOSTED: &str =
    "This Thencee service uses Hosted MCP. Update the Thencee plugin in Settings → Connections, then reconnect in your assistant.";

/// What a local OpenCode session hears once Orka has moved OpenCode to Hosted
/// MCP, such as one left open during the update.
pub(crate) const OPENCODE_USE_HOSTED: &str =
    "Thencee moved OpenCode to this service’s Hosted MCP. Reopen OpenCode, then run `opencode mcp auth orka` to sign in.";

/// What a local Antigravity session hears once Orka has moved Antigravity to
/// Hosted MCP.
pub(crate) const ANTIGRAVITY_USE_HOSTED: &str =
    "Thencee moved Antigravity to this service’s Hosted MCP. Reopen Antigravity, then sign in to its orka_orka server, such as with `/mcp` in the CLI.";

/// Uses Hosted MCP only for an assistant the service accepts, so that it never
/// replaces a working local connector with one the assistant can't sign in to.
fn advertised_transport(instance: &Value, tool: Tool) -> Transport {
    let name = match tool {
        Tool::Codex => "codex",
        Tool::Claude => "claude_code",
        Tool::OpenCode => "opencode",
        Tool::Pi => "pi",
        Tool::Antigravity => "antigravity",
    };
    let Ok(server) = HostedMcpServer::deserialize(&instance["hostedMcpServer"]) else {
        return Transport::Local;
    };
    let accepted = match server.local_assistants {
        Some(listed) => listed.iter().any(|assistant| assistant == name),
        // Without the list, only Orka Cloud accepts the random loopback
        // callbacks these CLIs sign in with. A self-hosted server's redirect
        // allowlist refuses them. Only Codex and Claude Code were connected
        // to Hosted MCP before the list.
        None => instance["mode"] == "cloud" && matches!(tool, Tool::Codex | Tool::Claude),
    };
    match db::validate_url(&server.url) {
        Ok(url) if accepted && url.host_str().is_some() && url.path() != "/" => {
            Transport::Hosted(url)
        }
        _ => Transport::Local,
    }
}

async fn current_transports() -> Result<(db::CacheScope, Transports)> {
    let scope = db::CacheScope::current()?;
    if scope.origin().is_empty() {
        return Err("Connect Thencee to a service before installing the plugin.".into());
    }
    let instance = crate::host::get()
        .capabilities(scope.origin().into())
        .await?;
    if db::CacheScope::current()? != scope {
        return Err(
            "The Thencee account or service changed. Reopen Connections and try again.".into(),
        );
    }
    Ok((scope, Transports::advertised(&instance)))
}

/// Refuses the local connector to a verified assistant that Orka sets up with
/// Hosted MCP on this service. For OpenCode and Antigravity, only while the
/// `orka` server Orka moved them to on this service's Hosted MCP is still in
/// place and turned on, so that they keep their local connector until the
/// person updates Orka's plugin. Pi has no signature to verify, so moving Pi
/// replaces Orka's local `orka` entry instead.
pub(crate) async fn require_legacy_connector(
    binding: &crate::plugin_connection::Binding,
) -> Result<()> {
    let (tool, moved) = match binding.assistant_app {
        Some(AssistantApp::Codex) => (Tool::Codex, None),
        Some(AssistantApp::ClaudeCode) => (Tool::Claude, None),
        Some(AssistantApp::OpenCode) => match opencode::hosted_url() {
            Some(url) => (Tool::OpenCode, Some(url)),
            None => return Ok(()),
        },
        Some(AssistantApp::Antigravity) => match antigravity::hosted_url() {
            Some(url) => (Tool::Antigravity, Some(url)),
            None => return Ok(()),
        },
        // Orka doesn't set up Claude Desktop.
        _ => return Ok(()),
    };
    let instance = crate::host::get()
        .capabilities(binding.service_origin.clone())
        .await?;
    binding.check_current()?;
    match (advertised_transport(&instance, tool), moved) {
        (Transport::Hosted(_), None) => Err(USE_HOSTED.into()),
        (Transport::Hosted(url), Some(moved)) if moved == url => Err(match tool {
            Tool::Antigravity => ANTIGRAVITY_USE_HOSTED,
            _ => OPENCODE_USE_HOSTED,
        }
        .into()),
        _ => Ok(()),
    }
}

fn hosted_manifest(url: &reqwest::Url, claude: bool) -> Value {
    if claude {
        serde_json::json!({"mcpServers":{"orka":{"type":"http","url":url.as_str()}}})
    } else {
        serde_json::json!({"mcpServers":{"orka":{"url":url.as_str()}}})
    }
}

impl Transport {
    fn key(&self) -> String {
        match self {
            Self::Local => "local".into(),
            Self::Hosted(url) => db::digest(url.as_str().as_bytes()),
        }
    }
}

/// Settings shows only the kind of transport.
impl Serialize for Transport {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(match self {
            Self::Local => "local",
            Self::Hosted(_) => "hosted",
        })
    }
}

impl Transports {
    fn advertised(instance: &Value) -> Self {
        Self {
            codex: advertised_transport(instance, Tool::Codex),
            claude: advertised_transport(instance, Tool::Claude),
            opencode: advertised_transport(instance, Tool::OpenCode),
            pi: advertised_transport(instance, Tool::Pi),
            antigravity: advertised_transport(instance, Tool::Antigravity),
        }
    }

    fn of(&self, tool: Tool) -> &Transport {
        match tool {
            Tool::Codex => &self.codex,
            Tool::Claude => &self.claude,
            // The other assistants' setups report their own transport.
            Tool::OpenCode | Tool::Pi | Tool::Antigravity => unreachable!(),
        }
    }

    /// The connector Orka sets up for an assistant it connects through the
    /// assistant's own configuration. Its setup reports how it connects.
    fn setup(&self, tool: Tool) -> &Transport {
        match tool {
            Tool::OpenCode => &self.opencode,
            Tool::Pi => &self.pi,
            Tool::Antigravity => &self.antigravity,
            Tool::Codex | Tool::Claude => unreachable!(),
        }
    }

    /// The manifest Orka writes at `path` in place of the bundled one, which
    /// runs the local connector.
    fn manifest(&self, path: &Path) -> Option<Value> {
        let (transport, claude) = if path == Path::new("orka/.mcp.json") {
            (&self.claude, true)
        } else if path == Path::new("orka/.codex-plugin/mcp.json") {
            (&self.codex, false)
        } else {
            return None;
        };
        let Transport::Hosted(url) = transport else {
            return None;
        };
        Some(hosted_manifest(url, claude))
    }

    /// Hosted manifests don't run this app, so where it is installed matters
    /// only while the package also holds a local connector.
    fn install_blocked(&self, blocked: Option<Status>) -> Option<Status> {
        let local = self.codex == Transport::Local || self.claude == Transport::Local;
        blocked.filter(|status| local || *status != Status::AppLocationRequired)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    NotInstalled,
    UpdateAvailable,
    UpToDate,
    ManagedElsewhere,
    /// The assistant's CLI isn't installed where Orka looks for it.
    NotFound,
    Unavailable,
    Disabled,
    Updated,
    Error,
    Installed,
    InstallError,
    MarketplaceConflict,
    AppLocationRequired,
    DefaultProfileRequired,
    HostUpdateRequired,
    PackageUpdateRequired,
    NewerPackage,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStatus {
    host: Tool,
    status: Status,
    installed_version: Option<String>,
    /// How Orka connects this assistant on the current service, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    transport: Option<Transport>,
    /// This update moved the assistant between Hosted MCP and the local
    /// connector, so it signs in, or asks for approval on this Mac, before it
    /// can use Orka again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    transport_changed: bool,
    /// Moving the assistant between Hosted MCP and the local connector waits
    /// until Orka runs from Applications.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    switch_held: bool,
    #[serde(skip)]
    enabled_for_update: bool,
    /// Why an install or update couldn't finish, written for people.
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    /// Paths Orka left as they were because they differ from its copies.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    kept: Vec<String>,
    /// Orka's setup files are present, so Remove can take them away.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    removable: bool,
    /// Remove also took Orka's connector out of the assistant's configuration.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    connector_removed: bool,
}

impl HostStatus {
    fn new(host: Tool, status: Status, installed_version: Option<String>) -> Self {
        Self {
            host,
            status,
            installed_version,
            transport: None,
            transport_changed: false,
            switch_held: false,
            enabled_for_update: true,
            message: None,
            kept: Vec::new(),
            removable: false,
            connector_removed: false,
        }
    }

    /// Records how Orka connects Codex or Claude Code on the current service.
    fn with_transport(mut self, transports: &Transports) -> Self {
        self.transport = Some(transports.of(self.host).clone());
        self
    }

    fn has_version(&self, version: &Version) -> bool {
        self.installed_version
            .as_deref()
            .and_then(parse_version)
            .is_some_and(|installed| installed.cmp_precedence(version).is_eq())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUpdates {
    bundled_version: String,
    hosts: Vec<HostStatus>,
    /// The assistants the person signs out of Orka in themselves since the
    /// last change of account or service, until they say they're done.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sign_outs: Vec<Tool>,
}

/// What signing an assistant out of Orka, after the person changed account
/// or service, came to.
#[derive(Debug, PartialEq)]
enum SignOut {
    /// It held no sign-in of Orka's: it isn't installed, or it doesn't reach
    /// Orka through the Hosted MCP server Orka set up for it.
    Nothing,
    /// Its own command signed it out.
    Done,
    /// The person signs it out: its command failed or couldn't run, or it has
    /// none.
    Left,
}

struct Assistant {
    tool: Tool,
    binary: Option<PathBuf>,
}

#[derive(PartialEq)]
enum Marketplace {
    Unregistered,
    Local,
    Other,
}

enum PluginAction {
    Install,
    Update,
}

impl Assistant {
    fn transport_record(&self, root: &Path) -> PathBuf {
        root.join(match self.tool {
            Tool::Codex => ".codex-transport",
            Tool::Claude => ".claude-transport",
            Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
        })
    }

    /// The recorded transport's key. An install from before transports were
    /// recorded has the local connector. `None` means the record can't be read.
    fn recorded_key(&self, root: &Path) -> Option<String> {
        let path = self.transport_record(root);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => fs::read_to_string(path).ok(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Some(Transport::Local.key())
            }
            _ => None,
        }
    }

    fn transport_matches(&self, root: &Path, transports: &Transports) -> bool {
        self.recorded_key(root)
            .is_some_and(|installed| installed == transports.of(self.tool).key())
    }

    /// Whether reaching `transports` moves the assistant between Hosted MCP
    /// and the local connector. A new Hosted MCP address isn't a move: people
    /// sign in the same way. A switch that didn't finish counts as one.
    fn switches(&self, root: &Path, transports: &Transports) -> bool {
        let local = matches!(transports.of(self.tool), Transport::Local);
        match self.recorded_key(root) {
            Some(installed) if installed != "pending" => {
                (installed == Transport::Local.key()) != local
            }
            _ => true,
        }
    }

    fn cli(&self) -> Result<Command> {
        let binary = self.binary.as_ref().ok_or("Assistant CLI unavailable")?;
        let mut command = Command::new(binary);
        session_launcher::native_home(&mut command, self.tool)?;
        command
            .current_dir("/")
            .env("PATH", native::cli_path(binary));
        Ok(command)
    }

    fn command(&self, args: &[&str]) -> Result<Value> {
        let mut command = self.cli()?;
        command.arg("plugin").args(args);
        let output = session_launcher::output(&mut command, Duration::from_secs(12))?;
        if !output.status.success() {
            return Err("Assistant could not manage the plugin".into());
        }
        serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())
    }

    /// The plugins the assistant lists, and the key that holds each one's ID.
    fn plugins(&self) -> Option<(Vec<Value>, &'static str)> {
        let (args, id_key): (&[&str], _) = match self.tool {
            Tool::Codex => (
                &["list", "--marketplace", MARKETPLACE, "--json"],
                "pluginId",
            ),
            Tool::Claude => (&["list", "--json"], "id"),
            Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
        };
        let list = self.command(args).ok()?;
        let entries = match self.tool {
            Tool::Codex => list["installed"].as_array(),
            Tool::Claude => list.as_array(),
            Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
        };
        Some((entries?.clone(), id_key))
    }

    /// Orka's plugin from the local marketplace among the listed `entries`,
    /// installed for the person in Claude Code.
    fn orka_plugin<'a>(&self, entries: &'a [Value], id_key: &str) -> Option<&'a Value> {
        let mut matching = entries.iter().filter(|entry| entry[id_key] == PLUGIN_ID);
        match self.tool {
            Tool::Codex => matching.next(),
            Tool::Claude => matching.find(|entry| entry["scope"] == "user"),
            Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
        }
    }

    /// After the person changes account or service, signs the assistant out
    /// of the `orka` server of Orka's plugin with its own CLI, while Orka's
    /// record says the plugin reaches it through Hosted MCP and the assistant
    /// has the plugin turned on. A move that didn't finish may have left
    /// either connector, so it counts as Hosted MCP.
    fn sign_out_of_orka(&self, root: &Path) -> SignOut {
        if self.binary.is_none()
            || self
                .recorded_key(root)
                .is_some_and(|key| key == Transport::Local.key())
        {
            return SignOut::Nothing;
        }
        // Without the list, or a plugin it doesn't say is turned off, the
        // sign-out itself tells whether it worked.
        if let Some((entries, id_key)) = self.plugins() {
            if !self
                .orka_plugin(&entries, id_key)
                .is_some_and(|entry| entry["enabled"] != false)
            {
                return SignOut::Nothing;
            }
        }
        // Claude Code names a plugin's servers after the plugin.
        let server = match self.tool {
            Tool::Codex => "orka",
            Tool::Claude => "plugin:orka:orka",
            Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
        };
        let signed_out = self
            .cli()
            .ok()
            .and_then(|mut command| {
                command.args(["mcp", "logout", server]);
                session_launcher::output(&mut command, Duration::from_secs(12)).ok()
            })
            .is_some_and(|output| output.status.success());
        if signed_out {
            SignOut::Done
        } else {
            SignOut::Left
        }
    }

    fn inspect(&self, root: &Path, bundled: &Version, source: Option<&Version>) -> HostStatus {
        let mut result = HostStatus::new(self.tool, Status::Unavailable, None);
        if self.binary.is_none() {
            result.status = Status::NotFound;
            return result;
        }
        let Some((entries, id_key)) = self.plugins() else {
            return result;
        };
        let Some(entry) = self.orka_plugin(&entries, id_key) else {
            result.status = if lists_orka(&entries, id_key) {
                Status::ManagedElsewhere
            } else {
                Status::NotInstalled
            };
            return result;
        };
        let Some(version) = entry["version"].as_str().and_then(parse_version) else {
            return result;
        };
        result.installed_version = Some(version.to_string());
        result.enabled_for_update = self.tool != Tool::Codex || entry["enabled"] == true;
        let Some(source) = source else {
            result.status = Status::ManagedElsewhere;
            return result;
        };
        let Ok(owns_install) = self.uses_marketplace(entry, root) else {
            return result;
        };
        if !owns_install {
            result.status = Status::ManagedElsewhere;
        } else if version.cmp_precedence(bundled).is_ge() {
            result.status = Status::UpToDate;
        } else if source.cmp_precedence(bundled).is_gt() {
            result.status = Status::ManagedElsewhere;
        } else if !result.enabled_for_update {
            // Codex's supported install command always enables the plugin.
            result.status = Status::Disabled;
        } else {
            result.status = Status::UpdateAvailable;
        }
        result
    }

    fn inspect_installation(
        &self,
        root: &Path,
        version: &Version,
        source: Option<&Version>,
        blocked: Option<Status>,
    ) -> HostStatus {
        let mut host = self.inspect(root, version, source);
        if host.status == Status::NotInstalled {
            host.status = self
                .install_status(root, blocked)
                .unwrap_or(Status::Unavailable);
        }
        host
    }

    fn install_status(&self, root: &Path, blocked: Option<Status>) -> Result<Status> {
        if matches!(
            blocked,
            Some(Status::AppLocationRequired | Status::DefaultProfileRequired)
        ) {
            return Ok(blocked.unwrap_or(Status::Unavailable));
        }
        if self.marketplace(root)? == Marketplace::Other {
            return Ok(Status::MarketplaceConflict);
        }
        match self.tool {
            Tool::Codex => {
                // The unfiltered list can query the remote catalog. Use it only
                // when checking a possible first install for duplicate plugins.
                let list = self.command(&["list", "--json"])?;
                let entries = list["installed"]
                    .as_array()
                    .ok_or("Couldn’t read installed plugins.")?;
                if lists_orka(entries, "pluginId") {
                    return Ok(Status::ManagedElsewhere);
                }
            }
            Tool::Claude => {
                let output = session_launcher::output(
                    self.cli()?.arg("--version"),
                    Duration::from_secs(12),
                )?;
                let version = String::from_utf8_lossy(&output.stdout);
                let version = version
                    .split_whitespace()
                    .next()
                    .filter(|_| output.status.success())
                    .and_then(parse_version)
                    .ok_or("Couldn’t check the plugin CLI version.")?;
                // Earlier versions cannot report the directory a plugin is loaded from.
                if version.cmp_precedence(&Version::new(2, 1, 289)).is_lt() {
                    return Ok(Status::HostUpdateRequired);
                }
            }
            Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
        }
        Ok(blocked.unwrap_or(Status::NotInstalled))
    }

    fn marketplace(&self, root: &Path) -> Result<Marketplace> {
        let list = self.command(&["marketplace", "list", "--json"])?;
        let markets = match self.tool {
            Tool::Codex => list["marketplaces"].as_array(),
            Tool::Claude => list.as_array(),
            Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
        }
        .ok_or("Couldn’t read configured marketplaces.")?;
        let mut matching = markets
            .iter()
            .filter(|market| market["name"] == MARKETPLACE);
        let Some(market) = matching.next() else {
            return Ok(Marketplace::Unregistered);
        };
        let local = match self.tool {
            Tool::Codex => {
                market["marketplaceSource"]["sourceType"] == "local"
                    && same_path(&market["marketplaceSource"]["source"], root)
                    && same_path(&market["root"], root)
            }
            Tool::Claude => {
                market["source"] == "directory"
                    && same_path(&market["path"], root)
                    && same_path(&market["installLocation"], root)
            }
            Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
        };
        Ok(if local && matching.next().is_none() {
            Marketplace::Local
        } else {
            Marketplace::Other
        })
    }

    fn uses_marketplace(&self, entry: &Value, root: &Path) -> Result<bool> {
        let source = root.join(PLUGIN_PATH);
        let uses_source = match self.tool {
            Tool::Codex => {
                entry["source"]["source"] == "local" && same_path(&entry["source"]["path"], &source)
            }
            Tool::Claude => same_path(&entry["readFromFolder"], &source),
            Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
        };
        Ok(uses_source && self.marketplace(root)? == Marketplace::Local)
    }

    fn apply(
        &self,
        root: &Path,
        version: &Version,
        action: PluginAction,
        transports: &Transports,
    ) -> HostStatus {
        let args: &[&str] = match (self.tool, &action) {
            (Tool::Codex, _) => &["add", PLUGIN_ID, "--json"],
            (Tool::Claude, PluginAction::Install) => {
                &["install", PLUGIN_ID, "--scope", "user", "--json"]
            }
            (Tool::Claude, PluginAction::Update) => {
                &["update", PLUGIN_ID, "--scope", "user", "--json"]
            }
            (Tool::Pi | Tool::OpenCode | Tool::Antigravity, _) => unreachable!(),
        };
        let record = self.transport_record(root);
        let transport_changed = !self.transport_matches(root, transports);
        let switched = transport_changed && self.switches(root, transports);
        // The marketplace package may already contain the new URL even when
        // the host keeps its old copy. Leave a retryable marker across both
        // failures and process exits. A matching version cannot clear it.
        if transport_changed && db::atomic(&record, b"pending").is_err() {
            return HostStatus::new(self.tool, Status::Error, None);
        }
        let command = self.command(args);
        let mut status = self.inspect(root, version, local_source_version(root).as_ref());
        if transport_changed
            && (command.is_err()
                || status.status != Status::UpToDate
                || db::atomic(&record, transports.of(self.tool).key().as_bytes()).is_err())
        {
            status.status = match action {
                PluginAction::Install => Status::InstallError,
                PluginAction::Update => Status::Error,
            };
            return status;
        }
        status.status = match (action, status.status) {
            (PluginAction::Install, Status::UpToDate) => Status::Installed,
            (PluginAction::Install, Status::NotInstalled | Status::Unavailable) => {
                Status::InstallError
            }
            (PluginAction::Install, other) => other,
            (PluginAction::Update, Status::UpToDate) => Status::Updated,
            (PluginAction::Update, _) => Status::Error,
        };
        status.transport_changed = switched && status.status == Status::Updated;
        status
    }
}

fn lists_orka(entries: &[Value], id_key: &str) -> bool {
    entries.iter().any(|entry| {
        entry[id_key]
            .as_str()
            .is_some_and(|id| id.starts_with("orka@"))
    })
}

fn same_path(value: &Value, expected: &Path) -> bool {
    value
        .as_str()
        .filter(|path| Path::new(path).is_absolute())
        .and_then(|path| fs::canonicalize(path).ok())
        .zip(fs::canonicalize(expected).ok())
        .is_some_and(|(actual, expected)| actual == expected)
}

fn json_file(path: &Path) -> Option<Value> {
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn parse_version(version: &str) -> Option<Version> {
    (version.len() <= 64)
        .then(|| Version::parse(version).ok())
        .flatten()
}

fn plugin_version(manifest: &Value) -> Option<Version> {
    if manifest["name"] != "orka" {
        return None;
    }
    parse_version(manifest["version"].as_str()?)
}

fn bundle() -> Result<(ZipArchive<Cursor<&'static [u8]>>, Version)> {
    const ERROR: &str =
        "The Thencee plugin package is unavailable. Reinstall Thencee and try again.";
    let mut archive = ZipArchive::new(Cursor::new(BUNDLE)).map_err(|_| ERROR)?;
    let manifest = archive
        .by_name("orka/.codex-plugin/plugin.json")
        .map_err(|_| ERROR)?;
    let manifest = serde_json::from_reader(manifest).map_err(|_| ERROR)?;
    let version = plugin_version(&manifest).ok_or(ERROR)?;
    Ok((archive, version))
}

fn supported_catalog(catalog: &Value) -> bool {
    if catalog["name"] != MARKETPLACE {
        return false;
    }
    let Some(entries) = catalog["plugins"].as_array() else {
        return false;
    };
    let mut matching = entries.iter().filter(|entry| entry["name"] == "orka");
    let Some(entry) = matching.next().and_then(Value::as_object) else {
        return false;
    };
    // Only migrate a plain local Orka entry. Host options such as commands,
    // overrides and command sources belong to their original marketplace.
    matching.next().is_none()
        && entry
            .keys()
            .all(|key| matches!(key.as_str(), "name" | "source" | "description" | "version"))
        && entry.get("source").and_then(Value::as_str) == Some("./plugins/orka")
}

fn local_source_version(root: &Path) -> Option<Version> {
    let plugins = root.join("plugins");
    let source = root.join(PLUGIN_PATH);
    if [root, &plugins, &source]
        .iter()
        .any(|path| !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir()))
    {
        return None;
    }
    let mut found_catalog = false;
    for catalog in CATALOGS {
        let path = root.join(catalog);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) if json_file(&path).as_ref().is_some_and(supported_catalog) => {
                found_catalog = true;
            }
            _ => return None,
        }
    }
    if !found_catalog {
        return None;
    }
    let codex_manifest = json_file(&source.join(CODEX_MANIFEST))?;
    let codex = plugin_version(&codex_manifest)?;
    let claude = plugin_version(&json_file(&source.join(CLAUDE_MANIFEST))?)?;
    (standard_bridge(&source, &codex_manifest) && codex == claude).then_some(codex)
}

fn standard_bridge(source: &Path, codex_manifest: &Value) -> bool {
    let server = |command: &str| serde_json::json!({"mcpServers": {"orka": {"command": command, "args": ["--orka-plugin"]}}});
    let hosted = |manifest: &Value, claude: bool| {
        manifest["mcpServers"]["orka"]["url"]
            .as_str()
            .and_then(|url| db::validate_url(url).ok())
            .filter(|url| *manifest == hosted_manifest(url, claude))
    };
    let Some(claude) = json_file(&source.join(CLAUDE_MCP)) else {
        return false;
    };
    if claude == server(LEGACY_BRIDGE) {
        return true;
    }
    let Some(codex) = json_file(&source.join(CODEX_MCP)) else {
        return false;
    };
    let mut local_codex = server("./libexec/orka-mcp");
    local_codex["mcpServers"]["orka"]["cwd"] = ".".into();
    local_codex["mcpServers"]["orka"]["env_vars"] =
        serde_json::json!(["ORKA_PLUGIN_BIN", "ORKA_PROFILE"]);
    let (claude_url, codex_url) = (hosted(&claude, true), hosted(&codex, false));
    // Each host's manifest runs the local connector, which Linux packages at a
    // fixed path, or names the service's one Hosted MCP endpoint.
    (claude == server(CLAUDE_BRIDGE) || claude_url.is_some())
        && (codex == local_codex || codex == server(LEGACY_BRIDGE) || codex_url.is_some())
        && (claude_url.is_none() || codex_url.is_none() || claude_url == codex_url)
        && codex_manifest["mcpServers"] == CODEX_MCP
}

fn bridge_record(home: &Path, profile: &str) -> PathBuf {
    let state = home.join("Library/Application Support/com.orka.v1");
    if profile == "default" {
        state.join("plugin-bridge")
    } else {
        state.join("profiles").join(profile).join("plugin-bridge")
    }
}

/// Writes the bridge executable path that `libexec/orka-mcp` reads first, so
/// the plugin finds this app wherever it is installed. Best effort, and only
/// for a packaged app the plugin can keep using.
pub fn record_bridge() {
    let executable = crate::updates::executable()
        .ok()
        .filter(|path| path.is_file())
        .or_else(|| std::env::current_exe().ok());
    if let (Ok(home), Some(executable)) = (db::home(), executable) {
        if recordable_bridge(&executable) {
            let _ = write_bridge(&home, profiles::current(), &executable);
        }
    }
}

/// Accepts `Something.app/Contents/MacOS/<bridge>` outside disk images, App
/// Translocation and update leftovers. Dev builds and copies run from a DMG
/// would leave a path that stops working.
fn recordable_bridge(executable: &Path) -> bool {
    let Some(path) = executable.to_str().filter(|_| executable.is_absolute()) else {
        return false;
    };
    let mut parts = executable.iter().rev().skip(1);
    matches!(
        executable.file_name().and_then(|name| name.to_str()),
        Some("portable-workspace-mac" | "orka-desktop")
    ) && parts.next() == Some("MacOS".as_ref())
        && parts.next() == Some("Contents".as_ref())
        && parts
            .next()
            .and_then(|app| app.to_str())
            .is_some_and(|app| app.len() > 4 && app.ends_with(".app"))
        && !path.starts_with("/Volumes/")
        && !path.contains("/AppTranslocation/")
        && !executable
            .iter()
            .any(|part| part == "com.orka.updates" || part == "..")
}

fn write_bridge(home: &Path, profile: &str, executable: &Path) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::DirBuilderExt};
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
    let line = executable
        .to_str()
        .filter(|path| executable.is_absolute() && !path.contains(['\n', '\r', '\0']))
        .ok_or_else(invalid)?;
    let record = bridge_record(home, profile);
    let parent = record.parent().ok_or_else(invalid)?;
    // Create missing directories below home, refusing any symlink on the way.
    let mut directory = home.to_path_buf();
    for part in parent.strip_prefix(home).map_err(|_| invalid())? {
        directory.push(part);
        match fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(invalid()),
            Err(_) => fs::DirBuilder::new().mode(0o700).create(&directory)?,
        }
    }
    let contents = format!("{line}\n");
    if fs::symlink_metadata(&record).is_ok_and(|metadata| metadata.is_file())
        && fs::read(&record).is_ok_and(|current| current == contents.as_bytes())
    {
        return Ok(());
    }
    // NamedTempFile is created 0600 with O_EXCL; rename replaces a symlink
    // at the target instead of following it.
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(contents.as_bytes())?;
    file.persist(&record).map_err(|error| error.error)?;
    Ok(())
}

fn packaged_install_blocked() -> Option<Status> {
    if crate::profiles::current() != "default" {
        return Some(Status::DefaultProfileRequired);
    }
    let Ok((mut archive, _)) = bundle() else {
        return Some(Status::Unavailable);
    };
    let Some(manifest) = archive
        .by_name("orka/.mcp.json")
        .ok()
        .and_then(|file| serde_json::from_reader::<_, Value>(file).ok())
    else {
        return Some(Status::Unavailable);
    };
    let command = &manifest["mcpServers"]["orka"]["command"];
    let Some(path) = command.as_str().map(Path::new) else {
        return Some(Status::Unavailable);
    };
    // The resolver can locate a packaged app, but it deliberately skips
    // transient copies such as a mounted installer.
    let usable_location = crate::updates::executable().is_ok_and(|running| {
        if path.is_absolute() {
            same_path(command, &running)
        } else {
            running.is_file() && recordable_bridge(&running)
        }
    });
    if !usable_location {
        return Some(Status::AppLocationRequired);
    }
    None
}

fn package_matches_bundle(
    root: &Path,
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    transports: &Transports,
) -> bool {
    let mut files = 0;
    for entry in walkdir::WalkDir::new(root.join(PLUGIN_PATH)).follow_root_links(false) {
        let Ok(entry) = entry else { return false };
        if entry.file_type().is_file() {
            files += 1;
            if files > archive.len() {
                return false;
            }
        } else if !entry.file_type().is_dir() {
            return false;
        }
    }
    let mut bundled_files = 0;
    for index in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(index) else {
            return false;
        };
        if entry.is_dir() {
            continue;
        }
        let Some(name) = entry.enclosed_name() else {
            return false;
        };
        let path = root.join("plugins").join(&name);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            return false;
        };
        let mut bundled = Vec::new();
        if !metadata.is_file()
            || entry
                .unix_mode()
                .is_some_and(|mode| metadata.permissions().mode() & 0o111 != mode & 0o111)
        {
            return false;
        }
        let matches = if let Some(expected) = transports.manifest(&name) {
            json_file(&path) == Some(expected)
        } else {
            metadata.len() == entry.size()
                && entry.read_to_end(&mut bundled).is_ok()
                && fs::read(path).is_ok_and(|installed| installed == bundled)
        };
        if !matches {
            return false;
        }
        bundled_files += 1;
    }
    files == bundled_files
}

fn package_install_blocked(
    root: &Path,
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    version: &Version,
    source: Option<&Version>,
    transports: &Transports,
) -> Option<Status> {
    match source {
        None if path_missing(root) => None,
        None => Some(Status::Unavailable),
        Some(source) if source.cmp_precedence(version).is_gt() => Some(Status::NewerPackage),
        Some(_) if package_matches_bundle(root, archive, transports) => None,
        Some(_) => Some(Status::PackageUpdateRequired),
    }
}

fn path_missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

#[derive(Clone, Copy)]
enum DirectoryRename {
    ReplaceAtomically,
    RequireNew,
}

#[cfg(target_os = "macos")]
fn rename_directory(left: &Path, right: &Path, operation: DirectoryRename) -> std::io::Result<()> {
    let left = CString::new(left.as_os_str().as_bytes())?;
    let right = CString::new(right.as_os_str().as_bytes())?;
    let result = unsafe {
        let flags = match operation {
            DirectoryRename::ReplaceAtomically => libc::RENAME_SWAP,
            DirectoryRename::RequireNew => libc::RENAME_EXCL,
        };
        libc::renamex_np(left.as_ptr(), right.as_ptr(), flags)
    };
    if result != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn rename_directory(left: &Path, right: &Path, operation: DirectoryRename) -> std::io::Result<()> {
    let flags = match operation {
        DirectoryRename::ReplaceAtomically => libc::RENAME_EXCHANGE,
        DirectoryRename::RequireNew => libc::RENAME_NOREPLACE,
    };
    crate::linux_platform::rename_directory(left, right, flags)
}

fn stage_package(
    root: &Path,
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    version: &Version,
    transports: &Transports,
) -> Result<()> {
    const ERROR: &str = "Couldn’t prepare the Thencee plugin. Check that the local marketplace is writable and try again.";
    let staged = tempfile::tempdir_in(root).map_err(|_| ERROR)?;
    extract_package(archive, staged.path(), transports).map_err(|_| ERROR)?;
    if !local_source_version(root).is_some_and(|source| source.cmp_precedence(version).is_le()) {
        return Err(
            "The local Thencee marketplace changed. Reopen Connections and try again.".into(),
        );
    }
    // Keep a complete package at the registered path if Orka stops mid-update.
    rename_directory(
        &staged.path().join("orka"),
        &root.join(PLUGIN_PATH),
        DirectoryRename::ReplaceAtomically,
    )
    .map_err(|_| ERROR)?;
    Ok(())
}

fn extract_package(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    directory: &Path,
    transports: &Transports,
) -> Result<()> {
    archive
        .extract(directory)
        .map_err(|error| error.to_string())?;
    for name in ["orka/.mcp.json", "orka/.codex-plugin/mcp.json"] {
        if let Some(manifest) = transports.manifest(Path::new(name)) {
            fs::write(directory.join(name), manifest.to_string())
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn lock_marketplace(root: &Path) -> Result<File> {
    if !fs::symlink_metadata(root).is_ok_and(|metadata| metadata.is_dir()) {
        return Err("The local Thencee marketplace changed.".into());
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(root.join(".orka-plugin-update.lock"))
        .map_err(|_| "Couldn’t open the Thencee plugin manager. Check that the local marketplace is writable and try again.")?;
    FileExt::try_lock_exclusive(&lock)
        .map_err(|_| "A Thencee plugin change is already running. Try again in a moment.")?;
    Ok(lock)
}

fn ensure_legacy_catalog(root: &Path) -> Result<()> {
    const ERROR: &str = "Couldn’t create the local Thencee marketplace catalog.";
    let catalog = root.join(CATALOGS[0]);
    let directory = catalog.parent().ok_or(ERROR)?;
    if path_missing(directory) {
        match fs::create_dir(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(ERROR.into()),
        }
    }
    if !fs::symlink_metadata(directory).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(ERROR.into());
    }
    if json_file(&catalog).as_ref().is_some_and(supported_catalog) {
        return Ok(());
    }
    let mut staged = tempfile::NamedTempFile::new_in(directory).map_err(|_| ERROR)?;
    serde_json::to_writer(
        &mut staged,
        &serde_json::json!({
            "name": MARKETPLACE,
            "owner": {"name": "Orka"},
            "plugins": [{"name": "orka", "source": "./plugins/orka"}]
        }),
    )
    .map_err(|_| ERROR)?;
    staged.persist_noclobber(catalog).map_err(|_| ERROR)?;
    Ok(())
}

fn create_marketplace(
    root: &Path,
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    transports: &Transports,
) -> Result<()> {
    const ERROR: &str = "Couldn’t prepare the local Thencee marketplace.";
    let parent = root.parent().ok_or(ERROR)?;
    fs::create_dir_all(parent).map_err(|_| ERROR)?;
    let staged = tempfile::tempdir_in(parent).map_err(|_| ERROR)?;
    let staged_root = staged.path().join("marketplace");
    let plugins = staged_root.join("plugins");
    fs::create_dir_all(&plugins).map_err(|_| ERROR)?;
    extract_package(archive, &plugins, transports).map_err(|_| ERROR)?;
    ensure_legacy_catalog(&staged_root)?;
    match rename_directory(&staged_root, root, DirectoryRename::RequireNew) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err(ERROR.into()),
    }
}

fn install_plugin(
    root: &Path,
    assistant: &Assistant,
    blocked: Option<Status>,
    transports: &Transports,
) -> Result<HostStatus> {
    let (mut archive, version) = bundle()?;
    let source = local_source_version(root);
    let reason = blocked.or_else(|| {
        package_install_blocked(root, &mut archive, &version, source.as_ref(), transports)
    });
    let status = assistant.inspect_installation(root, &version, source.as_ref(), reason);
    if status.status != Status::NotInstalled {
        return Ok(status);
    }
    if source.is_none() {
        create_marketplace(root, &mut archive, transports)?;
    }
    let _lock = lock_marketplace(root)?;
    let source = local_source_version(root).ok_or("The local Thencee marketplace changed.")?;
    let reason = package_install_blocked(root, &mut archive, &version, Some(&source), transports);
    let current = assistant.inspect_installation(root, &version, Some(&source), reason);
    if current.status != Status::NotInstalled {
        return Ok(current);
    }
    if assistant.tool == Tool::Claude {
        ensure_legacy_catalog(root)?;
    }
    let marketplace = match assistant.marketplace(root)? {
        Marketplace::Unregistered => {
            let path = root
                .to_str()
                .ok_or("The local Thencee marketplace path is invalid.")?;
            let _result = assistant.command(&["marketplace", "add", path, "--json"]);
            assistant.marketplace(root)?
        }
        registered => registered,
    };
    if marketplace != Marketplace::Local {
        return Ok(HostStatus {
            status: if marketplace == Marketplace::Other {
                Status::MarketplaceConflict
            } else {
                Status::InstallError
            },
            ..current
        });
    }
    Ok(assistant.apply(root, &version, PluginAction::Install, transports))
}

fn check_or_update(
    root: &Path,
    assistants: &[Assistant; 2],
    update: bool,
    blocked: Option<Status>,
    transports: &Transports,
) -> Result<PluginUpdates> {
    let (mut archive, version) = bundle()?;
    let update = update && blocked != Some(Status::DefaultProfileRequired);
    let mut source = local_source_version(root);
    let _lock = if update
        && source
            .as_ref()
            .is_some_and(|source| source.cmp_precedence(&version).is_le())
    {
        let lock = lock_marketplace(root)?;
        source = local_source_version(root);
        Some(lock)
    } else {
        None
    };
    let reason = blocked.or_else(|| {
        package_install_blocked(root, &mut archive, &version, source.as_ref(), transports)
    });
    let mut hosts: Vec<_> = assistants
        .iter()
        .map(|assistant| assistant.inspect_installation(root, &version, source.as_ref(), reason))
        .collect();
    if matches!(
        reason,
        None | Some(Status::PackageUpdateRequired | Status::AppLocationRequired)
    ) {
        let held = reason == Some(Status::AppLocationRequired);
        let mut package_held = false;
        for (assistant, host) in assistants.iter().zip(&mut hosts) {
            let current = host.status == Status::UpToDate && host.has_version(&version);
            let outdated =
                held && matches!(host.status, Status::UpdateAvailable | Status::Disabled);
            if (current || outdated) && !assistant.transport_matches(root, transports) {
                package_held |= held;
                host.status = if !host.enabled_for_update {
                    Status::Disabled
                } else if held {
                    // The package still holds a local connector, which can't
                    // find this copy of the app. Switching waits until it moves.
                    Status::AppLocationRequired
                } else {
                    Status::UpdateAvailable
                };
                host.switch_held = host.status == Status::AppLocationRequired
                    && assistant.switches(root, transports);
            }
        }
        // Both hosts read one package, so updating either would also switch
        // the held one.
        if package_held {
            for host in &mut hosts {
                if host.status == Status::UpdateAvailable {
                    host.status = Status::AppLocationRequired;
                }
            }
        }
    }
    if update
        && hosts.iter().any(|host| {
            matches!(
                host.status,
                Status::UpdateAvailable | Status::PackageUpdateRequired
            )
        })
    {
        stage_package(root, &mut archive, &version, transports)?;
        for (assistant, host) in assistants.iter().zip(&mut hosts) {
            if host.status == Status::PackageUpdateRequired {
                *host = assistant.inspect_installation(root, &version, Some(&version), blocked);
            }
            if host.status == Status::UpdateAvailable {
                let current =
                    assistant.inspect(root, &version, local_source_version(root).as_ref());
                *host = match current.status {
                    Status::UpToDate
                        if current.has_version(&version)
                            && !assistant.transport_matches(root, transports) =>
                    {
                        if current.enabled_for_update {
                            assistant.apply(root, &version, PluginAction::Update, transports)
                        } else {
                            HostStatus {
                                status: Status::Disabled,
                                ..current
                            }
                        }
                    }
                    Status::UpdateAvailable => {
                        assistant.apply(root, &version, PluginAction::Update, transports)
                    }
                    Status::UpToDate => HostStatus {
                        status: Status::Updated,
                        ..current
                    },
                    Status::Unavailable => HostStatus {
                        status: Status::Error,
                        ..current
                    },
                    _ => current,
                };
            }
        }
    }
    Ok(PluginUpdates {
        bundled_version: version.to_string(),
        hosts: hosts
            .into_iter()
            .map(|host| host.with_transport(transports))
            .collect(),
        sign_outs: Vec::new(),
    })
}

fn marketplace_root() -> Result<PathBuf> {
    Ok(db::home()?.join(".local/share/orka/plugin-marketplace"))
}

/// An assistant's row without the service, which Orka needs to tell which
/// connector the assistant should have.
fn disconnected(tool: Tool) -> HostStatus {
    let mut host = HostStatus::new(tool, Status::Unavailable, None);
    host.message = Some("Connect to your Thencee service and try again.".into());
    host
}

/// Checks or updates an assistant Orka sets up globally, with the connector
/// the service asks for. Without the service, the row still shows the
/// installed version and offers Remove, which needs no service.
fn check_global<A: global::Assistant>(
    current: fn(Transport) -> Result<A>,
    update: bool,
    blocked: Option<Status>,
    transports: Option<&Transports>,
) -> HostStatus {
    let Some(transports) = transports else {
        let mut host = disconnected(A::TOOL);
        if let Ok(assistant) = current(Transport::Local) {
            let found = assistant.inspect(None);
            host.installed_version = found.installed_version;
            host.removable = found.removable;
        }
        return host;
    };
    match current(transports.setup(A::TOOL).clone()) {
        Ok(assistant) => assistant.check_or_update(update, blocked),
        Err(_) => HostStatus::new(A::TOOL, Status::Unavailable, None),
    }
}

fn plugin_updates(update: bool, transports: Option<&Transports>) -> Result<PluginUpdates> {
    let root = marketplace_root()?;
    let assistants =
        [(Tool::Codex, "codex"), (Tool::Claude, "claude")].map(|(tool, binary)| Assistant {
            tool,
            binary: native::binary(binary).ok(),
        });
    let blocked = packaged_install_blocked();
    let mut updates = match transports {
        Some(transports) => check_or_update(
            &root,
            &assistants,
            update,
            transports.install_blocked(blocked),
            transports,
        )?,
        None => PluginUpdates {
            bundled_version: bundle()?.1.to_string(),
            hosts: assistants
                .iter()
                .map(|assistant| disconnected(assistant.tool))
                .collect(),
            sign_outs: Vec::new(),
        },
    };
    updates.hosts.extend([
        check_global(opencode::OpenCode::current, update, blocked, transports),
        check_global(pi::Pi::current, update, blocked, transports),
        check_global(
            antigravity::Antigravity::current,
            update,
            blocked,
            transports,
        ),
    ]);
    updates.sign_outs = pending_sign_outs();
    Ok(updates)
}

/// The connector the service at `origin` asks each assistant for, read
/// before Orka switches to it. None while it can't be reached.
pub(crate) async fn advertised_by(origin: &str) -> Option<Transports> {
    let instance = crate::host::get().capabilities(origin.into()).await.ok()?;
    Some(Transports::advertised(&instance))
}

/// The assistants Orka signs out of its Hosted MCP server, in the order
/// Settings lists them.
const ASSISTANTS: [Tool; 5] = [
    Tool::Codex,
    Tool::Claude,
    Tool::OpenCode,
    Tool::Pi,
    Tool::Antigravity,
];

/// Held while the record of the assistants to sign out is read and written.
static SIGN_OUTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The assistants a newly chosen service moved.
#[derive(Default)]
pub(crate) struct Moved {
    moving: Vec<Tool>,
}

/// Moves each assistant whose recorded connector `next`, the connectors a
/// newly chosen service asks for, changes, as Update does, so its caller
/// holds the lock Update holds. Each one first signs out, so that the
/// service left keeps no sign-in of it. A move that fails stays for Update
/// in Settings. Orka reads its own records first, so a change that moves
/// nothing runs no assistant CLI.
pub(crate) fn move_assistants(next: &Transports) -> Moved {
    if profiles::current() != "default" {
        return Moved::default();
    }
    move_each(next, packaged_install_blocked())
}

/// Moves each assistant as `move_assistants` does, or holds it for the
/// reason `blocked` gives. A sign-out that fails here asks nothing of the
/// person: after the move, the command Settings would name reaches only the
/// new connector, which `account_changed` signs out. The service left keeps
/// that sign-in until the assistant moves back to it, which signs it out.
fn move_each(next: &Transports, blocked: Option<Status>) -> Moved {
    let moving = moving_assistants(next);
    sign_out_assistants(&moving);
    if let Ok(root) = marketplace_root() {
        // Codex and Claude Code read one package. One whose connector stays
        // is checked as if its CLI were absent, so it isn't updated.
        let assistants =
            [(Tool::Codex, "codex"), (Tool::Claude, "claude")].map(|(tool, binary)| Assistant {
                tool,
                binary: native::binary(binary)
                    .ok()
                    .filter(|_| moving.contains(&tool)),
            });
        if assistants
            .iter()
            .any(|assistant| assistant.binary.is_some())
        {
            let _ = check_or_update(
                &root,
                &assistants,
                true,
                next.install_blocked(blocked),
                next,
            );
        }
    }
    if moving.contains(&Tool::OpenCode) {
        move_global(opencode::OpenCode::current, next, blocked);
    }
    if moving.contains(&Tool::Pi) {
        move_global(pi::Pi::current, next, blocked);
    }
    if moving.contains(&Tool::Antigravity) {
        move_global(antigravity::Antigravity::current, next, blocked);
    }
    Moved { moving }
}

/// Runs after the person changes account or service, so that each
/// assistant's next call to Orka asks for sign-in and its consent shows the
/// account signed in then. Each assistant that `moved` signs out again at
/// its new connector, and every assistant does when an account the
/// assistants acted for is left. Settings keeps each one the person signs
/// out in themselves until they're done. Orka sets the assistants up for the
/// default profile only, so in another profile this changes nothing.
pub(crate) fn account_changed(moved: Moved, account_left: bool) {
    if profiles::current() != "default" {
        return;
    }
    let after: &[Tool] = if account_left {
        &ASSISTANTS
    } else {
        &moved.moving
    };
    if let Err(error) = record_sign_outs(&sign_out_assistants(after)) {
        eprintln!("Thencee couldn’t record the assistants to sign out: {error}");
    }
}

/// Signs each of `tools` out of Orka with its own command, where Orka set it
/// up to reach its Hosted MCP server. The assistants share nothing, so they
/// sign out side by side, and one whose CLI is slow holds up none of the
/// others.
fn sign_out_assistants(tools: &[Tool]) -> Vec<(Tool, SignOut)> {
    let root = marketplace_root().ok();
    let sign_out = |tool: Tool| {
        let plugin = |binary| {
            root.as_deref().map_or(SignOut::Nothing, |root| {
                Assistant {
                    tool,
                    binary: native::binary(binary).ok(),
                }
                .sign_out_of_orka(root)
            })
        };
        match tool {
            Tool::Codex => plugin("codex"),
            Tool::Claude => plugin("claude"),
            Tool::OpenCode => sign_out_global(opencode::config_dir(), opencode::OpenCode::current),
            Tool::Pi => sign_out_global(crate::pi_sessions::agent_directory(), pi::Pi::current),
            Tool::Antigravity => {
                sign_out_global(antigravity::config_dir(), antigravity::Antigravity::current)
            }
        }
    };
    std::thread::scope(|scope| {
        let signing_out: Vec<_> = tools
            .iter()
            .map(|&tool| (tool, scope.spawn(move || sign_out(tool))))
            .collect();
        signing_out
            .into_iter()
            // One that failed unexpectedly is left to the person.
            .map(|(tool, thread)| (tool, thread.join().unwrap_or(SignOut::Left)))
            .collect()
    })
}

/// The assistants whose connector `next` changes, read from Orka's own
/// records, so that finding none runs no assistant CLI.
fn moving_assistants(next: &Transports) -> Vec<Tool> {
    let mut moving = Vec::new();
    // Codex and Claude Code can have Orka's plugin only from its package.
    if let Some(root) = marketplace_root()
        .ok()
        .filter(|root| local_source_version(root).is_some())
    {
        for tool in [Tool::Codex, Tool::Claude] {
            let assistant = Assistant { tool, binary: None };
            if !assistant.transport_matches(&root, next) {
                moving.push(tool);
            }
        }
    }
    for (tool, moves) in [
        (
            Tool::OpenCode,
            global_moves::<opencode::OpenCode>(opencode::config_dir(), next),
        ),
        (
            Tool::Pi,
            global_moves::<pi::Pi>(crate::pi_sessions::agent_directory(), next),
        ),
        (
            Tool::Antigravity,
            global_moves::<antigravity::Antigravity>(antigravity::config_dir(), next),
        ),
    ] {
        if moves {
            moving.push(tool);
        }
    }
    moving
}

/// Whether Orka set up an assistant on this Mac, which a change of service
/// can move. It sets them up for the default profile only.
pub(crate) fn assistants_set_up() -> bool {
    fn recorded<A: global::Assistant>(folder: Result<PathBuf>) -> bool {
        folder.is_ok_and(|folder| folder.join(A::SIDECAR).exists())
    }
    profiles::current() == "default"
        && (marketplace_root().is_ok_and(|root| local_source_version(&root).is_some())
            || recorded::<opencode::OpenCode>(opencode::config_dir())
            || recorded::<pi::Pi>(crate::pi_sessions::agent_directory())
            || recorded::<antigravity::Antigravity>(antigravity::config_dir()))
}

/// Whether Orka set up the assistant in `folder` with another connector than
/// `next` asks for: the Hosted MCP URL its sidecar records, or none for the
/// local connector.
fn global_moves<A: global::Assistant>(folder: Result<PathBuf>, next: &Transports) -> bool {
    let Ok(folder) = folder else {
        return false;
    };
    let sidecar = folder.join(A::SIDECAR);
    let asked = match next.setup(A::TOOL) {
        Transport::Hosted(url) => Some(url.clone()),
        Transport::Local => None,
    };
    sidecar.exists() && global::hosted_url(&sidecar) != asked
}

/// Updates an assistant Orka sets up globally to the connector `next` asks
/// for.
fn move_global<A: global::Assistant>(
    current: fn(Transport) -> Result<A>,
    next: &Transports,
    blocked: Option<Status>,
) {
    if let Ok(assistant) = current(next.setup(A::TOOL).clone()) {
        assistant.check_or_update(true, blocked);
    }
}

/// Signs an assistant Orka sets up globally, in `folder`, out of Orka, as
/// `Assistant::sign_out_of_orka` describes, once its sidecar records a Hosted
/// MCP URL. Only then does Orka read the setup, which can run the CLI. One
/// whose setup Orka can't read may still be signed in, so it is left to the
/// person.
fn sign_out_global<A: global::Assistant>(
    folder: Result<PathBuf>,
    current: fn(Transport) -> Result<A>,
) -> SignOut {
    let Some(url) = folder
        .ok()
        .and_then(|folder| global::hosted_url(&folder.join(A::SIDECAR)))
    else {
        return SignOut::Nothing;
    };
    current(Transport::Hosted(url)).map_or(SignOut::Left, |assistant| assistant.sign_out_of_orka())
}

/// Where Settings keeps the assistants the person signs out of Orka in.
fn sign_outs_path() -> Result<PathBuf> {
    Ok(db::root()?.join("assistant-sign-outs.json"))
}

/// What Settings keeps of the assistants the person signs out of Orka in.
#[derive(Default, Serialize, Deserialize)]
struct SignOuts {
    /// Each one, until the person says they're done.
    assistants: Vec<Tool>,
    /// The change of account or service that last left one to the person,
    /// until a notice has shown it, so they hear of each change once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    notice: Option<String>,
}

fn sign_outs() -> SignOuts {
    sign_outs_path()
        .ok()
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The assistants the person signs out of Orka in themselves, until they say
/// they're done.
fn pending_sign_outs() -> Vec<Tool> {
    sign_outs().assistants
}

/// Settles each assistant a change of account or service `reached` by what
/// came of it, and keeps the others the person still signs out.
fn record_sign_outs(reached: &[(Tool, SignOut)]) -> Result<()> {
    if reached.is_empty() {
        return Ok(());
    }
    let _record = SIGN_OUTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut record = sign_outs();
    record
        .assistants
        .retain(|tool| !reached.iter().any(|(reached, _)| reached == tool));
    let left: Vec<Tool> = reached
        .iter()
        .filter(|(_, signed_out)| *signed_out == SignOut::Left)
        .map(|(tool, _)| *tool)
        .collect();
    if !left.is_empty() {
        record.notice = Some(Uuid::new_v4().to_string());
    }
    record.assistants.extend(left);
    record
        .assistants
        .sort_by_key(|tool| ASSISTANTS.iter().position(|assistant| assistant == tool));
    record.assistants.dedup();
    save_sign_outs(&record)
}

fn save_sign_outs(record: &SignOuts) -> Result<()> {
    let path = sign_outs_path()?;
    if !record.assistants.is_empty() {
        let bytes = serde_json::to_vec(record).map_err(|error| error.to_string())?;
        return db::atomic(&path, &bytes);
    }
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}

/// The change that last left assistants to the person and each one they
/// still sign out in, until a notice has shown them.
pub(crate) fn sign_out_notice() -> Option<(String, Vec<Tool>)> {
    let SignOuts { assistants, notice } = sign_outs();
    notice
        .filter(|_| !assistants.is_empty())
        .map(|id| (id, assistants))
}

/// Records that the notice of change `id` showed, so it doesn't show again.
/// A later change has its own.
pub(crate) fn sign_out_notice_shown(id: &str) -> Result<()> {
    let _record = SIGN_OUTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut record = sign_outs();
    if record.notice.as_deref() != Some(id) {
        return Ok(());
    }
    record.notice = None;
    save_sign_outs(&record)
}

#[tauri::command]
pub async fn plugin_update_status() -> Result<PluginUpdates> {
    let transports = current_transports()
        .await
        .ok()
        .map(|(_, transports)| transports);
    tauri::async_runtime::spawn_blocking(move || plugin_updates(false, transports.as_ref()))
        .await
        .map_err(|_| "Couldn’t check the Thencee plugin versions.")?
}

#[tauri::command]
pub async fn update_orka_plugins() -> Result<PluginUpdates> {
    let transports = current_transports().await.ok();
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = crate::projects::lock()?;
        let current = db::CacheScope::current()?;
        let transports = match &transports {
            Some((scope, transports)) if *scope == current => Some(transports),
            Some(_) => {
                return Err(
                    "The Thencee account or service changed. Reopen Connections and try again."
                        .into(),
                )
            }
            None => None,
        };
        plugin_updates(true, transports)
    })
    .await
    .map_err(|_| "Couldn’t update the Thencee plugins. Try again.")?
}

#[tauri::command]
pub async fn install_orka_plugin(host: Tool) -> Result<HostStatus> {
    let binary = match host {
        Tool::Codex => Some("codex"),
        Tool::Claude => Some("claude"),
        // OpenCode, Pi and Antigravity are set up globally, and their
        // connector depends on the service like the plugin package's.
        Tool::OpenCode | Tool::Pi | Tool::Antigravity => None,
    };
    let (scope, transports) = current_transports().await?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = crate::projects::lock()?;
        if db::CacheScope::current()? != scope {
            return Err(
                "The Thencee account or service changed. Reopen Connections and try again.".into(),
            );
        }
        let Some(binary) = binary else {
            let blocked = packaged_install_blocked();
            let transport = transports.setup(host).clone();
            return Ok(match host {
                Tool::Pi => pi::Pi::current(transport)?.install(blocked),
                Tool::Antigravity => antigravity::Antigravity::current(transport)?.install(blocked),
                _ => opencode::OpenCode::current(transport)?.install(blocked),
            });
        };
        let assistant = Assistant {
            tool: host,
            binary: native::binary(binary).ok(),
        };
        let blocked = transports.install_blocked(packaged_install_blocked());
        install_plugin(&marketplace_root()?, &assistant, blocked, &transports)
            .map(|status| status.with_transport(&transports))
    })
    .await
    .map_err(|_| "Couldn’t install the Thencee plugin. Try again.")?
}

/// Removes what Orka installed for OpenCode, Pi or Antigravity. Codex and
/// Claude Code manage their plugins themselves.
#[tauri::command]
pub async fn remove_orka_plugin(host: Tool) -> Result<HostStatus> {
    if !matches!(host, Tool::OpenCode | Tool::Pi | Tool::Antigravity) {
        return Err("This assistant does not support plugin removal here.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        // Like installing, removing the one global setup is the default profile's.
        if packaged_install_blocked() == Some(Status::DefaultProfileRequired) {
            return Err("Open the default Thencee profile to remove the plugin.".into());
        }
        match host {
            // Removal is the same whichever connector Orka registered.
            Tool::Antigravity => antigravity::Antigravity::current(Transport::Local)?.remove(),
            Tool::Pi => pi::Pi::current(Transport::Local)?.remove(),
            _ => opencode::OpenCode::current(Transport::Local)?.remove(),
        }
    })
    .await
    .map_err(|_| "Couldn’t remove the Thencee plugin. Try again.")?
}

/// The person is done signing the assistant out of Orka.
#[tauri::command]
pub async fn dismiss_assistant_sign_out(host: Tool) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let _record = SIGN_OUTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut record = sign_outs();
        record.assistants.retain(|tool| *tool != host);
        save_sign_outs(&record)
    })
    .await
    .map_err(|_| "Couldn’t save that. Try again.")?
}

/// Runs a setup operation for an assistant Orka sets up globally, as Settings
/// does, with the connector the configured service asks for, without the
/// packaged app checks, for acceptance runs of a debug build in an isolated
/// home.
#[cfg(debug_assertions)]
fn test_global<A: global::Assistant>(
    operation: &str,
    current: fn(Transport) -> Result<A>,
) -> Result<Value> {
    let status = if operation == "remove" {
        current(Transport::Local)?.remove()?
    } else {
        let (_, transports) = tokio::runtime::Runtime::new()
            .map_err(|e| e.to_string())?
            .block_on(current_transports())?;
        let assistant = current(transports.setup(A::TOOL).clone())?;
        match operation {
            "status" => assistant.inspect(None),
            "install" => assistant.install(None),
            "update" => assistant.check_or_update(true, None),
            _ => return Err(format!("Unknown {} operation", A::WORDS.name)),
        }
    };
    serde_json::to_value(status).map_err(|e| e.to_string())
}

#[cfg(debug_assertions)]
pub fn test_opencode(operation: &str) -> Result<Value> {
    test_global(operation, opencode::OpenCode::current)
}

#[cfg(debug_assertions)]
pub fn test_pi(operation: &str) -> Result<Value> {
    test_global(operation, pi::Pi::current)
}

#[cfg(debug_assertions)]
pub fn test_antigravity(operation: &str) -> Result<Value> {
    test_global(operation, antigravity::Antigravity::current)
}

#[cfg(test)]
#[path = "plugin_update_tests.rs"]
mod tests;
