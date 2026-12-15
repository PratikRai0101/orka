use super::super::{global::shown, Status};
use super::*;
use serde_json::{json, Value};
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
    config: PathBuf,
    cli: PathBuf,
    calls: PathBuf,
}

/// A temporary OpenCode configuration folder and a CLI that records each
/// call and, like OpenCode's `mcp add --global`, writes the server entry into
/// `OPENCODE_CONFIG_DIR`, or else `$XDG_CONFIG_HOME/opencode`.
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
            r#"#!/bin/sh
printf '%s|%s|%s\n' "$XDG_CONFIG_HOME" "$OPENCODE_CONFIG_DIR" "$*" >> '{}'
[ "$1 $2 $3 $4 $5" = "mcp add --global orka --" ] || exit 2
shift 5
config="${{OPENCODE_CONFIG_DIR:-$XDG_CONFIG_HOME/opencode}}"
mkdir -p "$config"
parts=""
for part in "$@"; do parts="$parts${{parts:+,}}\"$part\""; done
printf '{{"mcp":{{"servers":{{"orka":{{"type":"local","command":[%s]}}}}}}}}' "$parts" > "$config/opencode.json"
"#,
            calls.display()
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
        OpenCode::new(
            Some(self.cli.clone()),
            false,
            self.config.clone(),
            command,
            "default",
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
        "{\"mcp\": {\"orka\": {\"type\": \"remote\", \"url\": \"https://example.invalid/mcp\"}}}",
        // An Orka app's connector for another profile.
        "{\"mcp\": {\"servers\": {\"orka\": {\"type\": \"local\", \"command\": [\"/Old/Orka.app/Contents/MacOS/portable-workspace-mac\", \"--orka-plugin\", \"--profile\", \"work\"]}}}}",
    ] {
        let s = setup();
        fs::create_dir_all(&s.config).unwrap();
        fs::write(s.config.join("opencode.jsonc"), config).unwrap();
        let opencode = s.opencode(ORKA);
        assert_eq!(opencode.install(None).status, Status::Installed);
        assert!(s.calls().is_empty());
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
    let missing = OpenCode::new(None, false, s.config.clone(), ORKA, "default").unwrap();
    assert_eq!(missing.install(None).status, Status::NotFound);
    let outdated = OpenCode::new(None, true, s.config.clone(), ORKA, "default").unwrap();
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
            "OpenCode already has a plugin at {} that Orka didn’t install. Move it away, then try again.",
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
            "Orka won’t write into {}, because it’s a link or a file, not a folder. Move it away, then try again.",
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
                "Orka won’t write into {}, because it links to a folder that is missing or that you don’t own. Move it away, then try again.",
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
    let missing = OpenCode::new(None, false, s.config.clone(), ORKA, "default").unwrap();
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
            "Orka won’t delete files in {}, because it’s a link or a file, not a folder. Move it away, then try again.",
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
            "Orka won’t delete files in {}, because it links to a folder that is missing or that you don’t own. Move it away, then try again.",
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
                "Orka won’t write into {}, because it links into ~/{folder}, which another assistant also reads. Link it to a different folder, then try again.",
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
    let own = OpenCode::new(Some(s.cli.clone()), false, config, ORKA, "default")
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
            "Orka won’t write into {}, because it links into ~/.pi/agent/skills, which another assistant also reads. Link it to a different folder, then try again.",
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
