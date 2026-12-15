use super::super::{global::shown, Status};
use super::*;
use crate::db;
use serde_json::json;
use std::{
    io::Read,
    os::unix::fs::{symlink, PermissionsExt},
};

const ORKA: &str = "/Applications/Orka.app/Contents/MacOS/portable-workspace-mac";
const SKILLS: [&str; 5] = [
    "orka-claude-handoff",
    "orka-operate",
    "orka-project-context",
    "orka-share-selected",
    "orka-team-sessions",
];

struct Setup {
    _home: tempfile::TempDir,
    agent: PathBuf,
    cli: PathBuf,
    calls: PathBuf,
}

fn executable(path: &Path, script: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, script).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A temporary Pi agent folder and a CLI that records each call and, like
/// `pi mcp add` and `pi mcp remove`, changes `$PI_CODING_AGENT_DIR/mcp.json`.
fn setup() -> Setup {
    let home = tempfile::tempdir().unwrap();
    let base = home.path().canonicalize().unwrap();
    let agent = base.join("pi/agent");
    let cli = base.join("bin/pi");
    let calls = base.join("calls");
    executable(
        &cli,
        &format!(
            r#"#!/bin/sh
printf '%s|%s\n' "$PI_CODING_AGENT_DIR" "$*" >> '{}'
config="$PI_CODING_AGENT_DIR/mcp.json"
case "$1 $2 $3" in
  "mcp add orka")
    [ "$4 $5 $6" = "--exposure direct --" ] || exit 2
    shift 6
    command=$1
    shift
    args=""
    for part in "$@"; do args="$args${{args:+,}}\"$part\""; done
    mkdir -p "$PI_CODING_AGENT_DIR"
    printf '{{"mcpServers":{{"orka":{{"command":"%s","args":[%s],"exposure":"direct"}}}}}}' "$command" "$args" > "$config" ;;
  "mcp remove orka")
    printf '{{"mcpServers":{{}}}}' > "$config" ;;
  *) exit 2 ;;
esac
"#,
            calls.display()
        ),
    );
    Setup {
        _home: home,
        agent,
        cli,
        calls,
    }
}

impl Setup {
    fn pi(&self, command: &str) -> Pi {
        Pi::new(
            Some(self.cli.clone()),
            false,
            self.agent.clone(),
            command,
            "default",
        )
        .unwrap()
    }

    /// The same setup while Pi's CLI isn't found.
    fn without_cli(&self) -> Pi {
        Pi::new(None, false, self.agent.clone(), ORKA, "default").unwrap()
    }

    fn calls(&self) -> Vec<String> {
        fs::read_to_string(&self.calls)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn sidecar(&self) -> Value {
        serde_json::from_slice(&fs::read(self.agent.join(SIDECAR)).unwrap()).unwrap()
    }

    fn mcp(&self) -> PathBuf {
        self.agent.join(MCP)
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
fn install_writes_the_extension_skills_and_sidecar_and_registers_once() {
    let s = setup();
    let pi = s.pi(ORKA);
    assert_eq!(pi.inspect(None).status, Status::NotInstalled);
    let installed = pi.install(None);
    assert_eq!(installed.status, Status::Installed);
    assert_eq!(installed.installed_version, Some(version()));
    assert!(installed.removable);
    assert_eq!(
        fs::read(s.agent.join("extensions/orka/index.ts")).unwrap(),
        bundled("orka/pi/index.ts")
    );
    for skill in SKILLS {
        assert_eq!(
            fs::read(s.agent.join(format!("skills/{skill}/SKILL.md"))).unwrap(),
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
        sidecar["files"]["extensions/orka/index.ts"],
        db::digest(&bundled("orka/pi/index.ts"))
    );
    assert_eq!(
        s.calls(),
        [format!(
            "{}|mcp add orka --exposure direct -- {ORKA} --orka-plugin",
            s.agent.display()
        )]
    );

    // Running it again changes nothing and doesn't call Pi.
    let config = fs::read(s.mcp()).unwrap();
    assert_eq!(pi.inspect(None).status, Status::UpToDate);
    assert_eq!(pi.install(None).status, Status::UpToDate);
    assert_eq!(pi.check_or_update(true, None).status, Status::UpToDate);
    assert_eq!(s.calls().len(), 1);
    assert_eq!(fs::read(s.mcp()).unwrap(), config);
}

#[test]
fn an_existing_orka_connector_is_kept_and_mcp_json_is_never_written() {
    for config in [
        // The connector the plugin guide used to set up by hand.
        "{\"mcpServers\": {\"orka\": {\"command\": \"/Users/someone/orka/libexec/orka-mcp\", \"args\": [\"--orka-plugin\"], \"exposure\": \"direct\"}}}",
        // Pi accepts a byte order mark, and HTTP servers.
        "\u{feff}{\"mcpServers\": {\"orka\": {\"url\": \"https://example.invalid/mcp\"}}}",
        // An Orka app's connector for another profile.
        "{\"mcpServers\": {\"orka\": {\"command\": \"/Old/Orka.app/Contents/MacOS/portable-workspace-mac\", \"args\": [\"--orka-plugin\", \"--profile\", \"work\"]}}}",
    ] {
        let s = setup();
        fs::create_dir_all(&s.agent).unwrap();
        fs::write(s.mcp(), config).unwrap();
        let pi = s.pi(ORKA);
        assert_eq!(pi.install(None).status, Status::Installed);
        assert!(s.calls().is_empty());
        assert_eq!(fs::read_to_string(s.mcp()).unwrap(), config);
        assert_eq!(pi.check_or_update(true, None).status, Status::UpToDate);
        assert!(s.calls().is_empty());

        // Remove leaves the person's own connector and says so.
        let removed = pi.remove().unwrap();
        assert_eq!(removed.status, Status::NotInstalled);
        assert_eq!(
            removed.message.as_deref(),
            Some("The orka connector stays in Pi’s configuration until you remove it there.")
        );
        assert!(s.calls().is_empty());
        assert_eq!(fs::read_to_string(s.mcp()).unwrap(), config);
    }
}

#[test]
fn update_refreshes_an_older_setup_and_a_moved_app() {
    let s = setup();
    let pi = s.pi(ORKA);
    pi.install(None);
    let extension = s.agent.join("extensions/orka/index.ts");
    let retired = s.agent.join("skills/orka-retired/SKILL.md");
    fs::create_dir_all(retired.parent().unwrap()).unwrap();
    fs::write(&retired, "retired").unwrap();
    fs::write(&extension, "// an older extension").unwrap();
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("0.3.0");
    sidecar["files"]["extensions/orka/index.ts"] = json!(db::digest(b"// an older extension"));
    sidecar["files"]["skills/orka-retired/SKILL.md"] = json!(db::digest(b"retired"));
    fs::write(s.agent.join(SIDECAR), sidecar.to_string()).unwrap();

    let before = pi.inspect(None);
    assert_eq!(before.status, Status::UpdateAvailable);
    assert_eq!(before.installed_version.as_deref(), Some("0.3.0"));
    assert_eq!(
        pi.check_or_update(false, None).status,
        Status::UpdateAvailable
    );
    assert_eq!(
        pi.check_or_update(true, Some(Status::AppLocationRequired))
            .status,
        Status::AppLocationRequired
    );
    assert_eq!(
        fs::read_to_string(&extension).unwrap(),
        "// an older extension"
    );
    let updated = pi.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated);
    assert_eq!(updated.installed_version, Some(version()));
    assert_eq!(fs::read(&extension).unwrap(), bundled("orka/pi/index.ts"));
    assert!(!s.agent.join("skills/orka-retired").exists());
    assert_eq!(s.calls().len(), 1);

    // Orka moved: the sidecar and the connector Orka registered follow it.
    let moved = s.pi("/Users/someone/Applications/Orka.app/Contents/MacOS/portable-workspace-mac");
    assert_eq!(moved.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(moved.check_or_update(true, None).status, Status::Updated);
    assert_eq!(s.calls().len(), 2);
    assert!(s.calls()[1].ends_with(
        "mcp add orka --exposure direct -- /Users/someone/Applications/Orka.app/Contents/MacOS/portable-workspace-mac --orka-plugin"
    ));
    assert_eq!(s.sidecar()["command"], moved.setup.command);
    assert_eq!(moved.inspect(None).status, Status::UpToDate);
}

#[test]
fn a_newer_setup_is_not_downgraded() {
    let s = setup();
    let pi = s.pi(ORKA);
    pi.install(None);
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("99.0.0");
    fs::write(s.agent.join(SIDECAR), sidecar.to_string()).unwrap();
    let status = pi.check_or_update(true, None);
    assert_eq!(status.status, Status::UpToDate);
    assert_eq!(status.installed_version.as_deref(), Some("99.0.0"));
    assert_eq!(s.sidecar()["version"], "99.0.0");
}

#[test]
fn install_reports_why_it_cannot_run_without_writing() {
    let s = setup();
    let blocked = s.pi(ORKA).install(Some(Status::AppLocationRequired));
    assert_eq!(blocked.status, Status::AppLocationRequired);
    assert_eq!(s.without_cli().install(None).status, Status::NotFound);
    let outdated = Pi::new(None, true, s.agent.clone(), ORKA, "default").unwrap();
    assert_eq!(outdated.install(None).status, Status::HostUpdateRequired);
    assert!(!s.agent.exists());
    assert!(s.calls().is_empty());
}

#[test]
fn pi_older_than_1_6_needs_an_update() {
    let s = setup();
    for (reported, expected) in [
        ("1.5.2\n", Some(Version::new(1, 5, 2))),
        ("1.7.0\n", Some(Version::new(1, 7, 0))),
        ("not a version\n", None),
    ] {
        let cli = s.agent.parent().unwrap().join("bin/old-pi");
        executable(&cli, &format!("#!/bin/sh\nprintf '{reported}'\n"));
        assert_eq!(installed_version(&cli, &s.agent), expected);
    }
    assert!(Version::new(1, 5, 2).cmp_precedence(&MINIMUM).is_lt());
    assert!(Version::new(1, 6, 0).cmp_precedence(&MINIMUM).is_eq());
}

#[test]
fn the_pi_orka_finds_must_be_1_6_or_later() {
    let _lock = crate::tests::SERIAL
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let home = tempfile::tempdir().unwrap();
    let previous = std::env::var_os("ORKA_TEST_HOME");
    std::env::set_var("ORKA_TEST_HOME", home.path());
    // The first place Orka looks for Pi, as Pi's installer puts it there.
    let cli = home.path().join(".local/bin/pi");
    let statuses = ["1.5.2", "1.6.0", "1.7.0"].map(|reported| {
        executable(&cli, &format!("#!/bin/sh\necho '{reported}'\n"));
        let pi = Pi::current().unwrap();
        (pi.setup.cli.clone(), pi.inspect(None).status)
    });
    match previous {
        Some(value) => std::env::set_var("ORKA_TEST_HOME", value),
        None => std::env::remove_var("ORKA_TEST_HOME"),
    }
    assert_eq!(
        statuses,
        [
            (None, Status::HostUpdateRequired),
            (Some(cli.clone()), Status::NotInstalled),
            (Some(cli), Status::NotInstalled),
        ]
    );
}

#[test]
fn install_keeps_skill_folders_that_differ_and_installs_the_rest() {
    let s = setup();
    let theirs = s.agent.join("skills/orka-operate/SKILL.md");
    fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    fs::write(&theirs, "someone else's skill").unwrap();
    let pi = s.pi(ORKA);
    let installed = pi.install(None);
    assert_eq!(installed.status, Status::Installed);
    let kept = vec![shown(&s.agent.join("skills/orka-operate"))];
    assert_eq!(installed.kept, kept);
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "someone else's skill");
    assert!(s.agent.join("extensions/orka/index.ts").is_file());
    assert!(s.agent.join("skills/orka-team-sessions/SKILL.md").is_file());
    let sidecar = s.sidecar();
    assert!(sidecar["files"]
        .get("skills/orka-operate/SKILL.md")
        .is_none());
    assert_eq!(sidecar["files"].as_object().unwrap().len(), 5);
    assert_eq!(pi.check_or_update(true, None).status, Status::UpToDate);

    // A skill the person edits after Orka installed it is theirs from then on.
    let edited = s.agent.join("skills/orka-team-sessions/SKILL.md");
    fs::write(&edited, "edited").unwrap();
    assert_eq!(pi.check_or_update(true, None).status, Status::UpToDate);
    assert_eq!(fs::read_to_string(&edited).unwrap(), "edited");

    // Removing keeps the edited skill, and installing again keeps it too.
    let removed = pi.remove().unwrap();
    assert_eq!(
        removed.kept,
        [
            shown(&s.agent.join("skills/orka-operate")),
            shown(&s.agent.join("skills/orka-team-sessions")),
        ]
    );
    let again = pi.install(None);
    assert_eq!(again.status, Status::Installed);
    assert_eq!(again.kept.len(), 2);
    assert_eq!(fs::read_to_string(&edited).unwrap(), "edited");

    // Once the person deletes a kept folder, an update installs Orka's copy.
    fs::remove_dir_all(edited.parent().unwrap()).unwrap();
    assert_eq!(pi.inspect(None).status, Status::UpdateAvailable);
    let updated = pi.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated);
    assert_eq!(updated.kept, kept);
    assert_eq!(
        fs::read(&edited).unwrap(),
        bundled("orka/skills/orka-team-sessions/SKILL.md")
    );
}

#[test]
fn install_explains_what_stops_it_and_writes_nothing() {
    let message = |s: &Setup| {
        let result = s.pi(ORKA).install(None);
        assert_eq!(result.status, Status::InstallError);
        assert!(!s.agent.join(SIDECAR).exists());
        assert!(s.calls().is_empty());
        result.message.unwrap()
    };
    // Another extension under Orka's name.
    let s = setup();
    let extension = s.agent.join("extensions/orka/index.ts");
    fs::create_dir_all(extension.parent().unwrap()).unwrap();
    fs::write(&extension, "// someone else's extension").unwrap();
    assert_eq!(
        message(&s),
        format!(
            "Pi already has an extension at {} that Thencee didn’t install. Move it away, then try again.",
            extension.display()
        )
    );
    assert_eq!(
        fs::read_to_string(&extension).unwrap(),
        "// someone else's extension"
    );
    assert!(!s.agent.join("skills").exists());

    // A link below the top-level folders is not followed.
    let s = setup();
    let elsewhere = s.agent.parent().unwrap().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::create_dir_all(s.agent.join("extensions")).unwrap();
    symlink(&elsewhere, s.agent.join("extensions/orka")).unwrap();
    assert_eq!(
        message(&s),
        format!(
            "Thencee won’t write into {}, because it’s a link or a file, not a folder. Move it away, then try again.",
            s.agent.join("extensions/orka").display()
        )
    );
    assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);

    // Nor is a linked file.
    let s = setup();
    let skill = s.agent.join("skills/orka-operate/SKILL.md");
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    fs::write(s.agent.join("mine.md"), "mine").unwrap();
    symlink(s.agent.join("mine.md"), &skill).unwrap();
    assert!(message(&s).starts_with(&format!("{} isn’t a regular file", skill.display())));
    assert!(!s.agent.join("extensions").exists());

    // A folder Orka can't write to.
    let s = setup();
    fs::create_dir_all(&s.agent).unwrap();
    fs::set_permissions(&s.agent, fs::Permissions::from_mode(0o500)).unwrap();
    let reason = message(&s);
    fs::set_permissions(&s.agent, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        reason,
        format!(
            "Couldn’t create the folder {}. Check that you can change {}, then try again.",
            s.agent.join("extensions/orka").display(),
            s.agent.display()
        )
    );
}

#[test]
fn linked_skills_and_extensions_folders_are_followed_only_to_the_persons_folders() {
    let s = setup();
    let dotfiles = s.agent.parent().unwrap().join("dotfiles");
    for folder in ["skills", "extensions"] {
        fs::create_dir_all(dotfiles.join(folder)).unwrap();
        fs::create_dir_all(&s.agent).unwrap();
        symlink(dotfiles.join(folder), s.agent.join(folder)).unwrap();
    }
    let pi = s.pi(ORKA);
    assert_eq!(pi.install(None).status, Status::Installed);
    assert_eq!(
        fs::read(dotfiles.join("extensions/orka/index.ts")).unwrap(),
        bundled("orka/pi/index.ts")
    );
    assert!(dotfiles.join("skills/orka-operate/SKILL.md").is_file());
    assert_eq!(pi.inspect(None).status, Status::UpToDate);
    assert_eq!(pi.remove().unwrap().status, Status::NotInstalled);
    assert_eq!(fs::read_dir(dotfiles.join("skills")).unwrap().count(), 0);
    assert_eq!(
        fs::read_dir(dotfiles.join("extensions")).unwrap().count(),
        0
    );
    assert!(fs::symlink_metadata(s.agent.join("extensions"))
        .unwrap()
        .file_type()
        .is_symlink());

    // A link to a folder someone else owns, or to nothing, is refused.
    for target in [Path::new("/usr/share"), &dotfiles.join("missing")] {
        let s = setup();
        fs::create_dir_all(&s.agent).unwrap();
        symlink(target, s.agent.join("extensions")).unwrap();
        let result = s.pi(ORKA).install(None);
        assert_eq!(result.status, Status::InstallError);
        assert_eq!(
            result.message.unwrap(),
            format!(
                "Thencee won’t write into {}, because it links to a folder that is missing or that you don’t own. Move it away, then try again.",
                s.agent.join("extensions").display()
            )
        );
        assert!(!s.agent.join("skills").exists());
    }
}

#[test]
fn a_connector_the_person_deleted_stays_deleted() {
    let s = setup();
    let pi = s.pi(ORKA);
    pi.install(None);
    fs::write(s.mcp(), r#"{"mcpServers": {}}"#).unwrap();
    assert_eq!(pi.inspect(None).status, Status::UpToDate);
    assert_eq!(pi.check_or_update(true, None).status, Status::UpToDate);
    assert_eq!(s.calls().len(), 1);
    assert_eq!(
        fs::read_to_string(s.mcp()).unwrap(),
        r#"{"mcpServers": {}}"#
    );

    // Other changes still update, without adding the connector back.
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("0.3.0");
    fs::write(s.agent.join(SIDECAR), sidecar.to_string()).unwrap();
    assert_eq!(pi.check_or_update(true, None).status, Status::Updated);
    assert_eq!(s.calls().len(), 1);
    assert_eq!(s.sidecar()["connected"], true);

    // Remove has no connector to take away, and installing again after it is
    // a new setup, which adds the connector.
    let removed = pi.remove().unwrap();
    assert_eq!(removed.message, None);
    assert!(!removed.connector_removed);
    assert_eq!(s.calls().len(), 1);
    assert_eq!(pi.install(None).status, Status::Installed);
    assert_eq!(s.calls().len(), 2);
}

#[test]
fn pi_changes_the_mcp_json_in_the_agent_folder_orka_reads() {
    let _lock = crate::tests::SERIAL
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let s = setup();
    let elsewhere = s.agent.parent().unwrap().join("elsewhere");
    let previous = [
        (
            "PI_CODING_AGENT_DIR",
            std::env::var_os("PI_CODING_AGENT_DIR"),
        ),
        ("ORKA_TEST_HOME", std::env::var_os("ORKA_TEST_HOME")),
    ];
    std::env::set_var("PI_CODING_AGENT_DIR", &elsewhere);
    // Outside tests, Orka reads the agent folder Pi is told to use.
    std::env::remove_var("ORKA_TEST_HOME");
    let found = pi_sessions::agent_directory();
    let pi = s.pi(ORKA);
    let installed = pi.install(None);
    let removed = pi.remove();
    for (key, value) in previous {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
    assert_eq!(found.unwrap(), elsewhere);
    assert_eq!(installed.status, Status::Installed);
    let calls = s.calls();
    assert_eq!(calls.len(), 2);
    for call in &calls {
        assert!(
            call.starts_with(&format!("{}|mcp ", s.agent.display())),
            "{call}"
        );
    }
    assert!(calls[1].ends_with("|mcp remove orka"));
    assert_eq!(removed.unwrap().message, None);
    assert!(!elsewhere.exists());
}

#[test]
fn remove_deletes_only_unchanged_files_and_the_connector_orka_registered() {
    let s = setup();
    let pi = s.pi(ORKA);
    pi.install(None);
    let notes = s.agent.join("skills/orka-operate/notes.md");
    fs::write(&notes, "mine").unwrap();
    let edited = s.agent.join("skills/orka-team-sessions/SKILL.md");
    fs::write(&edited, "edited").unwrap();
    let mine = s.agent.join("skills/mine/SKILL.md");
    fs::create_dir_all(mine.parent().unwrap()).unwrap();
    fs::write(&mine, "mine").unwrap();
    let other = s.agent.join("extensions/other.ts");
    fs::write(&other, "export default () => {}").unwrap();

    let removed = pi.remove().unwrap();
    assert_eq!(removed.status, Status::NotInstalled);
    assert!(!removed.removable);
    assert_eq!(removed.installed_version, None);
    assert_eq!(removed.message, None);
    assert!(removed.connector_removed);
    assert_eq!(
        removed.kept,
        [shown(&s.agent.join("skills/orka-team-sessions"))]
    );
    assert!(!s.agent.join("extensions/orka").exists());
    assert!(!s.agent.join("skills/orka-project-context").exists());
    assert!(!s.agent.join("skills/orka-operate/SKILL.md").exists());
    for kept in [&notes, &edited, &mine, &other] {
        assert!(kept.is_file(), "{}", kept.display());
    }
    assert_eq!(s.calls().len(), 2);
    assert!(s.calls()[1].ends_with("|mcp remove orka"));
    assert_eq!(fs::read_to_string(s.mcp()).unwrap(), r#"{"mcpServers":{}}"#);
    assert_eq!(pi.remove().unwrap().status, Status::NotInstalled);
    assert_eq!(s.calls().len(), 2);

    // A connector the person changed since is theirs and stays.
    pi.install(None);
    let theirs =
        r#"{"mcpServers":{"orka":{"command":"/elsewhere/orka","args":["--orka-plugin"]}}}"#;
    fs::write(s.mcp(), theirs).unwrap();
    let removed = pi.remove().unwrap();
    assert!(removed.message.is_some());
    assert!(!removed.connector_removed);
    assert_eq!(fs::read_to_string(s.mcp()).unwrap(), theirs);
    assert_eq!(s.calls().len(), 3);

    // Remove stays available while Pi itself is missing, and then leaves the
    // connector for the person to remove.
    fs::remove_file(s.mcp()).unwrap();
    pi.install(None);
    let missing = s.without_cli();
    let before = missing.inspect(None);
    assert_eq!(before.status, Status::NotFound);
    assert!(before.removable);
    let removed = missing.remove().unwrap();
    assert_eq!(removed.status, Status::NotFound);
    assert!(removed.message.is_some());
    assert!(!s.agent.join("extensions/orka").exists());
    assert_eq!(s.calls().len(), 4);

    // A failed `pi mcp remove` stops before any file goes.
    fs::remove_file(s.mcp()).unwrap();
    pi.install(None);
    let broken = s.agent.parent().unwrap().join("bin/broken-pi");
    executable(&broken, "#!/bin/sh\nexit 1\n");
    let failing = Pi::new(Some(broken), false, s.agent.clone(), ORKA, "default").unwrap();
    assert_eq!(
        failing.remove().err().as_deref(),
        Some("Pi couldn’t remove Thencee’s connector. Check that Pi opens, then try again.")
    );
    assert!(s.agent.join(SIDECAR).is_file());
    assert_eq!(s.sidecar()["connected"], true);
    assert!(s.agent.join("extensions/orka/index.ts").is_file());

    // An unreadable sidecar can still be removed.
    fs::write(s.agent.join(SIDECAR), "not json").unwrap();
    let damaged = pi.inspect(None);
    assert_eq!(damaged.status, Status::UpdateAvailable);
    assert!(damaged.removable);
    assert!(!pi.remove().unwrap().removable);
}

#[test]
fn remove_fails_with_its_reason_when_the_extension_folder_became_a_link() {
    let s = setup();
    let pi = s.pi(ORKA);
    pi.install(None);
    // GNU Stow and similar tools replace a folder with a link to their copy.
    let stowed = s.agent.parent().unwrap().join("stow/orka");
    fs::create_dir_all(stowed.parent().unwrap()).unwrap();
    fs::rename(s.agent.join("extensions/orka"), &stowed).unwrap();
    symlink(&stowed, s.agent.join("extensions/orka")).unwrap();
    assert_eq!(
        pi.remove().err().unwrap(),
        format!(
            "Thencee won’t delete files in {}, because it’s a link or a file, not a folder. Move it away, then try again.",
            s.agent.join("extensions/orka").display()
        )
    );
    // The connector and the skills Orka could reach are gone. The extension
    // and its record stay where the link leads, so Remove is still offered.
    assert_eq!(s.calls().len(), 2);
    assert!(s.calls()[1].ends_with("|mcp remove orka"));
    assert!(stowed.join("index.ts").is_file());
    assert!(stowed
        .join(Path::new(SIDECAR).file_name().unwrap())
        .is_file());
    assert!(pi.inspect(None).removable);
    assert!(!s.agent.join("skills/orka-operate").exists());

    // Once the link is moved away, nothing of Orka's is left in Pi.
    fs::remove_file(s.agent.join("extensions/orka")).unwrap();
    let after = pi.inspect(None);
    assert_eq!(after.status, Status::NotInstalled);
    assert!(!after.removable);
    assert_eq!(pi.registered(), None);
    assert_eq!(fs::read_dir(s.agent.join("skills")).unwrap().count(), 0);
}

#[test]
fn an_update_after_a_failed_remove_registers_the_connector_again() {
    let s = setup();
    let pi = s.pi(ORKA);
    pi.install(None);
    let locked = s.agent.join("skills/orka-team-sessions");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let removed = pi.remove();
    let between = pi.inspect(None);
    let updated = pi.check_or_update(true, None);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(
        removed.err().unwrap(),
        format!(
            "Couldn’t delete {}. Check that you can change {}, then try again.",
            shown(&locked.join("SKILL.md")),
            shown(&locked)
        )
    );
    assert!(s.calls()[1].ends_with("|mcp remove orka"));
    // The deleted files already make the setup outdated. The third call,
    // `pi mcp add`, is what shows the connector comes back.
    assert_eq!(between.status, Status::UpdateAvailable);
    assert_eq!(updated.status, Status::Updated, "{:?}", updated.message);
    assert_eq!(s.calls().len(), 3);
    assert!(s.calls()[2].contains("|mcp add orka "));
    assert_eq!(
        pi.registered(),
        Some(Some(Connector::Local(vec![
            ORKA.into(),
            "--orka-plugin".into()
        ])))
    );
    assert_eq!(s.sidecar()["connected"], true);
    assert_eq!(pi.inspect(None).status, Status::UpToDate);
}

#[test]
fn a_connector_pi_removed_before_failing_is_registered_again() {
    let s = setup();
    let pi = s.pi(ORKA);
    pi.install(None);
    // `pi mcp remove` takes the entry out, then fails, as on a timeout.
    let failing = s.agent.parent().unwrap().join("bin/failing-pi");
    executable(
        &failing,
        &format!("#!/bin/sh\n'{}' \"$@\"\nexit 1\n", s.cli.display()),
    );
    let removed = Pi::new(Some(failing), false, s.agent.clone(), ORKA, "default")
        .unwrap()
        .remove();

    assert_eq!(
        removed.err().as_deref(),
        Some("Pi couldn’t remove Thencee’s connector. Check that Pi opens, then try again.")
    );
    assert_eq!(pi.registered(), None);
    assert_ne!(s.sidecar()["connected"], true);
    assert_eq!(pi.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(pi.check_or_update(true, None).status, Status::Updated);
    assert_eq!(
        pi.registered(),
        Some(Some(Connector::Local(vec![
            ORKA.into(),
            "--orka-plugin".into()
        ])))
    );
}

#[test]
fn an_orka_connector_from_an_old_location_is_registered_again_and_removed() {
    let s = setup();
    fs::create_dir_all(&s.agent).unwrap();
    // The connector-only setup from the plugin guide, before Orka moved.
    let old = format!(
        r#"{{"mcpServers":{{"orka":{{"command":"{ORKA}","args":["--orka-plugin"],"exposure":"direct"}}}}}}"#
    );
    fs::write(s.mcp(), &old).unwrap();
    let moved = "/Users/someone/Applications/Orka.app/Contents/MacOS/portable-workspace-mac";
    let pi = s.pi(moved);
    assert_eq!(pi.inspect(None).status, Status::NotInstalled);
    assert_eq!(pi.install(None).status, Status::Installed);
    assert_eq!(s.calls().len(), 1);
    assert!(s.calls()[0].ends_with(&format!(
        "mcp add orka --exposure direct -- {moved} --orka-plugin"
    )));
    assert_eq!(pi.inspect(None).status, Status::UpToDate);

    // An entry that runs Orka from another location is Orka's to remove.
    fs::write(s.mcp(), &old).unwrap();
    assert_eq!(pi.inspect(None).status, Status::UpdateAvailable);
    let removed = pi.remove().unwrap();
    assert_eq!(removed.message, None);
    assert_eq!(s.calls().len(), 2);
    assert!(s.calls()[1].ends_with("|mcp remove orka"));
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
        (
            "skills",
            ".config/opencode/skills",
            ".config/opencode/skills",
        ),
        ("extensions", ".config/opencode/plugins", ".config/opencode"),
        ("skills", ".agents/skills", ".agents/skills"),
        ("extensions", ".claude/extensions", ".claude"),
        ("skills", ".gemini/config/plugins/orka/skills", ".gemini"),
    ];
    let results = cases.map(|(link, target, _)| {
        let s = setup();
        fs::create_dir_all(home.join(target)).unwrap();
        fs::create_dir_all(&s.agent).unwrap();
        symlink(home.join(target), s.agent.join(link)).unwrap();
        let before = fs::read_dir(home.join(target)).unwrap().count();
        let result = s.pi(ORKA).install(None);
        let written = fs::read_dir(home.join(target)).unwrap().count() - before;
        (s.agent.join(link), result, written)
    });
    // Pi's own skills folder, here a link, is not another assistant's.
    let s = setup();
    let agent = home.join(".pi/agent");
    let dotfiles = home.join("dotfiles/pi-skills");
    fs::create_dir_all(&agent).unwrap();
    fs::create_dir_all(&dotfiles).unwrap();
    symlink(&dotfiles, agent.join("skills")).unwrap();
    let own = Pi::new(Some(s.cli.clone()), false, agent, ORKA, "default")
        .unwrap()
        .install(None);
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
    assert_eq!(own.status, Status::Installed, "{:?}", own.message);
    assert!(dotfiles.join("orka-operate/SKILL.md").is_file());
}
