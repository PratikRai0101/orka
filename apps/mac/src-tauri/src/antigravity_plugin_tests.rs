use super::super::Status;
use super::*;
use std::{fs, os::unix::fs::symlink};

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
}

/// A temporary `~/.gemini/config`, as Antigravity creates it when it first
/// runs.
fn setup() -> Setup {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().canonicalize().unwrap().join(".gemini/config");
    fs::create_dir_all(&config).unwrap();
    Setup {
        _home: home,
        config,
    }
}

impl Setup {
    fn antigravity(&self, command: &str) -> Antigravity {
        Antigravity::new(
            Some(self.config.clone()),
            self.config.clone(),
            command,
            "default",
        )
        .unwrap()
    }

    fn plugin(&self, path: &str) -> PathBuf {
        self.config.join(PLUGIN).join(path)
    }

    fn json(&self, path: &str) -> Value {
        serde_json::from_slice(&fs::read(self.plugin(path)).unwrap()).unwrap()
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

fn hooks(command: &str) -> Value {
    let handler = json!([{"type":"command","command":command,"timeout":5}]);
    json!({"orka-context":{"SessionStart":handler,"PreInvocation":handler,"Stop":handler}})
}

#[test]
fn install_writes_one_plugin_with_its_hooks_connector_skills_and_sidecar() {
    let s = setup();
    let antigravity = s.antigravity(ORKA);
    assert_eq!(antigravity.inspect(None).status, Status::NotInstalled);
    let installed = antigravity.install(None);
    assert_eq!(
        installed.status,
        Status::Installed,
        "{:?}",
        installed.message
    );
    assert_eq!(installed.installed_version, Some(version()));
    assert!(installed.removable);

    let manifest = s.json("plugin.json");
    // Antigravity names a plugin, and its MCP servers, after its folder.
    assert_eq!(manifest["name"], "orka");
    assert_eq!(manifest["displayName"], "Orka");
    assert_eq!(manifest["version"], version());
    assert_eq!(manifest["logo"], "assets/icon.png");
    assert!(manifest["description"].as_str().unwrap().contains("Orka"));
    assert_eq!(
        fs::read(s.plugin("assets/icon.png")).unwrap(),
        bundled("orka/assets/icon.png")
    );
    assert_eq!(
        s.json("hooks.json"),
        hooks(&format!(
            "'{ORKA}' --profile 'default' --orka-hook antigravity"
        ))
    );
    assert_eq!(
        s.json("mcp_config.json"),
        json!({"mcpServers":{"orka":{"command":ORKA,"args":["--orka-plugin"]}}})
    );
    for skill in SKILLS {
        assert_eq!(
            fs::read(s.plugin(&format!("skills/{skill}/SKILL.md"))).unwrap(),
            bundled(&format!("orka/skills/{skill}/SKILL.md")),
        );
    }
    let sidecar: Value =
        serde_json::from_slice(&fs::read(s.config.join(SIDECAR)).unwrap()).unwrap();
    assert_eq!(sidecar["command"], ORKA);
    assert_eq!(sidecar["profile"], "default");
    assert_eq!(sidecar["version"], version());
    assert_eq!(sidecar["connected"], true);
    assert_eq!(sidecar["files"].as_object().unwrap().len(), 9);
    assert_eq!(
        sidecar["files"]["plugins/orka/hooks.json"],
        db::digest(&fs::read(s.plugin("hooks.json")).unwrap())
    );
    // Nothing outside the plugin's folder, such as the global
    // `mcp_config.json` or `config.json`.
    let entries: Vec<_> = fs::read_dir(&s.config)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, ["plugins"]);

    // Running it again changes nothing.
    assert_eq!(antigravity.inspect(None).status, Status::UpToDate);
    assert_eq!(antigravity.install(None).status, Status::UpToDate);
    assert_eq!(
        antigravity.check_or_update(true, None).status,
        Status::UpToDate
    );
}

#[test]
fn another_profile_runs_its_own_hooks_and_connector() {
    let s = setup();
    let antigravity =
        Antigravity::new(Some(s.config.clone()), s.config.clone(), ORKA, "work").unwrap();
    assert_eq!(antigravity.install(None).status, Status::Installed);
    assert_eq!(
        s.json("hooks.json"),
        hooks(&format!(
            "'{ORKA}' --profile 'work' --orka-hook antigravity"
        ))
    );
    assert_eq!(
        s.json("mcp_config.json")["mcpServers"]["orka"]["args"],
        json!(["--orka-plugin", "--profile", "work"])
    );
}

/// A global `mcp_config.json` whose `orka` server is `server`, with a
/// comment and trailing commas.
fn global(server: &str) -> String {
    format!("{{\n  // Added by hand\n  \"mcpServers\": {{\"orka\": {server},}},\n}}\n")
}

#[test]
fn a_global_server_for_this_orka_gets_no_second_connector_and_is_never_written() {
    let s = setup();
    let path = s.config.join("mcp_config.json");
    let config = global(&format!(
        r#"{{"command": "{ORKA}", "args": ["--orka-plugin"],}}"#
    ));
    fs::write(&path, &config).unwrap();
    let antigravity = s.antigravity(ORKA);
    let installed = antigravity.install(None);
    assert_eq!(installed.status, Status::Installed);
    // The person's server runs this app, so Antigravity connects locally.
    assert_eq!(installed.transport, Some(Transport::Local));
    assert!(!s.plugin("mcp_config.json").exists());
    assert_eq!(
        antigravity.check_or_update(true, None).status,
        Status::UpToDate
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), config);

    // Without the person's server, an update adds the plugin's, and takes it
    // away again once theirs is back.
    fs::remove_file(&path).unwrap();
    let alone = s.antigravity(ORKA);
    assert_eq!(alone.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(alone.check_or_update(true, None).status, Status::Updated);
    assert!(s.plugin("mcp_config.json").is_file());
    fs::write(&path, &config).unwrap();
    let shared = s.antigravity(ORKA);
    assert_eq!(shared.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(shared.check_or_update(true, None).status, Status::Updated);
    assert!(!s.plugin("mcp_config.json").exists());

    // Remove leaves the person's server and says so.
    let removed = shared.remove().unwrap();
    assert_eq!(removed.status, Status::NotInstalled);
    assert!(!removed.connector_removed);
    assert_eq!(
        removed.message.as_deref(),
        Some("The orka connector stays in Antigravity’s configuration until you remove it there.")
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), config);
    assert!(!s.config.join(PLUGIN).exists());
}

#[test]
fn a_global_server_that_cant_run_this_orka_keeps_the_plugins_connector() {
    for server in [
        r#"{"command": "/Users/someone/orka/libexec/orka-mcp", "args": ["--orka-plugin"]}"#
            .to_owned(),
        format!(r#"{{"command": "{ORKA}", "args": ["--orka-plugin", "--profile", "work"]}}"#),
        format!(r#"{{"command": "{ORKA}", "args": ["--orka-plugin"], "disabled": true}}"#),
        r#"{"serverUrl": "https://example.com/mcp"}"#.to_owned(),
    ] {
        let s = setup();
        let path = s.config.join("mcp_config.json");
        let config = global(&server);
        fs::write(&path, &config).unwrap();
        let antigravity = s.antigravity(ORKA);
        assert_eq!(
            antigravity.install(None).status,
            Status::Installed,
            "{server}"
        );
        assert_eq!(
            s.json("mcp_config.json")["mcpServers"]["orka"]["command"],
            ORKA,
            "{server}"
        );
        assert_eq!(
            antigravity.inspect(None).status,
            Status::UpToDate,
            "{server}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), config);
        let removed = antigravity.remove().unwrap();
        assert!(removed.connector_removed, "{server}");
        assert_eq!(removed.message, None, "{server}");
        assert_eq!(fs::read_to_string(&path).unwrap(), config);
    }

    // A server for this Orka that the person turns off brings the plugin's
    // back with the next update.
    let s = setup();
    let path = s.config.join("mcp_config.json");
    fs::write(
        &path,
        global(&format!(
            r#"{{"command": "{ORKA}", "args": ["--orka-plugin"]}}"#
        )),
    )
    .unwrap();
    s.antigravity(ORKA).install(None);
    assert!(!s.plugin("mcp_config.json").exists());
    fs::write(
        &path,
        global(&format!(
            r#"{{"command": "{ORKA}", "args": ["--orka-plugin"], "disabled": true}}"#
        )),
    )
    .unwrap();
    let antigravity = s.antigravity(ORKA);
    assert_eq!(antigravity.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(
        antigravity.check_or_update(true, None).status,
        Status::Updated
    );
    assert!(s.plugin("mcp_config.json").is_file());
    assert_eq!(antigravity.inspect(None).status, Status::UpToDate);
}

#[test]
fn update_moves_the_hooks_and_connector_to_a_moved_app() {
    let s = setup();
    s.antigravity(ORKA).install(None);
    let moved = "/Users/someone/Applications/Orka.app/Contents/MacOS/portable-workspace-mac";
    let antigravity = s.antigravity(moved);
    assert_eq!(antigravity.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(
        antigravity.check_or_update(true, None).status,
        Status::Updated
    );
    assert_eq!(
        s.json("hooks.json"),
        hooks(&format!(
            "'{moved}' --profile 'default' --orka-hook antigravity"
        ))
    );
    assert_eq!(
        s.json("mcp_config.json")["mcpServers"]["orka"]["command"],
        moved
    );
    assert_eq!(antigravity.inspect(None).status, Status::UpToDate);
}

#[test]
fn update_keeps_a_skill_the_person_changed_and_replaces_orkas_other_files() {
    let s = setup();
    s.antigravity(ORKA).install(None);
    let changed = s.plugin("skills/orka-operate/SKILL.md");
    fs::write(&changed, "My own notes").unwrap();
    fs::write(s.plugin("hooks.json"), "{}").unwrap();
    let moved = "/Users/someone/Applications/Orka.app/Contents/MacOS/portable-workspace-mac";
    let antigravity = s.antigravity(moved);
    assert_eq!(antigravity.inspect(None).status, Status::UpdateAvailable);
    let updated = antigravity.check_or_update(true, None);
    let kept = [s.plugin("skills/orka-operate").display().to_string()];
    assert_eq!(updated.status, Status::Updated);
    assert_eq!(updated.kept, kept);
    assert_eq!(fs::read_to_string(&changed).unwrap(), "My own notes");
    assert_eq!(
        s.json("hooks.json"),
        hooks(&format!(
            "'{moved}' --profile 'default' --orka-hook antigravity"
        ))
    );
    assert_eq!(antigravity.inspect(None).status, Status::UpToDate);

    let removed = antigravity.remove().unwrap();
    assert_eq!(removed.kept, kept);
    assert_eq!(fs::read_to_string(&changed).unwrap(), "My own notes");
}

#[test]
fn only_another_plugin_in_orkas_folder_stops_the_install() {
    // Orka's package for Claude Code, as `agy plugin install` copies it.
    let s = setup();
    let folder = s.config.join(PLUGIN);
    fs::create_dir_all(folder.join("skills/orka-operate")).unwrap();
    let converted = r#"{"author":"Orka","name":"orka","version":"0.3.4"}"#;
    fs::write(folder.join("plugin.json"), converted).unwrap();
    fs::write(
        folder.join("skills/orka-operate/SKILL.md"),
        bundled("orka/skills/orka-operate/SKILL.md"),
    )
    .unwrap();
    let antigravity = s.antigravity(ORKA);
    assert_eq!(antigravity.inspect(None).status, Status::NotInstalled);
    let result = antigravity.install(None);
    assert_eq!(result.status, Status::InstallError);
    assert_eq!(
        result.message.unwrap(),
        format!(
            "Antigravity already has a plugin at {} that Thencee didn’t install. Move it away, then try again.",
            folder.display()
        )
    );
    assert!(!result.removable);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
    assert_eq!(
        fs::read_to_string(folder.join("plugin.json")).unwrap(),
        converted
    );

    // So does a folder without a manifest that holds something else.
    let s = setup();
    fs::create_dir_all(s.plugin("skills/their-skill")).unwrap();
    assert_eq!(
        s.antigravity(ORKA).install(None).status,
        Status::InstallError
    );
    assert!(!s.plugin("plugin.json").exists());

    // A `plugin.json` Orka wrote is still Orka's after the person edits it
    // and Remove keeps it, so an install replaces it.
    let s = setup();
    s.antigravity(ORKA).install(None);
    let mut manifest = s.json("plugin.json");
    manifest["description"] = json!("Mine");
    fs::write(s.plugin("plugin.json"), manifest.to_string()).unwrap();
    let antigravity = s.antigravity(ORKA);
    antigravity.remove().unwrap();
    assert!(s.plugin("plugin.json").is_file());
    assert_eq!(antigravity.install(None).status, Status::Installed);
    assert_eq!(
        fs::read(s.plugin("plugin.json")).unwrap(),
        antigravity.setup.files[MANIFEST]
    );
}

#[test]
fn finders_ds_store_alone_doesnt_stop_the_install() {
    for left in [None, Some(".DS_Store")] {
        let s = setup();
        fs::create_dir_all(s.config.join(PLUGIN)).unwrap();
        if let Some(name) = left {
            fs::write(s.plugin(name), [0u8; 8]).unwrap();
        }
        let installed = s.antigravity(ORKA).install(None);
        assert_eq!(installed.status, Status::Installed, "{left:?}");
        assert!(s.plugin("hooks.json").is_file());
    }
}

#[test]
fn install_after_a_remove_that_kept_an_edited_skill_keeps_it() {
    let s = setup();
    s.antigravity(ORKA).install(None);
    let changed = s.plugin("skills/orka-operate/SKILL.md");
    fs::write(&changed, "My own notes").unwrap();
    let antigravity = s.antigravity(ORKA);
    antigravity.remove().unwrap();
    assert!(!s.plugin("plugin.json").exists());
    let installed = antigravity.install(None);
    assert_eq!(
        installed.status,
        Status::Installed,
        "{:?}",
        installed.message
    );
    assert_eq!(
        installed.kept,
        [s.plugin("skills/orka-operate").display().to_string()]
    );
    assert_eq!(fs::read_to_string(&changed).unwrap(), "My own notes");
    assert_eq!(antigravity.inspect(None).status, Status::UpToDate);
}

#[test]
fn an_edited_connector_left_by_remove_doesnt_stop_the_install() {
    let s = setup();
    s.antigravity(ORKA).install(None);
    let connector = s.plugin("mcp_config.json");
    fs::write(&connector, "{\"mcpServers\":{}}\n").unwrap();
    s.antigravity(ORKA).remove().unwrap();
    assert!(connector.is_file());
    // The person now runs Orka from their global configuration, so this
    // setup has no connector of its own.
    fs::write(
        s.config.join("mcp_config.json"),
        global(&format!(
            r#"{{"command": "{ORKA}", "args": ["--orka-plugin"]}}"#
        )),
    )
    .unwrap();
    let installed = s.antigravity(ORKA).install(None);
    assert_eq!(
        installed.status,
        Status::Installed,
        "{:?}",
        installed.message
    );
    assert!(s.plugin("hooks.json").is_file());
}

#[test]
fn remove_deletes_only_unchanged_files_and_then_the_folder() {
    let s = setup();
    let settings = s.config.join("config.json");
    fs::write(&settings, "{\"plugins\":{}}\n").unwrap();
    let antigravity = s.antigravity(ORKA);
    antigravity.install(None);
    let changed = s.plugin("skills/orka-operate/SKILL.md");
    fs::write(&changed, "My own notes").unwrap();
    let removed = antigravity.remove().unwrap();
    assert_eq!(removed.status, Status::NotInstalled);
    assert!(removed.connector_removed);
    assert_eq!(removed.message, None);
    assert_eq!(
        removed.kept,
        [s.plugin("skills/orka-operate").display().to_string()]
    );
    let left: Vec<_> = walkdir::WalkDir::new(s.config.join(PLUGIN))
        .into_iter()
        .map(|entry| entry.unwrap().into_path())
        .filter(|path| path.is_file())
        .collect();
    assert_eq!(left, std::slice::from_ref(&changed));
    assert_eq!(fs::read_to_string(&changed).unwrap(), "My own notes");
    assert_eq!(fs::read_to_string(&settings).unwrap(), "{\"plugins\":{}}\n");

    // With nothing changed, the plugin's folder goes too.
    let s = setup();
    let antigravity = s.antigravity(ORKA);
    antigravity.install(None);
    let removed = antigravity.remove().unwrap();
    assert!(removed.kept.is_empty());
    assert!(!s.config.join(PLUGIN).exists());
    assert!(s.config.join("plugins").is_dir());
    assert_eq!(antigravity.inspect(None).status, Status::NotInstalled);
}

/// Runs `run` with Orka's home set to `home`.
fn in_home<T>(home: &Path, run: impl FnOnce() -> T) -> T {
    let previous = std::env::var_os("ORKA_TEST_HOME");
    std::env::set_var("ORKA_TEST_HOME", home);
    let result = run();
    match previous {
        Some(value) => std::env::set_var("ORKA_TEST_HOME", value),
        None => std::env::remove_var("ORKA_TEST_HOME"),
    }
    result
}

#[test]
fn antigravity_is_found_by_its_cli_or_configuration_folder() {
    let s = setup();
    let cli = PathBuf::from("/Users/someone/.local/bin/agy");
    assert_eq!(found(None, vec![s.config.clone()]), Some(s.config.clone()));
    assert_eq!(
        found(Some(cli.clone()), vec![s.config.clone()]),
        Some(cli.clone())
    );
    let missing = s.config.with_file_name("missing");
    assert_eq!(found(Some(cli.clone()), vec![missing.clone()]), Some(cli));
    assert_eq!(found(None, vec![missing]), None);

    let missing = Antigravity::new(None, s.config.clone(), ORKA, "default").unwrap();
    assert_eq!(missing.inspect(None).status, Status::NotFound);
    assert_eq!(missing.install(None).status, Status::NotFound);
    assert!(!s.config.join(PLUGIN).exists());
}

#[test]
fn antigravity_is_found_by_its_app_or_its_data_folder() {
    let _lock = crate::tests::SERIAL
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let signs = in_home(&home, || signs().unwrap());
    assert!(signs.contains(&PathBuf::from("/Applications/Antigravity.app")));
    // Only the signs in the temporary home, whatever this Mac has installed.
    let own: Vec<_> = signs
        .into_iter()
        .filter(|sign| sign.starts_with(&home))
        .collect();
    // Gemini CLI also keeps its settings in `~/.gemini`.
    fs::create_dir_all(home.join(".gemini/tmp")).unwrap();
    fs::write(home.join(".gemini/settings.json"), "{}").unwrap();
    assert_eq!(found(None, own.clone()), None);
    for sign in [
        home.join("Applications/Antigravity.app"),
        home.join(".gemini/antigravity"),
    ] {
        fs::create_dir_all(&sign).unwrap();
        assert_eq!(found(None, own.clone()), Some(sign.clone()));
        fs::remove_dir_all(&sign).unwrap();
    }
}

#[test]
fn antigravity_is_found_by_the_agy_cli_alone() {
    let _lock = crate::tests::SERIAL
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let home = tempfile::tempdir().unwrap();
    let cli = home.path().join(".local/bin/agy");
    fs::create_dir_all(cli.parent().unwrap()).unwrap();
    fs::write(&cli, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&cli, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let status = in_home(home.path(), || {
        Antigravity::current().map(|antigravity| antigravity.inspect(None).status)
    });
    assert_eq!(status.unwrap(), Status::NotInstalled);
    assert!(!home.path().join(".gemini").exists());
}

#[test]
fn a_linked_plugins_folder_never_leads_into_another_assistants_folder() {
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
        (".config/opencode/plugins", ".config/opencode"),
        (".pi/agent/extensions", ".pi/agent"),
        (".claude/plugins", ".claude"),
        (".agents/skills", ".agents/skills"),
    ];
    let results = cases.map(|(target, _)| {
        let s = setup();
        fs::create_dir_all(home.join(target)).unwrap();
        symlink(home.join(target), s.config.join("plugins")).unwrap();
        let result = s.antigravity(ORKA).install(None);
        let written = fs::read_dir(home.join(target)).unwrap().count();
        (s.config.join("plugins"), result, written)
    });
    // Antigravity's own folder, here a link into dotfiles, is followed.
    let config = home.join(".gemini/config");
    let dotfiles = home.join("dotfiles/antigravity-plugins");
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&dotfiles).unwrap();
    symlink(&dotfiles, config.join("plugins")).unwrap();
    let own = Antigravity::new(Some(config.clone()), config, ORKA, "default")
        .unwrap()
        .install(None);
    for (name, value) in names.into_iter().zip(previous) {
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
    for ((link, result, written), (_, folder)) in results.into_iter().zip(cases) {
        assert_eq!(result.status, Status::InstallError, "{folder}");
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
    assert!(dotfiles.join("orka/hooks.json").is_file());
}
