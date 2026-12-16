//! Orka's setup in an assistant's global folder, shared by OpenCode, Pi and
//! Antigravity: the hook plugin and its `orka-hook.json` sidecar in
//! `<plugins>/orka/`, the workflow skills, and the `orka` connector, which
//! OpenCode's and Pi's own CLIs register and Antigravity's plugin carries.
//!
//! The sidecar records every file Orka wrote with its digest. A file in the
//! way is replaced only when it is Orka's, and removal deletes only unchanged
//! files Orka recorded. A skill folder that differs from Orka's copy and that
//! Orka didn't write, or that changed since, is the person's and stays.
//!
//! The connector is the service's Hosted MCP where the service accepts the
//! assistant, or else this app as its local connector. The sidecar records
//! the Hosted MCP URL Orka registered, so that only Orka's own `orka` entry
//! changes with the service.
use super::{parse_version, HostStatus, SignOut, Status, Transport};
use crate::{
    db::{self, Result},
    native, packages,
    session_launcher::Tool,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, ErrorKind, Read},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};
use zip::ZipArchive;

const BUNDLED_SKILLS: &str = "orka/skills/";

/// One assistant on this Mac and what this Orka installs for it.
pub(super) struct Setup {
    /// A version of the assistant's CLI that loads Orka's plugin. For
    /// Antigravity, whose plugin carries its connector, what Orka found of it:
    /// the CLI, the app, or a folder only Antigravity creates.
    pub cli: Option<PathBuf>,
    /// Only versions too old for Orka's plugin are installed.
    pub outdated: bool,
    /// The assistant's global folder.
    pub folder: PathBuf,
    pub command: String,
    pub profile: String,
    pub version: Version,
    /// What Orka writes, relative to `folder`.
    pub files: BTreeMap<String, Vec<u8>>,
    /// How Orka connects the assistant on the current service.
    pub transport: Transport,
}

/// An `orka` server in an assistant's configuration.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Connector {
    /// A local server: the command and arguments the assistant runs.
    Local(Vec<String>),
    /// A remote server at this URL.
    Hosted(reqwest::Url),
}

impl Connector {
    /// The URL the sidecar records for this connector: a remote server's.
    fn url(&self) -> Option<String> {
        match self {
            Connector::Hosted(url) => Some(url.to_string()),
            Connector::Local(_) => None,
        }
    }

    pub(super) fn hosted(&self) -> bool {
        matches!(self, Connector::Hosted(_))
    }
}

/// How messages name an assistant and Orka's plugin for it.
pub(super) struct Words {
    /// Like "OpenCode".
    pub name: &'static str,
    /// Orka's plugin there, with its article, like "a plugin".
    pub plugin: &'static str,
    /// The oldest release Orka's plugin loads in, like "OpenCode 2.4".
    pub minimum: &'static str,
}

/// The sidecar the plugin reads, plus Orka's record of what it installed.
#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Sidecar {
    command: String,
    profile: String,
    version: String,
    /// Each file Orka wrote, relative to the assistant's folder, with the
    /// SHA-256 of what it wrote.
    #[serde(default)]
    files: BTreeMap<String, String>,
    /// An `orka` connector entry was in place after an install. If it is gone
    /// later, the person deleted it, so Orka leaves it deleted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    connected: bool,
    /// The URL of the remote `orka` server Orka registered, or found in place
    /// as exactly the connector it registers. A remote `orka` server at any
    /// other URL is the person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    /// An update began moving the `orka` entry between Hosted MCP and the
    /// local connector and didn't finish. The update that finishes the move
    /// says that it moved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    switching: bool,
}

impl Sidecar {
    /// Whether Orka's connector was Hosted MCP when Orka last recorded it,
    /// or none before an `orka` entry was in place.
    pub(super) fn hosted(&self) -> Option<bool> {
        self.connected.then_some(self.url.is_some())
    }
}

/// What an install or update writes.
#[derive(Default)]
pub(super) struct Plan {
    /// Each file that differs from Orka's copy: its path relative to the
    /// assistant's folder, the folder Orka may create folders under, and
    /// where it is written.
    writes: Vec<(String, PathBuf, PathBuf)>,
    /// Skill folders, relative to the assistant's folder, left as they are.
    kept: BTreeSet<String>,
}

pub(super) enum Recorded {
    Missing,
    /// A sidecar Orka cannot read, which an update replaces.
    Unreadable,
    Found(Sidecar),
}

impl Recorded {
    pub(super) fn sidecar(&self) -> Option<&Sidecar> {
        match self {
            Recorded::Found(sidecar) => Some(sidecar),
            _ => None,
        }
    }
}

/// What the folder for Orka's plugin holds while Orka has recorded no setup.
pub(super) enum PluginFolder {
    /// Files an earlier Orka setup left, which an install may replace.
    Orkas,
    /// Another plugin under Orka's name, which Orka adds no files to.
    Other(PathBuf),
}

/// What stops an install, update or removal of Orka's setup.
pub(super) enum Problem {
    /// A link or a file where Orka needs a folder.
    NotFolder(PathBuf),
    /// `skills/` or the plugin folder links to a folder that is missing or
    /// that isn't the person's.
    ForeignLink(PathBuf),
    /// `skills/` or the plugin folder links into the second folder, which
    /// another assistant reads.
    SharedLink(PathBuf, PathBuf),
    /// Something other than a regular file where Orka writes a file.
    NotFile(PathBuf),
    /// A plugin under Orka's name that Orka didn't install.
    OtherPlugin(PathBuf),
    CreateFolder(PathBuf),
    Read(PathBuf),
    Write(PathBuf),
    Delete(PathBuf),
    /// The assistant's CLI failed to add the connector.
    Register,
    /// The assistant's CLI ran, but the connector isn't in its configuration.
    Unregistered,
    /// The assistant already reaches the service's Hosted MCP through the
    /// server with this name.
    Duplicate(String),
    /// A remote `orka` server that isn't this Orka's connector, while Orka
    /// has no record of its setup.
    OtherServer,
    /// The assistant's CLI failed to remove the connector.
    Unregister,
    /// The configuration file still has an `orka` server that runs Orka's
    /// local connector, which Hosted MCP replaces.
    LocalConnector(PathBuf),
    Unsupported,
    Package,
    Other(String),
}

impl From<String> for Problem {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

impl Problem {
    /// What Settings shows, in words people can act on, while installing or
    /// updating, or when `removing`. Every message about Orka's files in an
    /// assistant's folder is written here.
    pub(super) fn explain(&self, words: &Words, removing: bool) -> String {
        let Words {
            name,
            plugin,
            minimum,
        } = words;
        let into = if removing {
            "delete files in"
        } else {
            "write into"
        };
        let parent = |path: &Path| shown(path.parent().unwrap_or(path));
        match self {
            Self::NotFolder(path) => format!(
                "Thencee won’t {into} {}, because it’s a link or a file, not a folder. Move it away, then try again.",
                shown(path)
            ),
            Self::ForeignLink(link) => format!(
                "Thencee won’t {into} {}, because it links to a folder that is missing or that you don’t own. Move it away, then try again.",
                shown(link)
            ),
            Self::SharedLink(link, folder) if removing => format!(
                "Thencee won’t {into} {}, because it links into {}, which another assistant also reads. Move it away, then try again.",
                shown(link),
                shown(folder)
            ),
            Self::SharedLink(link, folder) => format!(
                "Thencee won’t {into} {}, because it links into {}, which another assistant also reads. Link it to a different folder, then try again.",
                shown(link),
                shown(folder)
            ),
            Self::NotFile(path) => format!(
                "{} isn’t a regular file, so Thencee won’t replace it. Move it away, then try again.",
                shown(path)
            ),
            Self::OtherPlugin(path) => format!(
                "{name} already has {plugin} at {} that Thencee didn’t install. Move it away, then try again.",
                shown(path)
            ),
            Self::CreateFolder(folder) => format!(
                "Couldn’t create the folder {}. Check that you can change {}, then try again.",
                shown(folder),
                shown(
                    folder
                        .ancestors()
                        .skip(1)
                        .find(|ancestor| ancestor.is_dir())
                        .unwrap_or(folder)
                )
            ),
            Self::Read(file) => format!(
                "Couldn’t read {}. Check its permissions, then try again.",
                shown(file)
            ),
            Self::Write(file) => format!(
                "Couldn’t write {}. Check that you can change {}, then try again.",
                shown(file),
                parent(file)
            ),
            Self::Delete(file) => format!(
                "Couldn’t delete {}. Check that you can change {}, then try again.",
                shown(file),
                parent(file)
            ),
            Self::Register => format!(
                "{name} couldn’t add Thencee’s connector. Check that {name} opens, then try again."
            ),
            Self::Unregistered => {
                format!("{name} didn’t add Thencee’s connector to its configuration. Try again.")
            }
            Self::Duplicate(server) => format!(
                "{name} already connects to this Thencee service through “{server}”, so Thencee changed nothing. Remove “{server}” from {name}’s configuration, then try again."
            ),
            Self::OtherServer => format!(
                "{name} already has a remote “orka” server that Thencee has no record of adding, so Thencee changed nothing. Remove “orka” from {name}’s configuration, then try again."
            ),
            Self::Unregister => format!(
                "{name} couldn’t remove Thencee’s connector. Check that {name} opens, then try again."
            ),
            Self::LocalConnector(file) => format!(
                "{name} still has an “orka” server that runs Thencee’s local connector. Remove “orka” from {}, then try again.",
                shown(file)
            ),
            Self::Unsupported => format!("{minimum} or later isn’t installed."),
            Self::Package => {
                "The Thencee plugin package is unavailable. Reinstall Thencee and try again.".into()
            }
            Self::Other(error) => error.clone(),
        }
    }
}

/// An assistant whose global folder holds Orka's setup. Each one says where
/// the plugin goes and how its CLI registers the connector; installing,
/// updating, checking and removing work the same way for every assistant.
pub(super) trait Assistant {
    const TOOL: Tool;
    const WORDS: Words;
    /// The sidecar's path, relative to the assistant's folder.
    const SIDECAR: &'static str;

    fn setup(&self) -> &Setup;

    /// The `orka` entry in the assistant's configuration, if any, as the
    /// connector it describes, or none for one Orka can't read. The
    /// configuration is only read.
    fn registered(&self) -> Option<Option<Connector>>;

    /// Adds the `orka` connector, or replaces it.
    fn register(&self, cli: &Path, connector: &Connector) -> std::result::Result<(), Problem>;

    /// Why `register` can't succeed, found before an install or update
    /// writes anything, for an assistant that can tell.
    fn can_register(
        &self,
        _cli: &Path,
        _connector: &Connector,
    ) -> std::result::Result<(), Problem> {
        Ok(())
    }

    /// Whether an update that failed had begun the move: `entry`, the
    /// `orka` entry after it, is already the kind the update moves to.
    fn arrived(&self, entry: Option<&Connector>) -> bool {
        entry.is_some_and(|entry| entry.hosted() == self.connector().hosted())
    }

    /// Every other server in the assistant's configuration that it reaches at
    /// a URL, by name, for an assistant Orka can connect to Hosted MCP. The
    /// configuration is only read.
    fn remote_servers(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Signs the assistant out of its `orka` server with its own CLI, so that
    /// its next call asks for sign-in. False where the person has to: the
    /// command failed, or the assistant has none.
    fn sign_out(&self, _cli: &Path) -> bool {
        false
    }

    /// After the person changes account or service, signs the assistant out
    /// of the Hosted MCP server Orka registered as its `orka` entry, while
    /// that entry is in place and turned on. Any other entry holds no sign-in
    /// of Orka's.
    fn sign_out_of_orka(&self) -> SignOut {
        let Some(cli) = &self.setup().cli else {
            return SignOut::Nothing;
        };
        let recorded = self.recorded();
        match self.registered().flatten() {
            Some(entry) if entry.hosted() && self.orkas(&entry, recorded.sidecar()) => {
                if self.sign_out(cli) {
                    SignOut::Done
                } else {
                    SignOut::Left
                }
            }
            _ => SignOut::Nothing,
        }
    }

    /// What the plugin folder under `base` holds while Orka has recorded no
    /// setup, for an assistant that can tell by its contents. Otherwise only
    /// Orka's sidecar shows that a file in the plugin folder is Orka's.
    fn plugin_folder(&self, _base: &Path) -> Option<PluginFolder> {
        None
    }

    /// The installed state, read from the sidecar, the files and the
    /// assistant's configuration. `blocked` explains why this Orka cannot
    /// write its setup.
    fn inspect(&self, blocked: Option<Status>) -> HostStatus {
        let setup = self.setup();
        let recorded = self.recorded();
        let installed = recorded
            .sidecar()
            .and_then(|sidecar| parse_version(&sidecar.version));
        let status = if setup.cli.is_none() {
            if setup.outdated {
                Status::HostUpdateRequired
            } else {
                Status::NotFound
            }
        } else {
            match &recorded {
                Recorded::Missing => blocked.unwrap_or(Status::NotInstalled),
                Recorded::Unreadable => blocked.unwrap_or(Status::UpdateAvailable),
                Recorded::Found(sidecar) if self.newer(sidecar) || self.matches(&recorded) => {
                    Status::UpToDate
                }
                Recorded::Found(_) => blocked.unwrap_or(Status::UpdateAvailable),
            }
        };
        let mut host = HostStatus::new(
            Self::TOOL,
            status,
            installed.map(|version| version.to_string()),
        );
        host.transport = self.reported_transport();
        host.removable = !matches!(recorded, Recorded::Missing);
        host.switch_held = host.status == Status::AppLocationRequired && self.switches();
        host
    }

    /// Installs, or finishes an install that stopped partway.
    fn install(&self, blocked: Option<Status>) -> HostStatus {
        let before = self.inspect(blocked);
        if !matches!(
            before.status,
            Status::NotInstalled | Status::UpdateAvailable
        ) {
            return before;
        }
        self.finish(self.apply(), Status::Installed, Status::InstallError)
    }

    /// Checks the setup and, when `update` is set, refreshes an outdated one.
    fn check_or_update(&self, update: bool, blocked: Option<Status>) -> HostStatus {
        let before = self.inspect(blocked);
        if !update || before.status != Status::UpdateAvailable {
            return before;
        }
        let switches = self.switches();
        let mut after = self.finish(self.apply(), Status::Updated, Status::Error);
        after.transport_changed = switches && after.status == Status::Updated;
        after
    }

    /// The state after an install or update, with what Orka left alone or why
    /// it couldn't finish.
    fn finish(
        &self,
        applied: std::result::Result<BTreeSet<String>, Problem>,
        done: Status,
        failed: Status,
    ) -> HostStatus {
        let mut after = self.inspect(None);
        match applied {
            Ok(kept) if after.status == Status::UpToDate => {
                after.status = done;
                after.kept = kept
                    .iter()
                    .map(|folder| shown(&self.setup().folder.join(folder)))
                    .collect();
            }
            Ok(_) => after.status = failed,
            Err(problem) => {
                after.status = failed;
                after.message = Some(problem.explain(&Self::WORDS, false));
            }
        }
        after
    }

    /// Removes Orka's files, as `remove_files` does. An assistant whose CLI
    /// can remove the connector does that first.
    fn remove(&self) -> Result<HostStatus> {
        self.remove_files()
    }

    /// Removes the unchanged files Orka recorded and its sidecar. A file
    /// changed since Orka wrote it stays. The result lists what is left under
    /// Orka's names. A path Orka can't safely reach fails the removal once
    /// the rest is removed, and keeps the sidecar, so Settings never reports
    /// a plugin removed that still runs.
    fn remove_files(&self) -> Result<HostStatus> {
        let folder = &self.setup().folder;
        let recorded = self.recorded();
        let files = match &recorded {
            Recorded::Found(sidecar) => sidecar.files.clone(),
            // Without a readable record, only files identical to this Orka's.
            Recorded::Unreadable => self.sidecar(&BTreeSet::new(), false).files,
            Recorded::Missing => BTreeMap::new(),
        };
        let removing = |problem: Problem| problem.explain(&Self::WORDS, true);
        let mut refused = None;
        for (path, digest) in &files {
            match owned(folder, path) {
                // No Orka records such a path, so it isn't Orka's to delete.
                Err(Problem::Package) => continue,
                Err(problem) => {
                    refused = refused.or(Some(problem));
                    continue;
                }
                Ok(_) => {}
            }
            self.remove_unchanged(path, Some(digest))
                .map_err(removing)?;
        }
        if let Some(problem) = refused {
            return Err(removing(problem));
        }
        if !matches!(recorded, Recorded::Missing) {
            self.remove_unchanged(Self::SIDECAR, None)
                .map_err(removing)?;
        }
        let mut status = self.inspect(None);
        status.kept = files
            .keys()
            .chain(self.setup().files.keys())
            .filter(|path| {
                owned(folder, path).is_ok_and(|(_, path)| fs::symlink_metadata(path).is_ok())
            })
            .map(|path| skill_folder(path).unwrap_or(path.as_str()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|path| shown(&folder.join(path)))
            .collect();
        Ok(status)
    }

    fn recorded(&self) -> Recorded {
        let path = self.setup().folder.join(Self::SIDECAR);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Recorded::Missing,
            Ok(metadata) if metadata.is_file() => fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .map_or(Recorded::Unreadable, Recorded::Found),
            _ => Recorded::Unreadable,
        }
    }

    /// The record of this Orka's setup, without the skill folders it kept.
    fn sidecar(&self, kept: &BTreeSet<String>, connected: bool) -> Sidecar {
        let setup = self.setup();
        Sidecar {
            command: setup.command.clone(),
            profile: setup.profile.clone(),
            version: setup.version.to_string(),
            files: setup
                .files
                .iter()
                .filter(|(path, _)| !in_kept(kept, path))
                .map(|(path, bytes)| (path.clone(), db::digest(bytes)))
                .collect(),
            connected,
            url: None,
            switching: false,
        }
    }

    /// The bridge command that runs this app as the local connector, like the
    /// one the plugin package writes for the other assistants.
    fn local_command(&self) -> Vec<String> {
        let setup = self.setup();
        let mut command = vec![setup.command.clone(), "--orka-plugin".into()];
        if setup.profile != "default" {
            command.extend(["--profile".into(), setup.profile.clone()]);
        }
        command
    }

    /// The connector this Orka sets up: the service's Hosted MCP where the
    /// service accepts the assistant, or else this app.
    fn connector(&self) -> Connector {
        match &self.setup().transport {
            Transport::Hosted(url) => Connector::Hosted(url.clone()),
            Transport::Local => Connector::Local(self.local_command()),
        }
    }

    /// Whether an `orka` entry's command runs an Orka app with this
    /// profile's arguments: this one, or one at another location, such as
    /// before the app moved.
    fn runs_orka(&self, command: &[String]) -> bool {
        let expected = self.local_command();
        command == expected
            || (command.get(1..) == expected.get(1..)
                && matches!(
                    Path::new(&command[0])
                        .file_name()
                        .and_then(|name| name.to_str()),
                    Some("portable-workspace-mac" | "orka-desktop")
                ))
    }

    /// Whether an `orka` entry is Orka's: one that runs an Orka app with this
    /// profile's arguments, or the remote server at the URL `recorded` says
    /// Orka registered. Any other entry, including a remote server Orka
    /// didn't register or a command for another profile, is the person's and
    /// stays as it is.
    fn orkas(&self, entry: &Connector, recorded: Option<&Sidecar>) -> bool {
        match entry {
            Connector::Local(command) => self.runs_orka(command),
            Connector::Hosted(url) => recorded
                .and_then(|recorded| recorded.url.as_deref())
                .is_some_and(|registered| registered == url.as_str()),
        }
    }

    /// An `orka` entry of Orka's that isn't this Orka's connector, which an
    /// install registers again: one that runs an Orka app from another
    /// location, Hosted MCP while the service offers only the local
    /// connector or the other way round, or another service's Hosted MCP.
    fn stale_connector(&self, entry: &Option<Connector>, recorded: Option<&Sidecar>) -> bool {
        entry
            .as_ref()
            .is_some_and(|entry| *entry != self.connector() && self.orkas(entry, recorded))
    }

    /// Whether a newer Orka recorded `sidecar`. Its setup is left as it is.
    fn newer(&self, sidecar: &Sidecar) -> bool {
        parse_version(&sidecar.version)
            .is_some_and(|version| version.cmp_precedence(&self.setup().version).is_gt())
    }

    /// Whether an update moves the assistant between Hosted MCP and the
    /// local connector: the `orka` entry is Orka's and the other kind, or an
    /// update began that move and didn't finish, while the entry is Orka's or
    /// already this Orka's connector. A new Hosted MCP address isn't a move:
    /// people sign in the same way.
    fn switches(&self) -> bool {
        moves_orkas_entry(self)
    }

    /// How Settings says Orka connects the assistant: the setup's transport
    /// while the `orka` entry is this Orka's connector, or Orka's own entry
    /// that an update replaces. Nothing while the entry is the person's,
    /// unreadable or deleted, or a newer Orka's that this one leaves as it
    /// is, so that Settings never claims a connection Orka didn't make.
    fn reported_transport(&self) -> Option<Transport> {
        orkas_transport(self)
    }

    /// Another server in the assistant's configuration, under any name, that
    /// already reaches the service's Hosted MCP at `url`.
    fn duplicate(&self, url: &reqwest::Url) -> Option<String> {
        self.remote_servers()
            .into_iter()
            .find(|(_, other)| same_endpoint(other, url))
            .map(|(name, _)| name)
    }

    /// The connector an install or update registers, if any: this Orka's,
    /// while the `orka` entry is missing and the person didn't delete it, or
    /// while it is one of Orka's that differs. The install stops instead
    /// while another server already reaches the Hosted MCP URL, or while
    /// Orka has no record of its setup and the entry is a remote server other
    /// than this Orka's connector: Orka may have added it for another service
    /// before a Remove that left it, and keeping it would leave the assistant
    /// on that service while the hooks use this one.
    fn registration(
        &self,
        recorded: Option<&Sidecar>,
    ) -> std::result::Result<Option<Connector>, Problem> {
        let entry = self.registered();
        if let (None, Some(Some(remote @ Connector::Hosted(_)))) = (recorded, &entry) {
            if *remote != self.connector() {
                return Err(Problem::OtherServer);
            }
        }
        let connected = recorded.is_some_and(|recorded| recorded.connected);
        let stale = entry
            .as_ref()
            .is_some_and(|entry| self.stale_connector(entry, recorded));
        if (entry.is_some() || connected) && !stale {
            return Ok(None);
        }
        let connector = self.connector();
        if let Connector::Hosted(url) = &connector {
            if let Some(server) = self.duplicate(url) {
                return Err(Problem::Duplicate(server));
            }
        }
        Ok(Some(connector))
    }

    /// Whether the installed setup is exactly this Orka's, apart from the
    /// skill folders it leaves to the person.
    fn matches(&self, recorded: &Recorded) -> bool {
        let Recorded::Found(sidecar) = recorded else {
            return false;
        };
        let Ok(plan) = self.plan(&self.setup().folder, recorded) else {
            return false;
        };
        let expected = self.sidecar(&plan.kept, false);
        let files = sidecar
            .files
            .iter()
            .filter(|(path, _)| !in_kept(&plan.kept, path));
        sidecar.command == expected.command
            && sidecar.profile == expected.profile
            && sidecar.version == expected.version
            && files.eq(&expected.files)
            && plan.writes.is_empty()
            && match self.registered() {
                // This Orka's connector counts once the sidecar records it,
                // so that a later service change still moves it, and once an
                // update announced the move to it.
                Some(Some(entry)) if entry == self.connector() => {
                    sidecar.url == entry.url() && !sidecar.switching
                }
                Some(entry) => !self.stale_connector(&entry, Some(sidecar)),
                None => sidecar.connected,
            }
    }

    /// Which of Orka's files an install or update writes into `base`. A file
    /// in the way is replaced only when it is Orka's: in the plugin folder,
    /// while Orka's sidecar is there or the assistant finds Orka's files left
    /// there; in a skill folder, while it is unchanged since Orka wrote it. A
    /// skill folder with any other differing file is kept as it is. Anything
    /// else in the way stops the install.
    fn plan(&self, base: &Path, recorded: &Recorded) -> std::result::Result<Plan, Problem> {
        let mut plan = Plan::default();
        let left = match recorded {
            Recorded::Missing => match self.plugin_folder(base) {
                Some(PluginFolder::Other(folder)) => return Err(Problem::OtherPlugin(folder)),
                found => matches!(found, Some(PluginFolder::Orkas)),
            },
            _ => false,
        };
        for (path, bytes) in &self.setup().files {
            let (root, target) = owned(base, path)?;
            let current = match fs::symlink_metadata(&target) {
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Ok(metadata) if metadata.is_file() => {
                    Some(fs::read(&target).map_err(|_| Problem::Read(target.clone()))?)
                }
                _ => return Err(Problem::NotFile(target)),
            };
            if current.as_ref() == Some(bytes) {
                continue;
            }
            let ours = current.is_none_or(|current| match (skill_folder(path), recorded) {
                (None, recorded) => left || !matches!(recorded, Recorded::Missing),
                (Some(_), Recorded::Found(sidecar)) => sidecar
                    .files
                    .get(path)
                    .is_some_and(|digest| *digest == db::digest(&current)),
                (Some(_), _) => false,
            });
            if ours {
                plan.writes.push((path.clone(), root, target));
            } else if let Some(folder) = skill_folder(path) {
                plan.kept.insert(folder.to_owned());
            } else {
                return Err(Problem::OtherPlugin(target));
            }
        }
        plan.writes.retain(|(path, ..)| !in_kept(&plan.kept, path));
        Ok(plan)
    }

    /// Writes Orka's files and sidecar and registers the connector as
    /// `registration` says. Returns the skill folders it kept.
    fn apply(&self) -> std::result::Result<BTreeSet<String>, Problem> {
        let setup = self.setup();
        let cli = setup.cli.as_ref().ok_or(Problem::Unsupported)?;
        let recorded = self.recorded();
        let base = fs::create_dir_all(&setup.folder)
            .and_then(|()| setup.folder.canonicalize())
            .map_err(|_| Problem::CreateFolder(setup.folder.clone()))?;
        let plan = self.plan(&base, &recorded)?;
        let recorded = match recorded {
            Recorded::Found(recorded) => Some(recorded),
            _ => None,
        };
        // Decided before anything is written, so that a server in the way
        // stops the install with nothing changed.
        let registration = self.registration(recorded.as_ref())?;
        if let Some(connector) = &registration {
            self.can_register(cli, connector)?;
        }
        let switching = self.switches();
        // A move is recorded before the CLI runs, so that it still counts as
        // one if Orka quits while the CLI writes it.
        if switching && registration.is_some() {
            if let Some(recorded) = &recorded {
                let moving = Sidecar {
                    switching: true,
                    ..recorded.clone()
                };
                self.save(&base, &moving)?;
            }
        }
        let previous = recorded.as_ref().map(|recorded| &recorded.files);
        let connected = recorded.as_ref().is_some_and(|recorded| recorded.connected);
        // The record starts as what is on disk now: each file Orka will
        // replace keeps its recorded digest until it is written.
        let mut sidecar = self.sidecar(&plan.kept, connected);
        for (path, ..) in &plan.writes {
            match previous.and_then(|files| files.get(path)) {
                Some(digest) => sidecar.files.insert(path.clone(), digest.clone()),
                None => sidecar.files.remove(path),
            };
        }
        let obsolete: Vec<_> = previous
            .into_iter()
            .flatten()
            .filter(|(path, _)| !setup.files.contains_key(*path) && !in_kept(&plan.kept, path))
            .collect();
        sidecar.files.extend(
            obsolete
                .iter()
                .map(|(path, digest)| (path.to_string(), digest.to_string())),
        );
        let before = sidecar.files.clone();
        let outcome = self.write(cli, &plan, &obsolete, registration.as_ref(), &mut sidecar);
        let entry = self.registered();
        sidecar.connected = connected || entry.is_some();
        let arrived = self.arrived(entry.as_ref().and_then(Option::as_ref));
        // An entry that is this Orka's connector is Orka's, as a command that
        // runs this app is: the one just registered, even if the CLI failed
        // after writing it, or one already in place, such as the one Remove
        // leaves. Otherwise the connector keeps its recorded URL.
        sidecar.url = match entry {
            Some(Some(entry)) if entry == self.connector() => entry.url(),
            _ => recorded.as_ref().and_then(|recorded| recorded.url.clone()),
        };
        if outcome.is_err() {
            // Not yet this version, so neither this nor an older Orka takes
            // the setup for a finished one.
            sidecar.version = recorded
                .as_ref()
                .map(|recorded| recorded.version.clone())
                .unwrap_or_default();
            // Nor a finished move, once the CLI wrote an entry of the new
            // kind. An entry still of the old kind shows the move by itself.
            sidecar.switching = switching && arrived;
        }
        // Even after a failure, record the files Orka wrote so far, so an
        // update or removal still recognizes them.
        let saved = if outcome.is_ok() || recorded.is_some() || sidecar.files != before {
            self.save(&base, &sidecar)
        } else {
            Ok(())
        };
        outcome.and(saved).map(|()| plan.kept)
    }

    /// Writes the sidecar into `base`, the assistant's folder.
    fn save(&self, base: &Path, sidecar: &Sidecar) -> std::result::Result<(), Problem> {
        let (_, target) = owned(base, Self::SIDECAR)?;
        let bytes = serde_json::to_vec_pretty(sidecar).map_err(|e| e.to_string())?;
        db::atomic(&target, &bytes).map_err(|_| Problem::Write(target))
    }

    /// Records whether Orka's connector is registered, so that an install or
    /// update adds back a connector Orka removed, but not one the person
    /// deleted. A sidecar behind a link Orka won't follow needs no record: it
    /// stops counting once that link moves away.
    fn record_connected(&self, connected: bool) -> std::result::Result<(), Problem> {
        let folder = &self.setup().folder;
        match self.recorded() {
            Recorded::Found(mut sidecar)
                if sidecar.connected != connected && owned(folder, Self::SIDECAR).is_ok() =>
            {
                sidecar.connected = connected;
                self.save(folder, &sidecar)
            }
            _ => Ok(()),
        }
    }

    /// The steps of `apply` after planning. `sidecar` follows each file
    /// written or removed.
    fn write(
        &self,
        cli: &Path,
        plan: &Plan,
        obsolete: &[(&String, &String)],
        registration: Option<&Connector>,
        sidecar: &mut Sidecar,
    ) -> std::result::Result<(), Problem> {
        let files = &self.setup().files;
        for (path, root, target) in &plan.writes {
            let parent = target.parent().ok_or(Problem::Package)?;
            packages::safe_directory(root, parent)
                .map_err(|_| Problem::CreateFolder(parent.to_path_buf()))?;
            db::atomic(target, &files[path]).map_err(|_| Problem::Write(target.clone()))?;
            sidecar.files.insert(path.clone(), db::digest(&files[path]));
        }
        // Files an earlier package had and this one doesn't.
        for (path, digest) in obsolete {
            self.remove_unchanged(path, Some(*digest))?;
            sidecar.files.remove(*path);
        }
        if let Some(connector) = registration {
            self.register(cli, connector)?;
            self.registered()
                .filter(|entry| entry.as_ref() == Some(connector))
                .ok_or(Problem::Unregistered)?;
        }
        Ok(())
    }

    fn read(&self, relative: &str) -> Option<Vec<u8>> {
        let (_, path) = owned(&self.setup().folder, relative).ok()?;
        fs::symlink_metadata(&path).ok()?.is_file().then_some(())?;
        fs::read(path).ok()
    }

    /// Removes one of Orka's files if it still has the recorded digest (any
    /// content without one), then its folders once they are empty.
    fn remove_unchanged(
        &self,
        relative: &str,
        digest: Option<&String>,
    ) -> std::result::Result<(), Problem> {
        let folder = &self.setup().folder;
        let (root, path) = owned(folder, relative)?;
        let unchanged = match self.read(relative) {
            Some(bytes) => digest.is_none_or(|digest| db::digest(&bytes) == *digest),
            None => false,
        };
        if unchanged {
            fs::remove_file(&path).map_err(|_| Problem::Delete(path.clone()))?;
        }
        let stops = [
            root,
            folder.join(Path::new(relative).iter().next().unwrap_or_default()),
        ];
        // `remove_dir` removes only an empty folder, and never a link.
        for parent in path.ancestors().skip(1) {
            if stops.iter().any(|stop| stop == parent) || fs::remove_dir(parent).is_err() {
                break;
            }
        }
        Ok(())
    }
}

/// Where `relative`, a file inside a folder of the assistant's folder that
/// this or another Orka version writes, is under `base`, and the folder Orka
/// may create folders under. Every folder below the top one, and the file
/// itself, must be real, so a link planted there can't send Orka's writes or
/// removals anywhere else.
fn owned(base: &Path, relative: &str) -> std::result::Result<(PathBuf, PathBuf), Problem> {
    let parts: Vec<_> = Path::new(relative).components().collect();
    if parts.len() < 2
        || !parts
            .iter()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(Problem::Package);
    }
    let top = base.join(parts[0]);
    let (root, mut folder) = match fs::symlink_metadata(&top) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            let target = linked_folder(&top)?;
            (target.clone(), target)
        }
        Ok(metadata) if !metadata.is_dir() => return Err(Problem::NotFolder(top)),
        _ => (base.to_path_buf(), top),
    };
    for part in &parts[1..parts.len() - 1] {
        folder.push(part);
        if fs::symlink_metadata(&folder).is_ok_and(|metadata| !metadata.is_dir()) {
            return Err(Problem::NotFolder(folder));
        }
    }
    Ok((root, folder.join(parts[parts.len() - 1])))
}

/// Where a linked `skills/` or plugin folder leads, when Orka may follow it.
/// Dotfile setups often link these folders, so Orka follows a link to a
/// folder the person owns, which only they and administrators can change.
/// It refuses one that leads into a folder another assistant reads, where
/// Orka's skills or plugin for this assistant would load in that one too.
fn linked_folder(link: &Path) -> std::result::Result<PathBuf, Problem> {
    let person = unsafe { libc::geteuid() };
    let target = fs::canonicalize(link)
        .ok()
        .filter(|target| {
            fs::metadata(target).is_ok_and(|meta| meta.is_dir() && meta.uid() == person)
        })
        .ok_or_else(|| Problem::ForeignLink(link.to_path_buf()))?;
    let entry = resolved_parent(link);
    let assistant_folders = crate::global_skills::roots()
        .unwrap_or_default()
        .into_iter()
        .map(|(_, root)| Ok(root))
        .chain([
            // The folders where OpenCode, Pi and Antigravity load plugins and
            // skills from. Antigravity's are in `~/.gemini`, which Gemini CLI
            // also reads.
            super::opencode::config_dir(),
            crate::pi_sessions::agent_directory(),
            db::home().map(|home| home.join(".gemini")),
            native::codex_home(),
            native::claude_home(),
        ]);
    for folder in assistant_folders.flatten() {
        // The assistant's own folder holds the link, which may lead anywhere
        // else.
        let own = entry
            .as_ref()
            .zip(resolved_parent(&folder))
            .is_some_and(|(entry, folder)| entry.starts_with(folder));
        // A folder that doesn't exist can't hold the link's target.
        if !own && fs::canonicalize(&folder).is_ok_and(|folder| target.starts_with(folder)) {
            return Err(Problem::SharedLink(link.to_path_buf(), folder));
        }
    }
    Ok(target)
}

/// `path` with the folders above it resolved, but not `path` itself, which
/// may be a link.
fn resolved_parent(path: &Path) -> Option<PathBuf> {
    let parent = fs::canonicalize(path.parent()?).ok()?;
    Some(parent.join(path.file_name()?))
}

/// The skill folder, like `skills/orka-operate`, or
/// `plugins/orka/skills/orka-operate` in a plugin, that holds `path`.
fn skill_folder(path: &str) -> Option<&str> {
    let skills = if path.starts_with("skills/") {
        0
    } else {
        path.find("/skills/")? + 1
    };
    let name = skills + "skills/".len();
    Some(&path[..name + path[name..].find('/')?])
}

fn in_kept(kept: &BTreeSet<String>, path: &str) -> bool {
    skill_folder(path).is_some_and(|folder| kept.contains(folder))
}

/// The transport Settings reports for `assistant` through Orka's own `orka`
/// entry, as `Assistant::reported_transport` describes it.
pub(super) fn orkas_transport<A: Assistant + ?Sized>(assistant: &A) -> Option<Transport> {
    let recorded = assistant.recorded();
    let sidecar = recorded.sidecar();
    let entry = assistant.registered().flatten()?;
    let replaced = !sidecar.is_some_and(|sidecar| assistant.newer(sidecar))
        && assistant.orkas(&entry, sidecar);
    (entry == assistant.connector() || replaced).then(|| assistant.setup().transport.clone())
}

/// Whether an update moves `assistant`'s own `orka` entry between Hosted MCP
/// and the local connector, as `Assistant::switches` describes it.
pub(super) fn moves_orkas_entry<A: Assistant + ?Sized>(assistant: &A) -> bool {
    let recorded = assistant.recorded();
    let sidecar = recorded.sidecar();
    let switching = sidecar.is_some_and(|sidecar| sidecar.switching);
    let connector = assistant.connector();
    assistant.registered().flatten().is_some_and(|entry| {
        if entry == connector {
            switching
        } else {
            assistant.orkas(&entry, sidecar) && (entry.hosted() != connector.hosted() || switching)
        }
    })
}

/// Whether `other` names the endpoint at `url`. The case of the scheme and
/// host, a default port and a trailing slash don't matter.
pub(super) fn same_endpoint(other: &str, url: &reqwest::Url) -> bool {
    reqwest::Url::parse(other).is_ok_and(|other| {
        other.scheme() == url.scheme()
            && other.host() == url.host()
            && other.port_or_known_default() == url.port_or_known_default()
            && other.path().trim_end_matches('/') == url.path().trim_end_matches('/')
            && other.query() == url.query()
    })
}

/// The Hosted MCP URL Orka registered as an assistant's connector, as the
/// sidecar at `path` records it.
pub(super) fn hosted_url(path: &Path) -> Option<reqwest::Url> {
    let sidecar: Sidecar = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    reqwest::Url::parse(&sidecar.url?).ok()
}

/// `path` as people read it, with their home folder as `~`.
pub(super) fn shown(path: &Path) -> String {
    match db::home()
        .ok()
        .and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf))
    {
        Some(relative) => Path::new("~").join(relative).display().to_string(),
        None => path.display().to_string(),
    }
}

/// Reads JSON with comments and trailing commas, which OpenCode and
/// Antigravity accept.
pub(super) fn jsonc(text: &str) -> Option<Value> {
    // Each pass copies strings unchanged and acts only outside them.
    fn pass(
        text: &str,
        mut act: impl FnMut(char, &mut std::iter::Peekable<std::str::Chars>, &mut String),
    ) -> String {
        let mut output = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        let mut quoted = false;
        while let Some(char) = chars.next() {
            if quoted {
                output.push(char);
                if char == '\\' {
                    output.extend(chars.next());
                } else if char == '"' {
                    quoted = false;
                }
            } else if char == '"' {
                quoted = true;
                output.push(char);
            } else {
                act(char, &mut chars, &mut output);
            }
        }
        output
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let uncommented = pass(text, |char, chars, output| match (char, chars.peek()) {
        ('/', Some('/')) => {
            for next in chars.by_ref() {
                if next == '\n' {
                    output.push('\n');
                    break;
                }
            }
        }
        ('/', Some('*')) => {
            chars.next();
            let mut previous = ' ';
            for next in chars.by_ref() {
                if previous == '*' && next == '/' {
                    break;
                }
                previous = next;
            }
            output.push(' ');
        }
        _ => output.push(char),
    });
    let json = pass(&uncommented, |char, chars, output| {
        let trailing = char == ',' && {
            let mut ahead = chars.clone().skip_while(|next| next.is_whitespace());
            matches!(ahead.next(), Some('}' | ']'))
        };
        if !trailing {
            output.push(char);
        }
    });
    serde_json::from_str(&json).ok()
}

/// The plugin, written as `plugin`, and the skills Orka installs, from the
/// package bundled with Orka, where the plugin is `bundled`.
pub(super) fn bundled_files(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    bundled: &str,
    plugin: &str,
) -> std::result::Result<BTreeMap<String, Vec<u8>>, Problem> {
    let mut files = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|_| Problem::Package)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.enclosed_name().ok_or(Problem::Package)?;
        let name = name.to_str().ok_or(Problem::Package)?;
        let destination = if name == bundled {
            plugin.to_owned()
        } else if let Some(skill) = name.strip_prefix(BUNDLED_SKILLS) {
            format!("skills/{skill}")
        } else {
            continue;
        };
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|_| Problem::Package)?;
        files.insert(destination, bytes);
    }
    if !files.contains_key(plugin) {
        return Err(Problem::Package);
    }
    Ok(files)
}
