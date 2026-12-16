use super::super::{global::shown, HostStatus, SignOut, Status};
use super::*;
use serde_json::{json, Value};
use std::{
    io::Read,
    os::unix::fs::{symlink, PermissionsExt},
};

const ORKA: &str = "/Applications/Orka.app/Contents/MacOS/portable-workspace-mac";
const HOSTED: &str = "https://orka.example.test/mcp/hosted";
const ELSEWHERE: &str = "OpenCode already has a remote “orka” server that Thencee has no record of adding, so Thencee changed nothing. Remove “orka” from OpenCode’s configuration, then try again.";
const SKILLS: [&str; 5] = [
    "orka-claude-handoff",
    "orka-operate",
    "orka-project-context",
    "orka-share-selected",
    "orka-team-sessions",
];

struct Setup {
    _home: tempfile::TempDir,
    config: PathBuf,
    cli: PathBuf,
    calls: PathBuf,
}

/// A temporary OpenCode configuration folder and a CLI that records each
/// call and, like OpenCode's `mcp add --global`, sets `mcp.servers.orka` in
/// the first configuration file in `OPENCODE_CONFIG_DIR`, or else
/// `$XDG_CONFIG_HOME/opencode`: a local server with `-- <command>`, or a
/// remote one with `--url <url>`. Its background service is stopped until a
/// `service` file next to `calls` gives the URL it runs at, as `service
/// status` prints.
fn setup() -> Setup {
    let home = tempfile::tempdir().unwrap();
    let base = home.path().canonicalize().unwrap();
    let config = base.join("xdg/opencode");
    let cli = base.join("bin/opencode");
    let calls = base.join("calls");
    fs::create_dir_all(cli.parent().unwrap()).unwrap();
    fs::write(
        &cli,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
arguments = sys.argv[1:]
with open({calls:?}, "a") as calls:
    calls.write("|".join([os.environ.get("XDG_CONFIG_HOME", ""), os.environ.get("OPENCODE_CONFIG_DIR", ""), " ".join(arguments)]) + "\n")
if arguments == ["mcp", "logout", "orka"]:
    failures = os.path.join(os.path.dirname({calls:?}), "sign-out-failures")
    left = int(open(failures).read()) if os.path.exists(failures) else 0
    if left:
        open(failures, "w").write(str(left - 1))
        sys.exit("MCP server not found: orka")
    sys.exit(0)
service = os.path.join(os.path.dirname({calls:?}), "service")
if arguments == ["service", "status"]:
    sys.exit(print(open(service).read() if os.path.exists(service) else "stopped"))
if arguments == ["service", "stop"]:
    sys.exit(0)
if arguments[:5] == ["mcp", "add", "--global", "orka", "--"]:
    entry = {{"type": "local", "command": arguments[5:]}}
elif arguments[:5] == ["mcp", "add", "--global", "orka", "--url"] and len(arguments) == 6:
    entry = {{"type": "remote", "url": arguments[5]}}
else:
    sys.exit(2)
folder = os.environ.get("OPENCODE_CONFIG_DIR") or os.path.join(os.environ["XDG_CONFIG_HOME"], "opencode")
names = ["opencode.json", "opencode.jsonc", ".opencode/opencode.json", ".opencode/opencode.jsonc"]
path = next((os.path.join(folder, name) for name in names if os.path.exists(os.path.join(folder, name))), os.path.join(folder, names[0]))
config = json.load(open(path)) if os.path.exists(path) else {{}}
config.setdefault("mcp", {{}}).setdefault("servers", {{}})["orka"] = entry
os.makedirs(os.path.dirname(path), exist_ok=True)
json.dump(config, open(path, "w"))
"#,
            calls = calls.display().to_string()
        ),
    )
    .unwrap();
    fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
    Setup {
        _home: home,
        config,
        cli,
        calls,
    }
}

impl Setup {
    fn opencode(&self, command: &str) -> OpenCode {
        self.connecting(command, Transport::Local)
    }

    /// OpenCode's setup on a service whose Hosted MCP accepts OpenCode.
    fn hosted(&self, url: &str) -> OpenCode {
        self.connecting(ORKA, Transport::Hosted(reqwest::Url::parse(url).unwrap()))
    }

    fn connecting(&self, command: &str, transport: Transport) -> OpenCode {
        OpenCode::new(
            Some(self.cli.clone()),
            false,
            self.config.clone(),
            command,
            "default",
            transport,
        )
        .unwrap()
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(&self.calls)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn sidecar(&self) -> Value {
        serde_json::from_slice(&fs::read(self.config.join(SIDECAR)).unwrap()).unwrap()
    }

    /// The servers in `opencode.json`, which the CLI writes.
    fn servers(&self) -> Value {
        let config: Value =
            serde_json::from_slice(&fs::read(self.config.join("opencode.json")).unwrap()).unwrap();
        config["mcp"]["servers"].clone()
    }
}

fn bundled(path: &str) -> Vec<u8> {
    let (mut archive, _) = super::super::bundle().unwrap();
    let mut bytes = Vec::new();
    archive
        .by_name(path)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    bytes
}

fn version() -> String {
    super::super::bundle().unwrap().1.to_string()
}

#[test]
fn install_writes_the_plugin_skills_and_sidecar_and_registers_once() {
    let s = setup();
    let opencode = s.opencode(ORKA);
    assert_eq!(opencode.inspect(None).status, Status::NotInstalled);
    let installed = opencode.install(None);
    assert_eq!(installed.status, Status::Installed);
    assert_eq!(installed.installed_version, Some(version()));
    assert_eq!(
        fs::read(s.config.join("plugins/orka/index.ts")).unwrap(),
        bundled("orka/opencode/index.ts")
    );
    for skill in SKILLS {
        assert_eq!(
            fs::read(s.config.join(format!("skills/{skill}/SKILL.md"))).unwrap(),
            bundled(&format!("orka/skills/{skill}/SKILL.md")),
        );
    }
    let sidecar = s.sidecar();
    assert_eq!(sidecar["command"], ORKA);
    assert_eq!(sidecar["profile"], "default");
    assert_eq!(sidecar["version"], version());
    assert_eq!(sidecar["connected"], true);
    assert_eq!(sidecar["files"].as_object().unwrap().len(), 6);
    assert_eq!(
        sidecar["files"]["plugins/orka/index.ts"],
        db::digest(&bundled("orka/opencode/index.ts"))
    );
    assert_eq!(
        s.calls(),
        [format!(
            "{}||mcp add --global orka -- {ORKA} --orka-plugin",
            s.config.parent().unwrap().display()
        )]
    );

    // Running it again changes nothing and doesn't call OpenCode.
    let config = fs::read(s.config.join("opencode.json")).unwrap();
    assert_eq!(opencode.inspect(None).status, Status::UpToDate);
    assert_eq!(opencode.install(None).status, Status::UpToDate);
    assert_eq!(
        opencode.check_or_update(true, None).status,
        Status::UpToDate
    );
    assert_eq!(s.calls().len(), 1);
    assert_eq!(fs::read(s.config.join("opencode.json")).unwrap(), config);
}

#[test]
fn an_existing_orka_connector_is_kept_and_the_config_is_never_written() {
    for config in [
        "// Mine\n{\n  \"mcp\": {\n    \"servers\": {\n      \"other\": {\"type\": \"local\", \"command\": [\"/bin/echo\", \"a // b\"],},\n      \"orka\": {\"type\": \"local\", \"command\": [\"/elsewhere/orka\", \"--orka-plugin\"]},\n    },\n  },\n  /* \"mcp\" */\n}\n",
        // OpenCode 1.x wrote servers directly under `mcp`.
        "{\"mcp\": {\"orka\": {\"type\": \"local\", \"command\": [\"/elsewhere/orka\"]}}}",
        // An Orka app's connector for another profile.
        "{\"mcp\": {\"servers\": {\"orka\": {\"type\": \"local\", \"command\": [\"/Old/Orka.app/Contents/MacOS/portable-workspace-mac\", \"--orka-plugin\", \"--profile\", \"work\"]}}}}",
    ] {
        let s = setup();
        fs::create_dir_all(&s.config).unwrap();
        fs::write(s.config.join("opencode.jsonc"), config).unwrap();
        let opencode = s.opencode(ORKA);
        let installed = opencode.install(None);
        assert_eq!(installed.status, Status::Installed);
        assert!(s.calls().is_empty());
        assert_eq!(installed.transport, None);
        assert_eq!(
            fs::read_to_string(s.config.join("opencode.jsonc")).unwrap(),
            config
        );
        assert!(!s.config.join("opencode.json").exists());
        assert_eq!(opencode.check_or_update(true, None).status, Status::UpToDate);
        assert!(s.calls().is_empty());
    }
}

#[test]
fn update_refreshes_an_older_setup_and_a_moved_app() {
    let s = setup();
    let opencode = s.opencode(ORKA);
    opencode.install(None);
    let plugin = s.config.join("plugins/orka/index.ts");
    let retired = s.config.join("skills/orka-retired/SKILL.md");
    fs::create_dir_all(retired.parent().unwrap()).unwrap();
    fs::write(&retired, "retired").unwrap();
    fs::write(&plugin, "// an older plugin").unwrap();
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("0.3.0");
    sidecar["files"]["plugins/orka/index.ts"] = json!(db::digest(b"// an older plugin"));
    sidecar["files"]["skills/orka-retired/SKILL.md"] = json!(db::digest(b"retired"));
    fs::write(s.config.join(SIDECAR), sidecar.to_string()).unwrap();

    let before = opencode.inspect(None);
    assert_eq!(before.status, Status::UpdateAvailable);
    assert_eq!(before.installed_version.as_deref(), Some("0.3.0"));
    assert_eq!(
        opencode.check_or_update(false, None).status,
        Status::UpdateAvailable
    );
    assert_eq!(
        opencode
            .check_or_update(true, Some(Status::AppLocationRequired))
            .status,
        Status::AppLocationRequired
    );
    assert_eq!(fs::read_to_string(&plugin).unwrap(), "// an older plugin");
    let updated = opencode.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated);
    assert_eq!(updated.installed_version, Some(version()));
    assert_eq!(
        fs::read(&plugin).unwrap(),
        bundled("orka/opencode/index.ts")
    );
    assert!(!s.config.join("skills/orka-retired").exists());
    assert_eq!(s.calls().len(), 1);

    // Orka moved: the sidecar and the connector Orka registered follow it.
    let moved =
        s.opencode("/Users/someone/Applications/Orka.app/Contents/MacOS/portable-workspace-mac");
    assert_eq!(moved.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(moved.check_or_update(true, None).status, Status::Updated);
    assert_eq!(s.calls().len(), 2);
    assert!(s.calls()[1].ends_with(
        "mcp add --global orka -- /Users/someone/Applications/Orka.app/Contents/MacOS/portable-workspace-mac --orka-plugin"
    ));
    assert_eq!(s.sidecar()["command"], moved.setup.command);
    assert_eq!(moved.inspect(None).status, Status::UpToDate);
}

#[test]
fn a_newer_setup_is_not_downgraded() {
    let s = setup();
    let opencode = s.opencode(ORKA);
    opencode.install(None);
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("99.0.0");
    fs::write(s.config.join(SIDECAR), sidecar.to_string()).unwrap();
    let status = opencode.check_or_update(true, None);
    assert_eq!(status.status, Status::UpToDate);
    assert_eq!(status.installed_version.as_deref(), Some("99.0.0"));
    assert_eq!(s.sidecar()["version"], "99.0.0");
}

#[test]
fn install_reports_why_it_cannot_run_without_writing() {
    let s = setup();
    let blocked = s.opencode(ORKA).install(Some(Status::AppLocationRequired));
    assert_eq!(blocked.status, Status::AppLocationRequired);
    let missing = OpenCode::new(
        None,
        false,
        s.config.clone(),
        ORKA,
        "default",
        Transport::Local,
    )
    .unwrap();
    assert_eq!(missing.install(None).status, Status::NotFound);
    let outdated = OpenCode::new(
        None,
        true,
        s.config.clone(),
        ORKA,
        "default",
        Transport::Local,
    )
    .unwrap();
    assert_eq!(outdated.install(None).status, Status::HostUpdateRequired);
    assert!(!s.config.exists());
    assert!(s.calls().is_empty());
}

#[test]
fn install_keeps_skill_folders_that_differ_and_installs_the_rest() {
    let s = setup();
    let theirs = s.config.join("skills/orka-operate/SKILL.md");
    fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    fs::write(&theirs, "someone else's skill").unwrap();
    let opencode = s.opencode(ORKA);
    let installed = opencode.install(None);
    assert_eq!(installed.status, Status::Installed);
    let kept = vec![shown(&s.config.join("skills/orka-operate"))];
    assert_eq!(installed.kept, kept);
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "someone else's skill");
    assert!(s.config.join("plugins/orka/index.ts").is_file());
    assert!(s
        .config
        .join("skills/orka-team-sessions/SKILL.md")
        .is_file());
    let sidecar = s.sidecar();
    assert!(sidecar["files"]
        .get("skills/orka-operate/SKILL.md")
        .is_none());
    assert_eq!(sidecar["files"].as_object().unwrap().len(), 5);
    assert_eq!(
        opencode.check_or_update(true, None).status,
        Status::UpToDate
    );

    // A skill the person edits after Orka installed it is theirs from then on.
    let edited = s.config.join("skills/orka-team-sessions/SKILL.md");
    fs::write(&edited, "edited").unwrap();
    assert_eq!(
        opencode.check_or_update(true, None).status,
        Status::UpToDate
    );
    assert_eq!(fs::read_to_string(&edited).unwrap(), "edited");

    // Removing keeps the edited skill, and installing again keeps it too.
    let removed = opencode.remove().unwrap();
    assert_eq!(
        removed.kept,
        [
            shown(&s.config.join("skills/orka-operate")),
            shown(&s.config.join("skills/orka-team-sessions")),
        ]
    );
    let again = opencode.install(None);
    assert_eq!(again.status, Status::Installed);
    assert_eq!(again.kept.len(), 2);
    assert_eq!(fs::read_to_string(&edited).unwrap(), "edited");

    // Once the person deletes a kept folder, an update installs Orka's copy.
    fs::remove_dir_all(edited.parent().unwrap()).unwrap();
    assert_eq!(opencode.inspect(None).status, Status::UpdateAvailable);
    let updated = opencode.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated);
    assert_eq!(updated.kept, kept);
    assert_eq!(
        fs::read(&edited).unwrap(),
        bundled("orka/skills/orka-team-sessions/SKILL.md")
    );
    assert_eq!(s.calls().len(), 1);
}

#[test]
fn install_explains_what_stops_it_and_writes_nothing() {
    let message = |s: &Setup| {
        let result = s.opencode(ORKA).install(None);
        assert_eq!(result.status, Status::InstallError);
        assert!(!s.config.join(SIDECAR).exists());
        assert!(s.calls().is_empty());
        result.message.unwrap()
    };
    // Another plugin under Orka's name.
    let s = setup();
    let plugin = s.config.join("plugins/orka/index.ts");
    fs::create_dir_all(plugin.parent().unwrap()).unwrap();
    fs::write(&plugin, "// someone else's plugin").unwrap();
    assert_eq!(
        message(&s),
        format!(
            "OpenCode already has a plugin at {} that Thencee didn’t install. Move it away, then try again.",
            plugin.display()
        )
    );
    assert_eq!(
        fs::read_to_string(&plugin).unwrap(),
        "// someone else's plugin"
    );
    assert!(!s.config.join("skills").exists());

    // A link below the top-level folders is not followed.
    let s = setup();
    let elsewhere = s.config.parent().unwrap().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::create_dir_all(s.config.join("plugins")).unwrap();
    symlink(&elsewhere, s.config.join("plugins/orka")).unwrap();
    assert_eq!(
        message(&s),
        format!(
            "Thencee won’t write into {}, because it’s a link or a file, not a folder. Move it away, then try again.",
            s.config.join("plugins/orka").display()
        )
    );
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);

    // Nor is a linked file.
    let s = setup();
    let skill = s.config.join("skills/orka-operate/SKILL.md");
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    fs::write(s.config.join("mine.md"), "mine").unwrap();
    symlink(s.config.join("mine.md"), &skill).unwrap();
    assert!(message(&s).starts_with(&format!("{} isn’t a regular file", skill.display())));
    assert!(!s.config.join("plugins").exists());

    // A folder Orka can't write to.
    let s = setup();
    fs::create_dir_all(&s.config).unwrap();
    fs::set_permissions(&s.config, fs::Permissions::from_mode(0o500)).unwrap();
    let reason = message(&s);
    fs::set_permissions(&s.config, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        reason,
        format!(
            "Couldn’t create the folder {}. Check that you can change {}, then try again.",
            s.config.join("plugins/orka").display(),
            s.config.display()
        )
    );
}

#[test]
fn linked_skills_and_plugins_folders_are_followed_only_to_the_persons_folders() {
    let s = setup();
    let dotfiles = s.config.parent().unwrap().join("dotfiles");
    for folder in ["skills", "plugins"] {
        fs::create_dir_all(dotfiles.join(folder)).unwrap();
        fs::create_dir_all(&s.config).unwrap();
        symlink(dotfiles.join(folder), s.config.join(folder)).unwrap();
    }
    let opencode = s.opencode(ORKA);
    assert_eq!(opencode.install(None).status, Status::Installed);
    assert_eq!(
        fs::read(dotfiles.join("plugins/orka/index.ts")).unwrap(),
        bundled("orka/opencode/index.ts")
    );
    assert!(dotfiles.join("skills/orka-operate/SKILL.md").is_file());
    assert!(fs::symlink_metadata(s.config.join("skills"))
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(opencode.inspect(None).status, Status::UpToDate);
    assert_eq!(opencode.remove().unwrap().status, Status::NotInstalled);
    assert_eq!(fs::read_dir(dotfiles.join("skills")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(dotfiles.join("plugins")).unwrap().count(), 0);
    assert!(s.config.join("skills").is_dir());

    // A link to a folder someone else owns, or to nothing, is refused.
    for target in [Path::new("/usr/share"), &dotfiles.join("missing")] {
        let s = setup();
        fs::create_dir_all(&s.config).unwrap();
        symlink(target, s.config.join("skills")).unwrap();
        let result = s.opencode(ORKA).install(None);
        assert_eq!(result.status, Status::InstallError);
        assert_eq!(
            result.message.unwrap(),
            format!(
                "Thencee won’t write into {}, because it links to a folder that is missing or that you don’t own. Move it away, then try again.",
                s.config.join("skills").display()
            )
        );
        assert!(!s.config.join("plugins").exists());
    }
}

#[test]
fn a_connector_the_person_deleted_stays_deleted() {
    let s = setup();
    let opencode = s.opencode(ORKA);
    opencode.install(None);
    let config = s.config.join("opencode.json");
    fs::write(&config, r#"{"mcp": {"servers": {}}}"#).unwrap();
    assert_eq!(opencode.inspect(None).status, Status::UpToDate);
    assert_eq!(
        opencode.check_or_update(true, None).status,
        Status::UpToDate
    );
    assert_eq!(s.calls().len(), 1);
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        r#"{"mcp": {"servers": {}}}"#
    );

    // Other changes still update, without adding the connector back.
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("0.3.0");
    fs::write(s.config.join(SIDECAR), sidecar.to_string()).unwrap();
    assert_eq!(opencode.check_or_update(true, None).status, Status::Updated);
    assert_eq!(s.calls().len(), 1);
    assert_eq!(s.sidecar()["connected"], true);

    // Installing again after Remove is a new setup, which adds it.
    opencode.remove().unwrap();
    assert_eq!(opencode.install(None).status, Status::Installed);
    assert_eq!(s.calls().len(), 2);
}

#[test]
fn opencode_registers_the_connector_in_the_folder_orka_reads() {
    let _lock = crate::tests::SERIAL
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let s = setup();
    let elsewhere = s.config.parent().unwrap().join("elsewhere");
    let previous = std::env::var_os("OPENCODE_CONFIG_DIR");
    std::env::set_var("OPENCODE_CONFIG_DIR", &elsewhere);
    let result = s.opencode(ORKA).install(None);
    match previous {
        Some(previous) => std::env::set_var("OPENCODE_CONFIG_DIR", previous),
        None => std::env::remove_var("OPENCODE_CONFIG_DIR"),
    }
    assert_eq!(result.status, Status::Installed);
    assert!(s.calls()[0].contains("||mcp add"));
    assert!(s.config.join("opencode.json").is_file());
    assert!(!elsewhere.exists());
}

#[test]
fn remove_deletes_only_unchanged_files_orka_wrote() {
    let s = setup();
    let opencode = s.opencode(ORKA);
    opencode.install(None);
    let config = fs::read(s.config.join("opencode.json")).unwrap();
    let notes = s.config.join("skills/orka-operate/notes.md");
    fs::write(&notes, "mine").unwrap();
    let edited = s.config.join("skills/orka-team-sessions/SKILL.md");
    fs::write(&edited, "edited").unwrap();
    let mine = s.config.join("skills/mine/SKILL.md");
    fs::create_dir_all(mine.parent().unwrap()).unwrap();
    fs::write(&mine, "mine").unwrap();
    let other = s.config.join("plugins/other.ts");
    fs::write(&other, "export default {}").unwrap();

    // Remove stays available while OpenCode itself is missing.
    let missing = OpenCode::new(
        None,
        false,
        s.config.clone(),
        ORKA,
        "default",
        Transport::Local,
    )
    .unwrap();
    let before = missing.inspect(None);
    assert_eq!(before.status, Status::NotFound);
    assert!(before.removable);
    assert_eq!(before.installed_version, Some(version()));

    let removed = missing.remove().unwrap();
    assert_eq!(removed.status, Status::NotFound);
    assert!(!removed.removable);
    assert_eq!(removed.installed_version, None);
    assert_eq!(
        removed.kept,
        [shown(&s.config.join("skills/orka-team-sessions"))]
    );
    assert!(!s.config.join("plugins/orka").exists());
    assert!(!s.config.join("skills/orka-project-context").exists());
    assert!(!s.config.join("skills/orka-operate/SKILL.md").exists());
    for kept in [&notes, &edited, &mine, &other] {
        assert!(kept.is_file(), "{}", kept.display());
    }
    // OpenCode has no command that removes a server, so the entry stays.
    assert_eq!(fs::read(s.config.join("opencode.json")).unwrap(), config);
    assert_eq!(opencode.remove().unwrap().status, Status::NotInstalled);

    // An unreadable sidecar can still be removed.
    opencode.install(None);
    fs::write(s.config.join(SIDECAR), "not json").unwrap();
    let damaged = opencode.inspect(None);
    assert_eq!(damaged.status, Status::UpdateAvailable);
    assert!(damaged.removable);
    assert!(!opencode.remove().unwrap().removable);
}

#[test]
fn remove_fails_with_its_reason_when_the_plugin_folder_became_a_link() {
    let s = setup();
    let opencode = s.opencode(ORKA);
    opencode.install(None);
    // GNU Stow and similar tools replace a folder with a link to their copy.
    let stowed = s.config.parent().unwrap().join("stow/orka");
    fs::create_dir_all(stowed.parent().unwrap()).unwrap();
    fs::rename(s.config.join("plugins/orka"), &stowed).unwrap();
    symlink(&stowed, s.config.join("plugins/orka")).unwrap();
    assert_eq!(
        opencode.remove().err().unwrap(),
        format!(
            "Thencee won’t delete files in {}, because it’s a link or a file, not a folder. Move it away, then try again.",
            s.config.join("plugins/orka").display()
        )
    );
    // The plugin and its record stay where the link leads, so Remove is
    // still offered. The skills Orka could reach are gone.
    assert!(stowed.join("index.ts").is_file());
    assert!(stowed
        .join(Path::new(SIDECAR).file_name().unwrap())
        .is_file());
    assert!(opencode.inspect(None).removable);
    assert!(!s.config.join("skills/orka-operate").exists());

    // Once the link is moved away, nothing of Orka's is left in OpenCode.
    fs::remove_file(s.config.join("plugins/orka")).unwrap();
    let after = opencode.inspect(None);
    assert_eq!(after.status, Status::NotInstalled);
    assert!(!after.removable);
    assert_eq!(fs::read_dir(s.config.join("skills")).unwrap().count(), 0);
}

#[test]
fn remove_keeps_its_record_while_a_linked_skills_folder_is_refused() {
    let s = setup();
    let opencode = s.opencode(ORKA);
    opencode.install(None);
    // The person moved skills/ into dotfiles they have since deleted.
    fs::remove_dir_all(s.config.join("skills")).unwrap();
    let dotfiles = s.config.parent().unwrap().join("dotfiles/skills");
    symlink(&dotfiles, s.config.join("skills")).unwrap();
    assert_eq!(
        opencode.remove().err().unwrap(),
        format!(
            "Thencee won’t delete files in {}, because it links to a folder that is missing or that you don’t own. Move it away, then try again.",
            s.config.join("skills").display()
        )
    );
    // The plugin is gone, and the record of the skills stays, so Remove is
    // still offered.
    assert!(!s.config.join("plugins/orka/index.ts").exists());
    assert!(s.config.join(SIDECAR).is_file());
    assert!(opencode.inspect(None).removable);

    fs::remove_file(s.config.join("skills")).unwrap();
    assert_eq!(opencode.remove().unwrap().status, Status::NotInstalled);
    assert!(!s.config.join(SIDECAR).exists());
}

#[test]
fn remove_handles_files_a_newer_orka_recorded() {
    let s = setup();
    let opencode = s.opencode(ORKA);
    opencode.install(None);
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("9.0.0");
    for path in ["commands/orka.md", "commands/orka-review.md", "notes.md"] {
        fs::create_dir_all(s.config.join(path).parent().unwrap()).unwrap();
        fs::write(s.config.join(path), "newer").unwrap();
        sidecar["files"][path] = json!(db::digest(b"newer"));
    }
    fs::write(s.config.join("commands/orka-review.md"), "edited").unwrap();
    fs::write(s.config.join(SIDECAR), sidecar.to_string()).unwrap();

    let removed = opencode.remove().unwrap();
    assert_eq!(removed.status, Status::NotInstalled);
    assert!(!s.config.join("commands/orka.md").exists());
    assert_eq!(
        fs::read_to_string(s.config.join("commands/orka-review.md")).unwrap(),
        "edited"
    );
    assert_eq!(
        removed.kept,
        [shown(&s.config.join("commands/orka-review.md"))]
    );
    // No Orka writes a file directly in the configuration folder.
    assert!(s.config.join("notes.md").is_file());
}

#[test]
fn a_failed_update_records_the_files_it_already_wrote() {
    let s = setup();
    let opencode = s.opencode(ORKA);
    opencode.install(None);
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("0.3.0");
    let older = [
        "plugins/orka/index.ts",
        "skills/orka-claude-handoff/SKILL.md",
        "skills/orka-operate/SKILL.md",
    ];
    for path in older {
        fs::write(s.config.join(path), "older").unwrap();
        sidecar["files"][path] = json!(db::digest(b"older"));
    }
    fs::write(s.config.join(SIDECAR), sidecar.to_string()).unwrap();

    // The update writes the plugin and the first skill, then can't write the next.
    let locked = s.config.join("skills/orka-operate");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    let failed = opencode.check_or_update(true, None);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(failed.status, Status::Error);
    assert_eq!(
        failed.message.unwrap(),
        format!(
            "Couldn’t write {}. Check that you can change {}, then try again.",
            locked.join("SKILL.md").display(),
            locked.display()
        )
    );
    let recorded = s.sidecar();
    for (path, bundled_path) in [
        ("plugins/orka/index.ts", "orka/opencode/index.ts"),
        (
            "skills/orka-claude-handoff/SKILL.md",
            "orka/skills/orka-claude-handoff/SKILL.md",
        ),
    ] {
        assert_eq!(recorded["files"][path], db::digest(&bundled(bundled_path)));
    }
    assert_eq!(
        recorded["files"]["skills/orka-operate/SKILL.md"],
        db::digest(b"older")
    );
    // The setup isn't this version yet, for this Orka or an older one.
    assert_eq!(recorded["version"], "0.3.0");
    assert_eq!(
        opencode.inspect(None).installed_version.as_deref(),
        Some("0.3.0")
    );

    // Orka still recognizes every file it wrote.
    assert_eq!(opencode.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(opencode.check_or_update(true, None).status, Status::Updated);
    let removed = opencode.remove().unwrap();
    assert!(removed.kept.is_empty(), "{:?}", removed.kept);
    assert!(!s.config.join("plugins/orka").exists());
}

#[test]
fn a_linked_folder_never_leads_into_another_assistants_folder() {
    let _lock = crate::tests::SERIAL
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let names = ["ORKA_TEST_HOME", "CODEX_HOME", "CLAUDE_CONFIG_DIR"];
    let previous = names.map(std::env::var_os);
    for (name, value) in
        names
            .into_iter()
            .zip([home.clone(), home.join(".codex"), home.join(".claude")])
    {
        std::env::set_var(name, value);
    }
    let cases = [
        ("skills", ".agents/skills", ".agents/skills"),
        ("skills", ".claude/skills/mine", ".claude/skills"),
        ("plugins", ".codex/plugins", ".codex"),
        ("skills", ".claude", ".claude"),
        ("plugins", ".pi/agent/extensions", ".pi/agent"),
        ("skills", ".gemini/config/plugins/orka/skills", ".gemini"),
    ];
    let results = cases.map(|(link, target, _)| {
        let s = setup();
        fs::create_dir_all(home.join(target)).unwrap();
        fs::create_dir_all(&s.config).unwrap();
        symlink(home.join(target), s.config.join(link)).unwrap();
        let before = fs::read_dir(home.join(target)).unwrap().count();
        let result = s.opencode(ORKA).install(None);
        let written = fs::read_dir(home.join(target)).unwrap().count() - before;
        (s.config.join(link), result, written)
    });
    for (name, value) in names.into_iter().zip(previous) {
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
    for ((link, result, written), (_, _, folder)) in results.into_iter().zip(cases) {
        assert_eq!(result.status, Status::InstallError);
        assert_eq!(
            result.message.unwrap(),
            format!(
                "Thencee won’t write into {}, because it links into ~/{folder}, which another assistant also reads. Link it to a different folder, then try again.",
                link.display()
            )
        );
        assert_eq!(written, 0, "{folder}");
    }
}

#[test]
fn a_linked_skills_folder_never_leads_into_pis_but_may_be_opencodes_own() {
    let _lock = crate::tests::SERIAL
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let previous = std::env::var_os("ORKA_TEST_HOME");
    std::env::set_var("ORKA_TEST_HOME", &home);
    let s = setup();
    let pi_skills = home.join(".pi/agent/skills");
    fs::create_dir_all(&pi_skills).unwrap();
    fs::create_dir_all(&s.config).unwrap();
    symlink(&pi_skills, s.config.join("skills")).unwrap();
    let into_pi = s.opencode(ORKA).install(None);
    // OpenCode's own skills folder, here a link, is not another assistant's.
    let config = config_dir().unwrap();
    let dotfiles = home.join("dotfiles/opencode-skills");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&dotfiles).unwrap();
    symlink(&dotfiles, config.join("skills")).unwrap();
    let own = OpenCode::new(
        Some(s.cli.clone()),
        false,
        config,
        ORKA,
        "default",
        Transport::Local,
    )
    .unwrap()
    .install(None);
    match previous {
        Some(value) => std::env::set_var("ORKA_TEST_HOME", value),
        None => std::env::remove_var("ORKA_TEST_HOME"),
    }
    assert_eq!(into_pi.status, Status::InstallError);
    assert_eq!(
        into_pi.message.unwrap(),
        format!(
            "Thencee won’t write into {}, because it links into ~/.pi/agent/skills, which another assistant also reads. Link it to a different folder, then try again.",
            s.config.join("skills").display()
        )
    );
    assert_eq!(fs::read_dir(&pi_skills).unwrap().count(), 0);
    assert_eq!(own.status, Status::Installed, "{:?}", own.message);
    assert!(dotfiles.join("orka-operate/SKILL.md").is_file());
}

#[test]
fn install_after_remove_moves_orkas_old_connector_to_the_current_app() {
    let s = setup();
    let opencode = s.opencode(ORKA);
    opencode.install(None);
    opencode.remove().unwrap();
    let moved = "/Users/someone/Applications/Orka.app/Contents/MacOS/portable-workspace-mac";
    let moved_app = s.opencode(moved);
    assert_eq!(moved_app.inspect(None).status, Status::NotInstalled);
    assert_eq!(moved_app.install(None).status, Status::Installed);
    assert_eq!(s.calls().len(), 2);
    assert!(s.calls()[1].ends_with(&format!("mcp add --global orka -- {moved} --orka-plugin")));
    assert_eq!(moved_app.inspect(None).status, Status::UpToDate);
}

#[test]
fn hosted_mcp_registers_a_remote_orka_server_with_its_url() {
    let s = setup();
    let opencode = s.hosted(HOSTED);
    assert_eq!(opencode.inspect(None).status, Status::NotInstalled);
    let installed = opencode.install(None);
    assert_eq!(
        installed.status,
        Status::Installed,
        "{:?}",
        installed.message
    );
    assert_eq!(
        s.calls(),
        [format!(
            "{}||mcp add --global orka --url {HOSTED}",
            s.config.parent().unwrap().display()
        )]
    );
    assert_eq!(
        s.servers(),
        json!({"orka": {"type": "remote", "url": HOSTED}})
    );
    // The hooks still run this Orka, and the sidecar records the URL.
    let sidecar = s.sidecar();
    assert_eq!(sidecar["command"], ORKA);
    assert_eq!(sidecar["url"], HOSTED);
    assert_eq!(sidecar["connected"], true);
    assert_eq!(
        fs::read(s.config.join("plugins/orka/index.ts")).unwrap(),
        bundled("orka/opencode/index.ts")
    );

    assert_eq!(opencode.inspect(None).status, Status::UpToDate);
    assert_eq!(opencode.install(None).status, Status::UpToDate);
    assert_eq!(
        opencode.check_or_update(true, None).status,
        Status::UpToDate
    );
    assert_eq!(s.calls().len(), 1);
}

#[test]
fn update_moves_orkas_local_connector_to_hosted_mcp_and_back() {
    let s = setup();
    let local = s.opencode(ORKA);
    local.install(None);
    assert_eq!(s.sidecar().get("url"), None);

    // The service starts accepting OpenCode.
    let hosted = s.hosted(HOSTED);
    assert_eq!(hosted.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(
        hosted.check_or_update(false, None).status,
        Status::UpdateAvailable
    );
    assert_eq!(s.calls().len(), 1);
    let updated = hosted.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated, "{:?}", updated.message);
    assert!(s.calls()[1].ends_with(&format!("mcp add --global orka --url {HOSTED}")));
    assert_eq!(
        s.servers(),
        json!({"orka": {"type": "remote", "url": HOSTED}})
    );
    assert_eq!(s.sidecar()["url"], HOSTED);
    assert_eq!(hosted.inspect(None).status, Status::UpToDate);

    // It stops: Orka's remote server goes back to the local connector.
    assert_eq!(local.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(local.check_or_update(true, None).status, Status::Updated);
    assert!(s.calls()[2].ends_with(&format!("mcp add --global orka -- {ORKA} --orka-plugin")));
    assert_eq!(s.sidecar().get("url"), None);
    assert_eq!(local.inspect(None).status, Status::UpToDate);
}

#[test]
fn settings_hears_when_an_update_moves_opencode_between_connectors() {
    let s = setup();
    s.opencode(ORKA).install(None);
    let held =
        |opencode: &OpenCode| opencode.check_or_update(true, Some(Status::AppLocationRequired));

    // While Orka runs from a disk image, the move to Hosted MCP waits.
    let hosted = s.hosted(HOSTED);
    let waiting = held(&hosted);
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(waiting.switch_held);
    assert_eq!(s.calls().len(), 1);
    let moved = hosted.check_or_update(true, None);
    assert_eq!(moved.status, Status::Updated, "{:?}", moved.message);
    assert!(moved.transport_changed);
    assert!(!moved.switch_held);
    assert!(!hosted.check_or_update(true, None).transport_changed);

    // A new Hosted MCP address isn't a move: OpenCode signs in the same way.
    let readdressed = s.hosted("https://orka.example.test/mcp/moved");
    let waiting = held(&readdressed);
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(!waiting.switch_held);
    let updated = readdressed.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated);
    assert!(!updated.transport_changed);

    // Back to the local connector is one.
    let local = s.opencode(ORKA);
    assert!(held(&local).switch_held);
    let back = local.check_or_update(true, None);
    assert_eq!(back.status, Status::Updated);
    assert!(back.transport_changed);

    // A newer plugin alone doesn't change how OpenCode connects.
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("0.3.0");
    fs::write(s.config.join(SIDECAR), sidecar.to_string()).unwrap();
    let waiting = held(&local);
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(!waiting.switch_held);
    let refreshed = local.check_or_update(true, None);
    assert_eq!(refreshed.status, Status::Updated);
    assert!(!refreshed.transport_changed);
    assert_eq!(s.calls().len(), 4);
}

#[test]
fn settings_shows_how_opencode_connects_only_through_orkas_own_server() {
    let hosted = Transport::Hosted(reqwest::Url::parse(HOSTED).unwrap());
    let shown = |status: HostStatus| (status.status, status.transport);
    let s = setup();
    let local = s.opencode(ORKA);
    assert_eq!(
        shown(local.install(None)),
        (Status::Installed, Some(Transport::Local))
    );
    // Before an update moves Orka's server, the row says where it goes.
    let service = s.hosted(HOSTED);
    assert_eq!(
        shown(service.inspect(None)),
        (Status::UpdateAvailable, Some(hosted.clone()))
    );
    assert_eq!(
        shown(service.check_or_update(true, None)),
        (Status::Updated, Some(hosted.clone()))
    );

    // Up to date, but not through a server of Orka's.
    let config = s.config.join("opencode.json");
    for (case, servers) in [
        ("deleted after Orka connected it", json!({})),
        (
            "the person's own",
            json!({"orka": {"type": "remote", "url": "https://mine.example.test/mcp"}}),
        ),
        ("unreadable", json!({"orka": {"type": "remote"}})),
    ] {
        fs::write(&config, json!({"mcp": {"servers": servers}}).to_string()).unwrap();
        assert_eq!(
            shown(service.inspect(None)),
            (Status::UpToDate, None),
            "{case}"
        );
    }

    // A newer Orka's setup stays as it is, so its server counts only while it
    // is the connector this Orka sets up.
    let orkas = json!({"mcp": {"servers": {"orka": {"type": "remote", "url": HOSTED}}}});
    fs::write(&config, orkas.to_string()).unwrap();
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("99.0.0");
    fs::write(s.config.join(SIDECAR), sidecar.to_string()).unwrap();
    assert_eq!(
        shown(service.inspect(None)),
        (Status::UpToDate, Some(hosted))
    );
    assert_eq!(shown(local.inspect(None)), (Status::UpToDate, None));
}

#[test]
fn a_service_change_rewrites_only_orkas_remote_server() {
    let s = setup();
    fs::create_dir_all(&s.config).unwrap();
    let others = json!({
        "docs": {"type": "remote", "url": "https://docs.example.test/mcp"},
        "tools": {"type": "local", "command": ["/usr/local/bin/tools"]},
    });
    fs::write(
        s.config.join("opencode.json"),
        json!({"mcp": {"servers": others}}).to_string(),
    )
    .unwrap();
    s.hosted(HOSTED).install(None);
    let moved = "https://orka.example.test/mcp/moved";
    let service = s.hosted(moved);
    assert_eq!(service.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(service.check_or_update(true, None).status, Status::Updated);
    assert_eq!(s.calls().len(), 2);
    assert!(s.calls()[1].ends_with(&format!("mcp add --global orka --url {moved}")));
    let mut servers = others;
    servers["orka"] = json!({"type": "remote", "url": moved});
    assert_eq!(s.servers(), servers);
    assert_eq!(s.sidecar()["url"], moved);
    assert_eq!(service.inspect(None).status, Status::UpToDate);
}

#[test]
fn the_persons_remote_orka_server_at_another_url_stays() {
    // Orka moved OpenCode to Hosted MCP, then the person pointed `orka` at
    // their own server.
    let s = setup();
    s.hosted(HOSTED).install(None);
    assert_eq!(s.servers()["orka"]["url"], HOSTED);
    let mine = json!({"mcp": {"servers": {"orka": {"type": "remote", "url": "https://mine.example.test/mcp"}}}});
    fs::write(s.config.join("opencode.json"), mine.to_string()).unwrap();
    for other in [
        s.hosted(HOSTED),
        s.hosted("https://orka.example.test/mcp/moved"),
        s.opencode(ORKA),
    ] {
        assert_eq!(other.inspect(None).status, Status::UpToDate);
        assert_eq!(other.check_or_update(true, None).status, Status::UpToDate);
    }
    assert_eq!(s.calls().len(), 1);
    assert_eq!(
        fs::read_to_string(s.config.join("opencode.json")).unwrap(),
        mine.to_string()
    );

    // Before any setup of Orka's, Orka can't tell it from a server Orka
    // added before Remove, so Install says so and writes nothing.
    for config in [
        mine,
        // OpenCode 1.x's shape.
        json!({"mcp": {"orka": {"type": "remote", "url": "https://mine.example.test/mcp"}}}),
    ] {
        let s = setup();
        fs::create_dir_all(&s.config).unwrap();
        fs::write(s.config.join("opencode.json"), config.to_string()).unwrap();
        for opencode in [s.hosted(HOSTED), s.opencode(ORKA)] {
            let result = opencode.install(None);
            assert_eq!(result.status, Status::InstallError, "{config}");
            assert_eq!(result.message.as_deref(), Some(ELSEWHERE));
        }
        assert!(s.calls().is_empty());
        assert_eq!(
            fs::read_to_string(s.config.join("opencode.json")).unwrap(),
            config.to_string()
        );
        assert_eq!(fs::read_dir(&s.config).unwrap().count(), 1);
    }
}

#[test]
fn after_remove_install_stops_at_the_remote_server_left_for_another_service() {
    // OpenCode can't remove the server Orka added, and Remove deletes Orka's
    // record of it, so Orka can't tell it from the person's.
    let moved = reqwest::Url::parse("https://orka.example.test/mcp/moved").unwrap();
    // The service's Hosted MCP moved, or the service stopped accepting
    // OpenCode.
    for now in [Transport::Hosted(moved), Transport::Local] {
        let s = setup();
        let opencode = s.hosted(HOSTED);
        opencode.install(None);
        opencode.remove().unwrap();
        let config = fs::read_to_string(s.config.join("opencode.json")).unwrap();
        let result = s.connecting(ORKA, now.clone()).install(None);
        assert_eq!(result.status, Status::InstallError);
        assert_eq!(result.message.as_deref(), Some(ELSEWHERE));
        assert_eq!(s.calls().len(), 1);
        assert_eq!(
            fs::read_to_string(s.config.join("opencode.json")).unwrap(),
            config
        );
        assert!(!s.config.join(SIDECAR).exists());
        assert!(!s.config.join("plugins/orka/index.ts").exists());

        // Once the person deletes it, Install adds this Orka's connector.
        fs::write(s.config.join("opencode.json"), "{}").unwrap();
        let installed = s.connecting(ORKA, now).install(None);
        assert_eq!(
            installed.status,
            Status::Installed,
            "{:?}",
            installed.message
        );
        assert_eq!(s.calls().len(), 2);
    }
}

#[test]
fn install_takes_a_remote_server_at_the_service_url_as_orkas() {
    // Remove leaves the `orka` entry, and the person may have added the same
    // server themselves. Either way it is already what Orka would add.
    let removed = setup();
    let opencode = removed.hosted(HOSTED);
    opencode.install(None);
    opencode.remove().unwrap();
    assert!(!removed.config.join(SIDECAR).exists());
    let added = setup();
    fs::create_dir_all(&added.config).unwrap();
    fs::write(
        added.config.join("opencode.json"),
        json!({"mcp": {"servers": {"orka": {"type": "remote", "url": HOSTED}}}}).to_string(),
    )
    .unwrap();
    for (s, calls) in [(removed, 1), (added, 0)] {
        assert_eq!(s.hosted(HOSTED).install(None).status, Status::Installed);
        assert_eq!(s.calls().len(), calls);
        assert_eq!(s.sidecar()["url"], HOSTED);
        // So a service change moves it, as it would Orka's own.
        let moved = "https://orka.example.test/mcp/moved";
        let service = s.hosted(moved);
        assert_eq!(service.check_or_update(true, None).status, Status::Updated);
        assert_eq!(s.calls().len(), calls + 1);
        assert_eq!(s.servers()["orka"], json!({"type": "remote", "url": moved}));
        assert_eq!(s.sidecar()["url"], moved);
    }
}

#[test]
fn another_server_at_the_hosted_url_stops_the_install_with_nothing_written() {
    let thencee = "OpenCode already connects to this Thencee service through “thencee”, so Thencee changed nothing. Remove “thencee” from OpenCode’s configuration, then try again.";
    for (file, config) in [
        (
            "opencode.json",
            json!({"mcp": {"servers": {"thencee": {"type": "remote", "url": HOSTED}}}})
                .to_string(),
        ),
        // The case of the host, a default port and a trailing slash don't
        // matter.
        (
            "opencode.json",
            json!({"mcp": {"servers": {"thencee": {"type": "remote", "url": "HTTPS://Orka.Example.Test:443/mcp/hosted/"}}}})
                .to_string(),
        ),
        // OpenCode 1.x's shape, in another configuration file.
        (
            "opencode.jsonc",
            format!("// Mine\n{{\"mcp\": {{\"thencee\": {{\"type\": \"remote\", \"url\": \"{HOSTED}\",}},}},}}\n"),
        ),
    ] {
        let s = setup();
        fs::create_dir_all(&s.config).unwrap();
        fs::write(s.config.join(file), &config).unwrap();
        let result = s.hosted(HOSTED).install(None);
        assert_eq!(result.status, Status::InstallError, "{config}");
        assert_eq!(result.message.as_deref(), Some(thencee));
        assert!(s.calls().is_empty());
        assert_eq!(fs::read_to_string(s.config.join(file)).unwrap(), config);
        assert_eq!(fs::read_dir(&s.config).unwrap().count(), 1);
    }

    // A server at another URL, or one turned off, doesn't count.
    for other in [
        json!({"type": "remote", "url": "https://orka.example.test/mcp/other"}),
        json!({"type": "remote", "url": "https://other.example.test/mcp/hosted"}),
        json!({"type": "remote", "url": HOSTED, "enabled": false}),
        json!({"type": "local", "command": [ORKA, "--orka-plugin"]}),
    ] {
        let s = setup();
        fs::create_dir_all(&s.config).unwrap();
        let config = json!({"mcp": {"servers": {"thencee": other}}});
        fs::write(s.config.join("opencode.json"), config.to_string()).unwrap();
        assert_eq!(s.hosted(HOSTED).install(None).status, Status::Installed);
        assert_eq!(s.servers()["thencee"], other);
        assert_eq!(
            s.servers()["orka"],
            json!({"type": "remote", "url": HOSTED})
        );
    }

    // Moving Orka's local connector to Hosted MCP stops too.
    let s = setup();
    s.opencode(ORKA).install(None);
    let mut config: Value =
        serde_json::from_slice(&fs::read(s.config.join("opencode.json")).unwrap()).unwrap();
    config["mcp"]["servers"]["thencee"] = json!({"type": "remote", "url": HOSTED});
    fs::write(s.config.join("opencode.json"), config.to_string()).unwrap();
    let sidecar = s.sidecar();
    let result = s.hosted(HOSTED).check_or_update(true, None);
    assert_eq!(result.status, Status::Error);
    assert_eq!(result.message.as_deref(), Some(thencee));
    assert_eq!(s.calls().len(), 1);
    assert_eq!(s.servers()["orka"]["type"], "local");
    assert_eq!(s.sidecar(), sidecar);
}

#[test]
fn a_remote_server_the_cli_did_not_write_fails_the_install() {
    // OpenCode says it added the server, but the configuration has a local
    // one, another URL, or nothing.
    for written in [
        Some(json!({"type": "local", "command": [ORKA, "--orka-plugin"]})),
        Some(json!({"type": "remote", "url": "https://orka.example.test/mcp/other"})),
        None,
    ] {
        let s = setup();
        let entry = written.as_ref().map(Value::to_string).unwrap_or_default();
        fs::write(
            &s.cli,
            format!(
                r#"#!/bin/sh
printf '%s\n' "$*" >> '{calls}'
config="$XDG_CONFIG_HOME/opencode"
mkdir -p "$config"
case "$*" in
  *--url*) [ -n '{entry}' ] && printf '{{"mcp":{{"servers":{{"orka":%s}}}}}}' '{entry}' > "$config/opencode.json" ;;
  *) printf '{{"mcp":{{"servers":{{"orka":{{"type":"local","command":["{ORKA}","--orka-plugin"]}}}}}}}}' > "$config/opencode.json" ;;
esac
exit 0
"#,
                calls = s.calls.display()
            ),
        )
        .unwrap();
        let result = s.hosted(HOSTED).install(None);
        assert_eq!(result.status, Status::InstallError, "{written:?}");
        assert_eq!(
            result.message.as_deref(),
            Some("OpenCode didn’t add Thencee’s connector to its configuration. Try again.")
        );
        // Orka records the files it wrote, but neither this version nor a
        // remote server of its own.
        let sidecar = s.sidecar();
        assert_eq!(sidecar["version"], "");
        assert_eq!(sidecar.get("url"), None);
        assert_eq!(s.calls().len(), 1);
    }
}

#[test]
fn a_remote_server_the_cli_wrote_before_failing_is_still_orkas() {
    // OpenCode wrote the server, then failed or ran out of time.
    let s = setup();
    s.opencode(ORKA).install(None);
    let cli = fs::read_to_string(&s.cli).unwrap();
    fs::write(&s.cli, format!("{cli}sys.exit(1)\n")).unwrap();
    let result = s.hosted(HOSTED).check_or_update(true, None);
    assert_eq!(result.status, Status::Error);
    assert_eq!(
        result.message.as_deref(),
        Some(
            "OpenCode couldn’t add Thencee’s connector. Check that OpenCode opens, then try again."
        )
    );
    assert_eq!(
        s.servers()["orka"],
        json!({"type": "remote", "url": HOSTED})
    );
    assert_eq!(s.sidecar()["url"], HOSTED);

    // So a service change still moves it.
    fs::write(&s.cli, cli).unwrap();
    let moved = "https://orka.example.test/mcp/moved";
    assert_eq!(
        s.hosted(moved).check_or_update(true, None).status,
        Status::Updated
    );
    assert!(s.calls()[2].ends_with(&format!("mcp add --global orka --url {moved}")));
}

#[test]
fn an_orka_server_the_person_turned_off_stays_off() {
    // `mcp add` would replace the entry whole and turn it back on, as
    // OpenCode 2.5.1 does, so a move leaves it as it is.
    let hosted = || Transport::Hosted(reqwest::Url::parse(HOSTED).unwrap());
    for (before, after) in [(Transport::Local, hosted()), (hosted(), Transport::Local)] {
        let s = setup();
        s.connecting(ORKA, before).install(None);
        let path = s.config.join("opencode.json");
        let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        config["mcp"]["servers"]["orka"]["enabled"] = json!(false);
        fs::write(&path, config.to_string()).unwrap();
        let off = fs::read(&path).unwrap();
        let opencode = s.connecting(ORKA, after);
        assert_eq!(opencode.inspect(None).status, Status::UpToDate);
        assert_eq!(
            opencode.check_or_update(true, None).status,
            Status::UpToDate
        );
        assert_eq!(s.calls().len(), 1);
        assert_eq!(fs::read(&path).unwrap(), off);

        // Turned back on, it is Orka's again, and Update moves it.
        config["mcp"]["servers"]["orka"]["enabled"] = json!(true);
        fs::write(&path, config.to_string()).unwrap();
        assert_eq!(opencode.inspect(None).status, Status::UpdateAvailable);
        assert_eq!(opencode.check_or_update(true, None).status, Status::Updated);
        assert_eq!(s.calls().len(), 2);
    }
}

#[test]
fn a_move_that_stopped_partway_is_announced_by_the_update_that_finishes_it() {
    let s = setup();
    s.opencode(ORKA).install(None);
    let cli = fs::read_to_string(&s.cli).unwrap();
    for (service, server) in [
        (s.hosted(HOSTED), json!({"type": "remote", "url": HOSTED})),
        (
            s.opencode(ORKA),
            json!({"type": "local", "command": [ORKA, "--orka-plugin"]}),
        ),
    ] {
        // OpenCode wrote the server, then failed or ran out of time.
        fs::write(&s.cli, format!("{cli}sys.exit(1)\n")).unwrap();
        assert_eq!(service.check_or_update(true, None).status, Status::Error);
        assert_eq!(s.servers()["orka"], server);
        fs::write(&s.cli, &cli).unwrap();
        let calls = s.calls().len();

        let waiting = service.check_or_update(true, Some(Status::AppLocationRequired));
        assert_eq!(waiting.status, Status::AppLocationRequired);
        assert!(waiting.switch_held);
        let finished = service.check_or_update(true, None);
        assert_eq!(finished.status, Status::Updated, "{:?}", finished.message);
        assert!(finished.transport_changed);
        // The server was already in place.
        assert_eq!(s.calls().len(), calls);
        assert_eq!(service.inspect(None).status, Status::UpToDate);
    }
}

#[test]
fn a_move_orka_quit_during_is_announced_by_the_update_that_finishes_it() {
    let s = setup();
    s.opencode(ORKA).install(None);
    // The record on disk while OpenCode's CLI runs is what Orka leaves if it
    // quits then.
    let record = s.config.join("record-while-the-cli-ran");
    let cli = fs::read_to_string(&s.cli).unwrap();
    fs::write(
        &s.cli,
        format!(
            "{cli}import shutil\nshutil.copy(os.path.join(folder, {SIDECAR:?}), {:?})\n",
            record.display().to_string()
        ),
    )
    .unwrap();
    for service in [s.hosted(HOSTED), s.opencode(ORKA)] {
        assert_eq!(service.check_or_update(true, None).status, Status::Updated);
        fs::copy(&record, s.config.join(SIDECAR)).unwrap();
        let finished = service.check_or_update(true, None);
        assert_eq!(finished.status, Status::Updated, "{:?}", finished.message);
        assert!(finished.transport_changed);
    }
}

#[test]
fn an_update_that_stopped_before_opencode_moved_is_no_move() {
    let s = setup();
    s.opencode(ORKA).install(None);
    // OpenCode failed before it wrote anything.
    fs::write(&s.cli, "#!/bin/sh\nexit 1\n").unwrap();
    assert_eq!(
        s.hosted(HOSTED).check_or_update(true, None).status,
        Status::Error
    );
    // The service stops offering Hosted MCP, and OpenCode never left the
    // local connector.
    assert_eq!(s.opencode(ORKA).inspect(None).status, Status::UpToDate);
}

#[test]
fn a_move_left_partway_waits_only_while_orkas_server_is_in_place() {
    for (case, servers) in [
        ("deleted", json!({})),
        (
            "the person's own",
            json!({"orka": {"type": "remote", "url": "https://mine.example.test/mcp"}}),
        ),
    ] {
        let s = setup();
        s.opencode(ORKA).install(None);
        let cli = fs::read_to_string(&s.cli).unwrap();
        // OpenCode wrote the server, then failed or ran out of time.
        fs::write(&s.cli, format!("{cli}sys.exit(1)\n")).unwrap();
        let hosted = s.hosted(HOSTED);
        assert_eq!(hosted.check_or_update(true, None).status, Status::Error);
        // Then the person changed it.
        fs::write(
            s.config.join("opencode.json"),
            json!({"mcp": {"servers": servers}}).to_string(),
        )
        .unwrap();
        assert_eq!(hosted.inspect(None).status, Status::UpToDate, "{case}");
    }
}

#[test]
fn orka_records_its_hosted_mcp_server_when_it_finds_one_in_place() {
    // Orka quit after OpenCode wrote the server and before it recorded it, or
    // the person added Orka's connector themselves.
    let s = setup();
    s.opencode(ORKA).install(None);
    let remote = json!({"type": "remote", "url": HOSTED});
    fs::write(
        s.config.join("opencode.json"),
        json!({"mcp": {"servers": {"orka": remote}}}).to_string(),
    )
    .unwrap();
    let service = s.hosted(HOSTED);
    assert_eq!(service.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(service.check_or_update(true, None).status, Status::Updated);
    assert_eq!(s.calls().len(), 1);
    assert_eq!(s.sidecar()["url"], HOSTED);

    // So a service change still moves it.
    let moved = "https://orka.example.test/mcp/moved";
    assert_eq!(
        s.hosted(moved).check_or_update(true, None).status,
        Status::Updated
    );
    assert!(s.calls()[1].ends_with(&format!("mcp add --global orka --url {moved}")));
}

#[test]
fn an_opencode_too_old_for_orka_keeps_its_local_connector() {
    let s = setup();
    s.opencode(ORKA).install(None);
    let config = fs::read(s.config.join("opencode.json")).unwrap();
    let url = reqwest::Url::parse(HOSTED).unwrap();
    let outdated = OpenCode::new(
        None,
        true,
        s.config.clone(),
        ORKA,
        "default",
        Transport::Hosted(url),
    )
    .unwrap();
    assert_eq!(outdated.inspect(None).status, Status::HostUpdateRequired);
    assert_eq!(
        outdated.check_or_update(true, None).status,
        Status::HostUpdateRequired
    );
    assert_eq!(outdated.install(None).status, Status::HostUpdateRequired);
    assert_eq!(fs::read(s.config.join("opencode.json")).unwrap(), config);
    assert_eq!(s.calls().len(), 1);
}

#[test]
fn the_config_folder_follows_xdg_config_home() {
    let home = Path::new("/Users/someone");
    assert_eq!(
        config_folder(home, Some("/custom".into())),
        Path::new("/custom/opencode")
    );
    for configured in [None, Some("".into()), Some("relative".into())] {
        assert_eq!(
            config_folder(home, configured),
            Path::new("/Users/someone/.config/opencode")
        );
    }
}

#[test]
fn jsonc_reads_comments_and_trailing_commas_outside_strings() {
    let value = jsonc(
        "\u{feff}// a\n{ \"a\": \"x // y /* z */\", /* b */ \"b\": [1, 2,], \"c\": \"q\\\"//\", }\n",
    )
    .unwrap();
    assert_eq!(
        value,
        json!({"a": "x // y /* z */", "b": [1, 2], "c": "q\"//"})
    );
    assert!(jsonc("{ \"a\": ").is_none());
}

#[test]
fn a_change_of_account_signs_opencode_out_with_the_folders_orka_reads() {
    let s = setup();
    let hosted = s.hosted(HOSTED);
    assert_eq!(hosted.install(None).status, Status::Installed);
    let folders = format!("{}|", s.config.parent().unwrap().display());
    let before = s.calls().len();
    // The sign-out starts OpenCode's service, which Orka then stops again.
    assert_eq!(hosted.sign_out_of_orka(), SignOut::Done);
    assert_eq!(
        s.calls()[before..],
        [
            format!("{folders}|service status"),
            format!("{folders}|mcp logout orka"),
            format!("{folders}|service stop"),
        ]
    );
    // A service that runs stays.
    fs::write(s.calls.with_file_name("service"), "http://127.0.0.1:4096").unwrap();
    let before = s.calls().len();
    assert_eq!(hosted.sign_out_of_orka(), SignOut::Done);
    assert_eq!(
        s.calls()[before..],
        [
            format!("{folders}|service status"),
            format!("{folders}|mcp logout orka"),
        ]
    );
}

#[test]
fn opencode_is_asked_again_while_its_service_starts() {
    let s = setup();
    let hosted = s.hosted(HOSTED);
    hosted.install(None);
    let failures = s.calls.with_file_name("sign-out-failures");
    let sign_outs = || {
        s.calls()
            .iter()
            .filter(|call| call.ends_with("mcp logout orka"))
            .count()
    };
    // OpenCode's service doesn't know its servers on its first request.
    fs::write(&failures, "1").unwrap();
    assert_eq!(hosted.sign_out_of_orka(), SignOut::Done);
    assert_eq!(sign_outs(), 2);
    // It never does, so the person signs OpenCode out.
    fs::write(&failures, "3").unwrap();
    assert_eq!(hosted.sign_out_of_orka(), SignOut::Left);
    assert_eq!(sign_outs(), 5);
    assert!(s.calls().last().unwrap().ends_with("service stop"));
}

#[test]
fn only_orkas_hosted_mcp_server_turned_on_holds_a_sign_in_of_orkas() {
    let s = setup();
    let local = s.opencode(ORKA);
    local.install(None);
    assert_eq!(local.sign_out_of_orka(), SignOut::Nothing);

    let hosted = s.hosted(HOSTED);
    assert_eq!(hosted.check_or_update(true, None).status, Status::Updated);
    let path = s.config.join("opencode.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["mcp"]["servers"]["orka"]["enabled"] = json!(false);
    fs::write(&path, config.to_string()).unwrap();
    assert_eq!(hosted.sign_out_of_orka(), SignOut::Nothing);
    // The person's own remote server.
    config["mcp"]["servers"]["orka"] =
        json!({"type": "remote", "url": "https://elsewhere.example.test/mcp"});
    fs::write(&path, config.to_string()).unwrap();
    assert_eq!(hosted.sign_out_of_orka(), SignOut::Nothing);
    assert!(!s
        .calls()
        .iter()
        .any(|call| call.ends_with("mcp logout orka")));
}
