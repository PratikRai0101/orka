use super::super::{SignOut, Status};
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
    agy: PathBuf,
    calls: PathBuf,
}

/// A temporary `~/.gemini/config`, as Antigravity creates it when it first
/// runs, and an `agy` CLI that records each call and, like `agy mcp remove`,
/// takes the `orka` server out of `$HOME/.gemini/config/mcp_config.json`. It
/// fails when there is none, or when the file has comments. With an
/// `agy-keeps` file in the home folder, it reports success and changes
/// nothing.
fn setup() -> Setup {
    let home = tempfile::tempdir().unwrap();
    let base = home.path().canonicalize().unwrap();
    let config = base.join(".gemini/config");
    fs::create_dir_all(&config).unwrap();
    let agy = base.join("bin/agy");
    let calls = base.join("calls");
    fs::create_dir_all(agy.parent().unwrap()).unwrap();
    fs::write(
        &agy,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys
arguments = sys.argv[1:]
with open({calls:?}, "a") as calls:
    calls.write(os.environ.get("HOME", "") + "|" + " ".join(arguments) + "\n")
if arguments != ["mcp", "remove", "orka"]:
    sys.exit(2)
if os.path.exists(os.path.join(os.environ["HOME"], "agy-keeps")):
    sys.exit(0)
path = os.path.join(os.environ["HOME"], ".gemini/config/mcp_config.json")
try:
    config = json.load(open(path))
    del config["mcpServers"]["orka"]
except Exception:
    sys.exit(1)
json.dump(config, open(path, "w"))
"#,
            calls = calls.display().to_string()
        ),
    )
    .unwrap();
    fs::set_permissions(&agy, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    Setup {
        _home: home,
        config,
        agy,
        calls,
    }
}

impl Setup {
    fn antigravity(&self, command: &str) -> Antigravity {
        self.connecting(command, Transport::Local)
    }

    /// Antigravity's setup on a service whose Hosted MCP accepts Antigravity.
    fn hosted(&self, url: &str) -> Antigravity {
        self.connecting(ORKA, Transport::Hosted(reqwest::Url::parse(url).unwrap()))
    }

    fn connecting(&self, command: &str, transport: Transport) -> Antigravity {
        Antigravity::new(
            Some(self.agy.clone()),
            self.config.clone(),
            command,
            "default",
            transport,
        )
        .unwrap()
    }

    fn plugin(&self, path: &str) -> PathBuf {
        self.config.join(PLUGIN).join(path)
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

    /// The message Install and Update give while a global `orka` server
    /// that runs Orka is in the way.
    fn left(&self) -> String {
        format!(
            "Antigravity still has an “orka” server that runs Thencee’s local connector. Remove “orka” from {}, then try again.",
            self.config.join("mcp_config.json").display()
        )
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
    let antigravity = Antigravity::new(
        Some(s.config.clone()),
        s.config.clone(),
        ORKA,
        "work",
        Transport::Local,
    )
    .unwrap();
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

    let missing =
        Antigravity::new(None, s.config.clone(), ORKA, "default", Transport::Local).unwrap();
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
        Antigravity::current(Transport::Local).map(|antigravity| antigravity.inspect(None).status)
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
    let own = Antigravity::new(
        Some(config.clone()),
        config,
        ORKA,
        "default",
        Transport::Local,
    )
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

const HOSTED: &str = "https://orka.example.test/mcp/hosted";

fn remote(url: &str) -> Value {
    json!({"mcpServers":{"orka":{"serverUrl":url}}})
}

#[test]
fn hosted_mcp_gives_the_plugins_connector_the_service_url() {
    let s = setup();
    let antigravity = s.hosted(HOSTED);
    let installed = antigravity.install(None);
    assert_eq!(
        installed.status,
        Status::Installed,
        "{:?}",
        installed.message
    );
    assert_eq!(s.json("mcp_config.json"), remote(HOSTED));
    assert_eq!(s.sidecar()["url"], HOSTED);
    // The hooks still run this Orka, and nothing outside the plugin's folder
    // changes.
    assert_eq!(
        s.json("hooks.json"),
        hooks(&format!(
            "'{ORKA}' --profile 'default' --orka-hook antigravity"
        ))
    );
    let entries: Vec<_> = fs::read_dir(&s.config)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, ["plugins"]);
    assert_eq!(antigravity.inspect(None).status, Status::UpToDate);
    assert!(s.calls().is_empty());
}

#[test]
fn update_moves_the_plugins_connector_to_hosted_mcp_and_back() {
    let s = setup();
    let local = s.antigravity(ORKA);
    local.install(None);
    assert_eq!(s.sidecar().get("url"), None);

    // The service starts accepting Antigravity.
    let hosted = s.hosted(HOSTED);
    assert_eq!(hosted.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(hosted.check_or_update(true, None).status, Status::Updated);
    assert_eq!(s.json("mcp_config.json"), remote(HOSTED));
    assert_eq!(s.sidecar()["url"], HOSTED);
    assert_eq!(hosted.inspect(None).status, Status::UpToDate);

    // It stops: the plugin's connector runs this Orka again.
    assert_eq!(local.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(local.check_or_update(true, None).status, Status::Updated);
    assert_eq!(
        s.json("mcp_config.json"),
        json!({"mcpServers":{"orka":{"command":ORKA,"args":["--orka-plugin"]}}})
    );
    assert_eq!(s.sidecar().get("url"), None);
    assert_eq!(local.inspect(None).status, Status::UpToDate);
    assert!(s.calls().is_empty());
}

#[test]
fn a_service_change_rewrites_the_plugins_connector() {
    let s = setup();
    s.hosted(HOSTED).install(None);
    let moved = "https://orka.example.test/mcp/moved";
    let antigravity = s.hosted(moved);
    assert_eq!(antigravity.inspect(None).status, Status::UpdateAvailable);
    assert_eq!(
        antigravity.check_or_update(true, None).status,
        Status::Updated
    );
    assert_eq!(s.json("mcp_config.json"), remote(moved));
    assert_eq!(s.sidecar()["url"], moved);
}

#[test]
fn a_global_server_at_the_service_url_gets_no_second_connector() {
    for server in [
        format!(r#"{{"serverUrl": "{HOSTED}"}}"#),
        // Antigravity also reads `url` as `serverUrl`.
        format!(r#"{{"url": "{HOSTED}"}}"#),
        r#"{"serverUrl": "https://ORKA.example.test:443/mcp/hosted/"}"#.to_owned(),
    ] {
        let s = setup();
        let path = s.config.join("mcp_config.json");
        let config = global(&server);
        fs::write(&path, &config).unwrap();
        let antigravity = s.hosted(HOSTED);
        assert_eq!(
            antigravity.install(None).status,
            Status::Installed,
            "{server}"
        );
        assert!(!s.plugin("mcp_config.json").exists(), "{server}");
        assert_eq!(
            antigravity.check_or_update(true, None).status,
            Status::UpToDate
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), config);
        assert!(s.calls().is_empty());
    }
}

#[test]
fn moving_to_hosted_mcp_takes_away_a_global_server_that_runs_orka() {
    // As Orka's earlier instructions had people add it, beside a server of
    // their own.
    let s = setup();
    let path = s.config.join("mcp_config.json");
    let mine = json!({"command": "/usr/local/bin/mine"});
    fs::write(
        &path,
        json!({"mcpServers": {
            "orka": {"command": ORKA, "args": ["--orka-plugin"]},
            "mine": mine,
        }})
        .to_string(),
    )
    .unwrap();
    s.antigravity(ORKA).install(None);
    assert!(!s.plugin("mcp_config.json").exists());

    let hosted = s.hosted(HOSTED);
    assert_eq!(hosted.inspect(None).status, Status::UpdateAvailable);
    let waiting = hosted.check_or_update(true, Some(Status::AppLocationRequired));
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(waiting.switch_held);
    let updated = hosted.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated, "{:?}", updated.message);
    assert!(updated.transport_changed);
    let home = s.config.parent().unwrap().parent().unwrap();
    assert_eq!(s.calls(), [format!("{}|mcp remove orka", home.display())]);
    let global: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(global["mcpServers"], json!({"mine": mine}));
    assert_eq!(s.json("mcp_config.json"), remote(HOSTED));
    assert_eq!(s.sidecar()["url"], HOSTED);
    assert_eq!(hosted.inspect(None).status, Status::UpToDate);
    assert_eq!(s.calls().len(), 1);
}

#[test]
fn a_global_server_that_runs_orka_and_cant_be_taken_away_stops_the_move_first() {
    let s = setup();
    let path = s.config.join("mcp_config.json");
    // `agy mcp` refuses a file with comments.
    let config = global(&format!(
        r#"{{"command": "{ORKA}", "args": ["--orka-plugin"]}}"#
    ));
    fs::write(&path, &config).unwrap();
    s.antigravity(ORKA).install(None);
    let recorded = s.sidecar();
    let failed = s.hosted(HOSTED).check_or_update(true, None);
    assert_eq!(failed.status, Status::Error);
    assert_eq!(failed.message, Some(s.left()));
    // Nothing changed, so the global server is still the only connector.
    assert_eq!(fs::read_to_string(&path).unwrap(), config);
    assert!(!s.plugin("mcp_config.json").exists());
    assert_eq!(s.sidecar(), recorded);

    // Without the `agy` CLI, as with only the app installed.
    let plain =
        json!({"mcpServers": {"orka": {"command": ORKA, "args": ["--orka-plugin"]}}}).to_string();
    fs::write(&path, &plain).unwrap();
    let app = Antigravity::new(
        Some(s.config.clone()),
        s.config.clone(),
        ORKA,
        "default",
        Transport::Hosted(reqwest::Url::parse(HOSTED).unwrap()),
    )
    .unwrap();
    let failed = app.check_or_update(true, None);
    assert_eq!(failed.status, Status::Error);
    assert_eq!(failed.message, Some(s.left()));
    assert!(!s.plugin("mcp_config.json").exists());
    assert_eq!(s.sidecar(), recorded);
    assert!(s.calls().is_empty());

    // Once the person removes it, as the message asks, the next update
    // finishes the move and says so.
    fs::remove_file(&path).unwrap();
    let hosted = s.hosted(HOSTED);
    assert_eq!(hosted.inspect(None).status, Status::UpdateAvailable);
    let waiting = hosted.check_or_update(true, Some(Status::AppLocationRequired));
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(waiting.switch_held);
    let moved = hosted.check_or_update(true, None);
    assert_eq!(moved.status, Status::Updated, "{:?}", moved.message);
    assert!(moved.transport_changed);
    assert_eq!(s.json("mcp_config.json"), remote(HOSTED));
    assert_eq!(s.sidecar()["url"], HOSTED);
    assert!(s.calls().is_empty());
    assert_eq!(hosted.inspect(None).status, Status::UpToDate);
    assert!(!hosted.switches());
}

#[test]
fn a_global_server_the_person_removes_while_antigravity_stays_local_is_no_move() {
    let s = setup();
    let path = global_bridge(&s);
    s.antigravity(ORKA).install(None);
    assert!(!s.plugin("mcp_config.json").exists());
    // The plugin's own local connector takes its place.
    fs::remove_file(&path).unwrap();
    let local = s.antigravity(ORKA);
    let updated = local.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated, "{:?}", updated.message);
    assert!(!updated.transport_changed);
    assert!(s.plugin("mcp_config.json").exists());
}

#[test]
fn the_persons_global_server_at_the_service_url_is_no_move_when_it_goes_or_the_url_changes() {
    let moved = "https://orka.example.test/mcp/moved";
    for (case, url) in [
        ("the person removes it", HOSTED),
        ("the service moves", moved),
    ] {
        let s = setup();
        let path = s.config.join("mcp_config.json");
        fs::write(&path, remote(HOSTED).to_string()).unwrap();
        s.hosted(HOSTED).install(None);
        assert!(!s.plugin("mcp_config.json").exists(), "{case}");
        if url == HOSTED {
            fs::remove_file(&path).unwrap();
        }
        // Antigravity was on Hosted MCP through that server, so the plugin's
        // own Hosted MCP connector isn't a move.
        let antigravity = s.hosted(url);
        let waiting = antigravity.check_or_update(true, Some(Status::AppLocationRequired));
        assert_eq!(waiting.status, Status::AppLocationRequired, "{case}");
        assert!(!waiting.switch_held, "{case}");
        let updated = antigravity.check_or_update(true, None);
        assert_eq!(
            updated.status,
            Status::Updated,
            "{case}: {:?}",
            updated.message
        );
        assert!(!updated.transport_changed, "{case}");
        assert_eq!(s.json("mcp_config.json"), remote(url), "{case}");
    }
}

#[test]
fn an_install_that_stopped_before_its_connector_is_no_move_once_an_update_finishes_it() {
    // The record an install leaves when it stops after writing some of
    // Orka's files but not the plugin's connector: no connector was in
    // place, and the version isn't this one yet.
    let s = setup();
    let hosted = s.hosted(HOSTED);
    hosted.install(None);
    fs::remove_file(s.plugin("mcp_config.json")).unwrap();
    let mut sidecar = s.sidecar();
    let record = sidecar.as_object_mut().unwrap();
    record.remove("connected");
    record.remove("url");
    record.insert("version".into(), json!(""));
    record["files"].as_object_mut().unwrap().remove(CONNECTOR);
    fs::write(s.config.join(SIDECAR), sidecar.to_string()).unwrap();

    let waiting = hosted.check_or_update(true, Some(Status::AppLocationRequired));
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(!waiting.switch_held);
    let finished = hosted.check_or_update(true, None);
    assert_eq!(finished.status, Status::Updated, "{:?}", finished.message);
    assert!(!finished.transport_changed);
    assert_eq!(s.json("mcp_config.json"), remote(HOSTED));
}

#[test]
fn a_connector_the_person_deleted_or_turned_off_moves_like_orkas_own() {
    for case in ["deleted", "turned off"] {
        let change = |s: &Setup| {
            if case == "deleted" {
                fs::remove_file(s.plugin("mcp_config.json")).unwrap();
                return;
            }
            let mut connector = s.json("mcp_config.json");
            connector["mcpServers"]["orka"]["disabled"] = json!(true);
            fs::write(s.plugin("mcp_config.json"), connector.to_string()).unwrap();
        };
        let s = setup();
        s.antigravity(ORKA).install(None);
        // Orka writes its plugin's connector again, so an update that gives it
        // the other kind moves Antigravity.
        change(&s);
        let hosted = s.hosted(HOSTED);
        let waiting = hosted.check_or_update(true, Some(Status::AppLocationRequired));
        assert!(waiting.switch_held, "{case}");
        let moved = hosted.check_or_update(true, None);
        assert_eq!(moved.status, Status::Updated, "{case}: {:?}", moved.message);
        assert!(moved.transport_changed, "{case}");
        assert_eq!(s.json("mcp_config.json"), remote(HOSTED), "{case}");

        change(&s);
        let local = s.antigravity(ORKA);
        let back = local.check_or_update(true, None);
        assert_eq!(back.status, Status::Updated, "{case}: {:?}", back.message);
        assert!(back.transport_changed, "{case}");

        // Written again as the same kind, it isn't a move.
        change(&s);
        let again = local.check_or_update(true, None);
        assert_eq!(again.status, Status::Updated, "{case}: {:?}", again.message);
        assert!(!again.transport_changed, "{case}");
        assert!(s.calls().is_empty(), "{case}");
    }
}

#[test]
fn a_move_left_unfinished_is_no_move_once_the_service_stops_offering_hosted_mcp() {
    // `agy` left the global server after the plugin's connector moved, so
    // Antigravity lists both. Then the service stops offering Hosted MCP,
    // and the global server is the connector again.
    let s = setup();
    let path = global_bridge(&s);
    s.antigravity(ORKA).install(None);
    let home = s.config.parent().unwrap().parent().unwrap().to_owned();
    fs::write(home.join("agy-keeps"), "").unwrap();
    assert_eq!(
        s.hosted(HOSTED).check_or_update(true, None).status,
        Status::Error
    );
    assert_eq!(s.json("mcp_config.json"), remote(HOSTED));

    let local = s.antigravity(ORKA);
    let waiting = local.check_or_update(true, Some(Status::AppLocationRequired));
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(!waiting.switch_held);
    let updated = local.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated, "{:?}", updated.message);
    assert!(!updated.transport_changed);
    assert!(!s.plugin("mcp_config.json").exists());
    assert!(path.is_file());
    assert_eq!(local.inspect(None).status, Status::UpToDate);
}

#[test]
fn a_global_server_agy_leaves_in_place_fails_the_move() {
    let s = setup();
    let path = s.config.join("mcp_config.json");
    let config =
        json!({"mcpServers": {"orka": {"command": ORKA, "args": ["--orka-plugin"]}}}).to_string();
    fs::write(&path, &config).unwrap();
    s.antigravity(ORKA).install(None);
    fs::write(
        s.config
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("agy-keeps"),
        "",
    )
    .unwrap();
    let failed = s.hosted(HOSTED).check_or_update(true, None);
    assert_eq!(failed.status, Status::Error);
    assert_eq!(failed.message, Some(s.left()));
    assert_eq!(s.calls().len(), 1);
    assert_eq!(fs::read_to_string(&path).unwrap(), config);
    // The plugin's files are written by then, so Antigravity lists both until
    // the global server goes. Orka hasn't recorded the move, so it doesn't
    // refuse the local connector.
    assert_eq!(s.json("mcp_config.json"), remote(HOSTED));
    assert_eq!(s.sidecar().get("url"), None);
}

#[test]
fn a_global_server_orka_doesnt_run_stays_on_a_hosted_service() {
    for server in [
        format!(r#"{{"command": "{ORKA}", "args": ["--orka-plugin"], "disabled": true}}"#),
        format!(r#"{{"command": "{ORKA}", "args": ["--orka-plugin", "--profile", "work"]}}"#),
        r#"{"command": "/Users/someone/orka/libexec/orka-mcp", "args": ["--orka-plugin"]}"#
            .to_owned(),
        r#"{"serverUrl": "https://example.com/mcp"}"#.to_owned(),
    ] {
        let s = setup();
        let path = s.config.join("mcp_config.json");
        let config = global(&server);
        fs::write(&path, &config).unwrap();
        let antigravity = s.hosted(HOSTED);
        assert_eq!(
            antigravity.install(None).status,
            Status::Installed,
            "{server}"
        );
        assert_eq!(s.json("mcp_config.json"), remote(HOSTED), "{server}");
        assert_eq!(
            antigravity.inspect(None).status,
            Status::UpToDate,
            "{server}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), config);
        assert!(s.calls().is_empty(), "{server}");
    }
}

#[test]
fn an_unreadable_record_doesnt_stop_the_update_at_orkas_own_connector() {
    let s = setup();
    s.hosted("https://other.example.test/mcp/hosted")
        .install(None);
    fs::write(s.config.join(SIDECAR), "not json").unwrap();
    let antigravity = s.hosted(HOSTED);
    assert_eq!(antigravity.inspect(None).status, Status::UpdateAvailable);
    let updated = antigravity.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated, "{:?}", updated.message);
    assert_eq!(s.json("mcp_config.json"), remote(HOSTED));
    assert_eq!(s.sidecar()["url"], HOSTED);
}

#[test]
fn another_server_at_the_service_url_stops_a_move_from_the_local_connector() {
    let s = setup();
    s.antigravity(ORKA).install(None);
    let local = s.json("mcp_config.json");
    let recorded = s.sidecar();
    let path = s.config.join("mcp_config.json");
    let config = json!({"mcpServers": {"thencee": {"serverUrl": HOSTED}}}).to_string();
    fs::write(&path, &config).unwrap();
    let failed = s.hosted(HOSTED).check_or_update(true, None);
    assert_eq!(failed.status, Status::Error);
    assert!(failed.message.unwrap().contains("through “thencee”"));
    assert_eq!(s.json("mcp_config.json"), local);
    assert_eq!(s.sidecar(), recorded);
    assert_eq!(fs::read_to_string(&path).unwrap(), config);
}

#[test]
fn remove_takes_away_the_hosted_connector() {
    let s = setup();
    s.hosted(HOSTED).install(None);
    // Settings removes with the local connector's setup, whichever Orka
    // registered.
    let removed = s.antigravity(ORKA).remove().unwrap();
    assert_eq!(removed.status, Status::NotInstalled);
    assert!(removed.connector_removed);
    assert_eq!(removed.message, None);
    assert!(!s.config.join(PLUGIN).exists());
}

#[test]
fn a_remote_connector_left_in_orkas_folder_is_replaced() {
    // A Remove kept the connector the person edited, and Orka no longer has
    // a record of it, whichever service it points at.
    let s = setup();
    s.hosted("https://other.example.test/mcp/hosted")
        .install(None);
    fs::write(
        s.plugin("mcp_config.json"),
        json!({"mcpServers":{"orka":{"serverUrl":"https://other.example.test/mcp/hosted","headers":{}}}})
            .to_string(),
    )
    .unwrap();
    s.hosted(HOSTED).remove().unwrap();
    assert!(s.plugin("mcp_config.json").is_file());
    let installed = s.hosted(HOSTED).install(None);
    assert_eq!(
        installed.status,
        Status::Installed,
        "{:?}",
        installed.message
    );
    assert_eq!(s.json("mcp_config.json"), remote(HOSTED));
    assert_eq!(s.sidecar()["url"], HOSTED);
}

#[test]
fn another_server_at_the_service_url_stops_the_move() {
    for (server, stops) in [
        (format!(r#"{{"serverUrl": "{HOSTED}/"}}"#), true),
        (format!(r#"{{"url": "{HOSTED}"}}"#), true),
        (
            format!(r#"{{"serverUrl": "{HOSTED}", "disabled": true}}"#),
            false,
        ),
    ] {
        let s = setup();
        let path = s.config.join("mcp_config.json");
        let config =
            json!({"mcpServers": {"thencee": serde_json::from_str::<Value>(&server).unwrap()}})
                .to_string();
        fs::write(&path, &config).unwrap();
        let installed = s.hosted(HOSTED).install(None);
        if stops {
            assert_eq!(installed.status, Status::InstallError, "{server}");
            assert_eq!(
                installed.message.as_deref(),
                Some("Antigravity already connects to this Thencee service through “thencee”, so Thencee changed nothing. Remove “thencee” from Antigravity’s configuration, then try again."),
                "{server}"
            );
            assert!(!s.config.join(PLUGIN).exists(), "{server}");
        } else {
            assert_eq!(installed.status, Status::Installed, "{server}");
            assert_eq!(s.json("mcp_config.json"), remote(HOSTED));
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), config);
        assert!(s.calls().is_empty());
    }
}

/// A global `orka` server that runs this Orka's local connector, as Orka's
/// earlier instructions had people add.
fn global_bridge(s: &Setup) -> PathBuf {
    let path = s.config.join("mcp_config.json");
    fs::write(
        &path,
        json!({"mcpServers": {"orka": {"command": ORKA, "args": ["--orka-plugin"]}}}).to_string(),
    )
    .unwrap();
    path
}

#[test]
fn settings_hears_when_an_update_moves_antigravity_between_connectors() {
    let s = setup();
    s.antigravity(ORKA).install(None);
    let held = |antigravity: &Antigravity| {
        antigravity.check_or_update(true, Some(Status::AppLocationRequired))
    };

    // While Orka runs from a disk image, the move to Hosted MCP waits.
    let hosted = s.hosted(HOSTED);
    let waiting = held(&hosted);
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(waiting.switch_held);
    let moved = hosted.check_or_update(true, None);
    assert_eq!(moved.status, Status::Updated, "{:?}", moved.message);
    assert!(moved.transport_changed);
    assert!(!moved.switch_held);
    assert_eq!(hosted.inspect(None).status, Status::UpToDate);
    assert!(!hosted.switches());

    // A new Hosted MCP address isn't a move: Antigravity signs in the same
    // way.
    let readdressed = s.hosted("https://orka.example.test/mcp/moved");
    let waiting = held(&readdressed);
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(!waiting.switch_held);
    let updated = readdressed.check_or_update(true, None);
    assert_eq!(updated.status, Status::Updated);
    assert!(!updated.transport_changed);

    // Back to the local connector is one.
    let local = s.antigravity(ORKA);
    assert!(held(&local).switch_held);
    let back = local.check_or_update(true, None);
    assert_eq!(back.status, Status::Updated);
    assert!(back.transport_changed);

    // A newer plugin alone doesn't change how Antigravity connects.
    let mut sidecar = s.sidecar();
    sidecar["version"] = json!("0.3.0");
    fs::write(s.config.join(SIDECAR), sidecar.to_string()).unwrap();
    let waiting = held(&local);
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(!waiting.switch_held);
    let refreshed = local.check_or_update(true, None);
    assert_eq!(refreshed.status, Status::Updated);
    assert!(!refreshed.transport_changed);
    assert!(s.calls().is_empty());
}

#[test]
fn settings_shows_how_antigravity_connects_through_orkas_server_or_the_persons_own() {
    let hosted = Transport::Hosted(reqwest::Url::parse(HOSTED).unwrap());
    let shown = |status: HostStatus| (status.status, status.transport);
    let s = setup();
    let local = s.antigravity(ORKA);
    assert_eq!(
        shown(local.install(None)),
        (Status::Installed, Some(Transport::Local))
    );
    // Before an update moves the plugin's connector, the row says where it
    // goes.
    let service = s.hosted(HOSTED);
    assert_eq!(
        shown(service.inspect(None)),
        (Status::UpdateAvailable, Some(hosted.clone()))
    );
    assert_eq!(
        shown(service.check_or_update(true, None)),
        (Status::Updated, Some(hosted.clone()))
    );

    // The person's own global server at the service's URL is the connector:
    // the plugin carries none, and Antigravity still connects through Hosted
    // MCP.
    let path = s.config.join("mcp_config.json");
    fs::write(&path, remote(HOSTED).to_string()).unwrap();
    let shared = s.hosted(HOSTED);
    assert_eq!(
        shown(shared.check_or_update(true, None)),
        (Status::Updated, Some(hosted.clone()))
    );
    assert!(!s.plugin("mcp_config.json").exists());
    assert_eq!(
        shown(shared.inspect(None)),
        (Status::UpToDate, Some(hosted.clone()))
    );

    // A connector the person edited in Orka's folder isn't Orka's until an
    // update writes it again.
    fs::remove_file(&path).unwrap();
    let service = s.hosted(HOSTED);
    assert_eq!(service.check_or_update(true, None).status, Status::Updated);
    fs::write(
        s.plugin("mcp_config.json"),
        remote("https://mine.example.test/mcp").to_string(),
    )
    .unwrap();
    assert_eq!(
        shown(service.inspect(None)),
        (Status::UpdateAvailable, None)
    );

    // A newer Orka's setup stays as it is, so its connector counts only while
    // it is the one this Orka sets up.
    assert_eq!(service.check_or_update(true, None).status, Status::Updated);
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
fn a_move_that_stopped_partway_is_announced_by_the_update_that_finishes_it() {
    for (case, keeps) in [
        // `agy` reports success but leaves the global server.
        ("agy left the global server", true),
        // `agy` took the global server away, then failed.
        ("agy failed after taking it away", false),
    ] {
        let s = setup();
        global_bridge(&s);
        s.antigravity(ORKA).install(None);
        let home = s.config.parent().unwrap().parent().unwrap().to_owned();
        let agy = fs::read_to_string(&s.agy).unwrap();
        if keeps {
            fs::write(home.join("agy-keeps"), "").unwrap();
        } else {
            fs::write(&s.agy, format!("{agy}sys.exit(1)\n")).unwrap();
        }
        let hosted = s.hosted(HOSTED);
        assert_eq!(
            hosted.check_or_update(true, None).status,
            Status::Error,
            "{case}"
        );
        let _ = fs::remove_file(home.join("agy-keeps"));
        fs::write(&s.agy, &agy).unwrap();

        let waiting = hosted.check_or_update(true, Some(Status::AppLocationRequired));
        assert_eq!(waiting.status, Status::AppLocationRequired, "{case}");
        assert!(waiting.switch_held, "{case}");
        let finished = hosted.check_or_update(true, None);
        assert_eq!(
            finished.status,
            Status::Updated,
            "{case}: {:?}",
            finished.message
        );
        assert!(finished.transport_changed, "{case}");
        // `agy` runs again only while the global server is there.
        assert_eq!(s.calls().len(), if keeps { 2 } else { 1 }, "{case}");
        assert_eq!(hosted.inspect(None).status, Status::UpToDate, "{case}");
    }
}

#[test]
fn a_move_orka_quit_during_is_announced_by_the_update_that_finishes_it() {
    let s = setup();
    global_bridge(&s);
    s.antigravity(ORKA).install(None);
    // The record on disk while `agy` runs is what Orka leaves if it quits
    // then.
    let record = s.config.join("record-while-agy-ran");
    let agy = fs::read_to_string(&s.agy).unwrap();
    fs::write(
        &s.agy,
        format!(
            "{agy}import shutil\nshutil.copy(os.path.join(os.environ[\"HOME\"], \".gemini/config\", {SIDECAR:?}), {:?})\n",
            record.display().to_string()
        ),
    )
    .unwrap();
    let hosted = s.hosted(HOSTED);
    assert_eq!(hosted.check_or_update(true, None).status, Status::Updated);
    fs::copy(&record, s.config.join(SIDECAR)).unwrap();
    let finished = hosted.check_or_update(true, None);
    assert_eq!(finished.status, Status::Updated, "{:?}", finished.message);
    assert!(finished.transport_changed);
    assert_eq!(s.sidecar()["url"], HOSTED);
}

#[test]
fn a_move_the_person_finishes_by_hand_is_recorded_and_announced() {
    // `agy` reported success but left the global server, and then the person
    // removed it by hand, as the update's message asks: the plugin's
    // connector moved without Orka recording its URL.
    let s = setup();
    let path = global_bridge(&s);
    s.antigravity(ORKA).install(None);
    fs::write(
        s.config
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("agy-keeps"),
        "",
    )
    .unwrap();
    let hosted = s.hosted(HOSTED);
    assert_eq!(hosted.check_or_update(true, None).status, Status::Error);
    fs::remove_file(&path).unwrap();
    assert_eq!(s.json("mcp_config.json"), remote(HOSTED));
    assert_eq!(s.sidecar().get("url"), None);

    // The next update records it, so that Orka refuses the local connector
    // and a service change still moves it, and it announces the move.
    assert_eq!(hosted.inspect(None).status, Status::UpdateAvailable);
    let waiting = hosted.check_or_update(true, Some(Status::AppLocationRequired));
    assert_eq!(waiting.status, Status::AppLocationRequired);
    assert!(waiting.switch_held);
    let finished = hosted.check_or_update(true, None);
    assert_eq!(finished.status, Status::Updated, "{:?}", finished.message);
    assert!(finished.transport_changed);
    assert_eq!(s.sidecar()["url"], HOSTED);
    assert_eq!(s.calls().len(), 1);
    assert_eq!(hosted.inspect(None).status, Status::UpToDate);
}

#[test]
fn the_person_signs_antigravity_out_of_orka() {
    let s = setup();
    let local = s.antigravity(ORKA);
    local.install(None);
    assert_eq!(local.sign_out_of_orka(), SignOut::Nothing);

    let hosted = s.hosted(HOSTED);
    assert_eq!(hosted.check_or_update(true, None).status, Status::Updated);
    // Antigravity signs out of an MCP server only in its /mcp panel.
    assert_eq!(hosted.sign_out_of_orka(), SignOut::Left);
    assert!(s.calls().is_empty());

    // The plugin's server turned off holds no sign-in.
    let path = s.plugin("mcp_config.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    config["mcpServers"]["orka"]["disabled"] = json!(true);
    fs::write(&path, config.to_string()).unwrap();
    assert_eq!(hosted.sign_out_of_orka(), SignOut::Nothing);
}
