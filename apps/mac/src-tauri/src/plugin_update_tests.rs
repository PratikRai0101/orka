use super::*;
use serde_json::json;
use std::os::unix::fs::{symlink, PermissionsExt};

const LOCAL: Transports = Transports {
    codex: Transport::Local,
    claude: Transport::Local,
    opencode: Transport::Local,
    pi: Transport::Local,
    antigravity: Transport::Local,
};

const HOSTED: &str = "https://mcp.example.test/mcp";

fn hosted(url: &str) -> Transport {
    Transport::Hosted(reqwest::Url::parse(url).unwrap())
}

/// The service as `GET /v2/instance` describes it with Hosted MCP on.
fn instance(mode: &str, local_assistants: Option<Value>) -> Value {
    let mut instance = json!({"mode":mode,"hostedMcp":1,"hostedMcpServer":{"url":HOSTED}});
    if let Some(listed) = local_assistants {
        instance["hostedMcpServer"]["localAssistants"] = listed;
    }
    instance
}

/// Whether Settings hears that an update changed how the assistant connects.
fn switched(host: &HostStatus) -> bool {
    serde_json::to_value(host).unwrap()["transportChanged"] == true
}

/// Whether Settings hears that the assistant waits for the app to move before
/// it changes how it connects.
fn waits_to_switch(host: &HostStatus) -> bool {
    serde_json::to_value(host).unwrap()["switchHeld"] == true
}

/// The assistants Orka sets up with the service's Hosted MCP.
fn hosted_assistants(instance: &Value) -> Vec<Tool> {
    [
        Tool::Codex,
        Tool::Claude,
        Tool::OpenCode,
        Tool::Pi,
        Tool::Antigravity,
    ]
    .into_iter()
    .filter(|tool| advertised_transport(instance, *tool) != Transport::Local)
    .collect()
}

#[test]
fn a_service_without_a_usable_hosted_endpoint_uses_the_local_connector() {
    for instance in [
        json!({}),
        json!({"mode":"cloud","hostedMcp":0}),
        json!({"mode":"cloud","hostedMcp":1}),
        json!({"mode":"cloud","hostedMcpServer":{"url":"http://api.example.test/mcp"}}),
        json!({"mode":"cloud","hostedMcpServer":{"url":"https://user@api.example.test/mcp"}}),
        json!({"mode":"cloud","hostedMcpServer":{"url":"https://api.example.test/mcp?token=secret"}}),
        json!({"mode":"cloud","hostedMcpServer":{"url":"https://api.example.test/"}}),
        json!({"mode":"cloud","hostedMcpServer":{"localAssistants":["codex"]}}),
    ] {
        assert!(hosted_assistants(&instance).is_empty(), "{instance}");
    }
}

#[test]
fn a_self_hosted_service_without_a_list_keeps_the_local_connector() {
    // Its redirect allowlist refuses the random loopback callbacks that Codex
    // and Claude Code sign in to Hosted MCP with.
    assert!(hosted_assistants(&instance("self-hosted", None)).is_empty());
}

#[test]
fn orka_cloud_without_a_list_keeps_hosted_mcp_for_codex_and_claude_code() {
    assert_eq!(
        hosted_assistants(&instance("cloud", None)),
        [Tool::Codex, Tool::Claude]
    );
}

#[test]
fn a_list_of_local_assistants_chooses_hosted_mcp_per_assistant() {
    for (mode, listed, expected) in [
        ("cloud", json!(["claude_code"]), &[Tool::Claude][..]),
        ("self-hosted", json!(["codex"]), &[Tool::Codex]),
        ("self-hosted", json!(["opencode"]), &[Tool::OpenCode]),
        ("self-hosted", json!(["pi"]), &[Tool::Pi]),
        ("self-hosted", json!(["antigravity"]), &[Tool::Antigravity]),
        (
            "self-hosted",
            json!(["codex", "claude_code", "opencode", "pi", "antigravity"]),
            &[
                Tool::Codex,
                Tool::Claude,
                Tool::OpenCode,
                Tool::Pi,
                Tool::Antigravity,
            ],
        ),
        ("cloud", json!([]), &[]),
        (
            "cloud",
            json!(["claude", "Codex", "OpenCode", "Pi", "Antigravity"]),
            &[],
        ),
    ] {
        let instance = instance(mode, Some(listed));
        assert_eq!(hosted_assistants(&instance), expected, "{instance}");
    }
}

#[test]
fn settings_shows_each_host_transport() {
    let transports = Transports {
        codex: hosted(HOSTED),
        claude: Transport::Local,
        opencode: Transport::Local,
        pi: Transport::Local,
        antigravity: Transport::Local,
    };
    // OpenCode's, Pi's and Antigravity's setups say how they connect; their
    // own tests cover that.
    let shown = [
        HostStatus::new(Tool::Codex, Status::UpToDate, None).with_transport(&transports),
        HostStatus::new(Tool::Claude, Status::UpToDate, None).with_transport(&transports),
        // Without the service, Orka can't tell how it will connect Codex,
        // OpenCode, Pi or Antigravity.
        HostStatus::new(Tool::Codex, Status::Unavailable, None),
        HostStatus::new(Tool::OpenCode, Status::Unavailable, None),
        HostStatus::new(Tool::Pi, Status::Unavailable, None),
        HostStatus::new(Tool::Antigravity, Status::Unavailable, None),
    ]
    .map(|host| {
        serde_json::to_value(host)
            .unwrap()
            .get("transport")
            .cloned()
    });
    assert_eq!(
        shown,
        [
            Some(json!("hosted")),
            Some(json!("local")),
            None,
            None,
            None,
            None
        ]
    );
}

#[test]
fn hosted_install_uses_the_advertised_endpoint_in_both_host_manifests() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("marketplace");
    let remote = HOSTED;
    let transport = Transports::advertised(&instance("cloud", None));
    let (mut archive, version) = bundle().unwrap();
    create_marketplace(&root, &mut archive, &transport).unwrap();
    assert_eq!(local_source_version(&root), Some(version.clone()));
    assert!(package_matches_bundle(&root, &mut archive, &transport));
    assert!(!package_matches_bundle(&root, &mut archive, &LOCAL));
    let source = root.join(PLUGIN_PATH);
    assert_eq!(
        json_file(&source.join(CLAUDE_MCP)),
        Some(serde_json::json!({
            "mcpServers": { "orka": { "type": "http", "url": remote } }
        }))
    );
    assert_eq!(
        json_file(&source.join(CODEX_MCP)),
        Some(serde_json::json!({
            "mcpServers": { "orka": { "url": remote } }
        }))
    );
    stage_package(&root, &mut archive, &version, &LOCAL).unwrap();
    assert!(package_matches_bundle(&root, &mut archive, &LOCAL));
    assert_eq!(
        json_file(&source.join(CLAUDE_MCP)).unwrap()["mcpServers"]["orka"]["args"],
        serde_json::json!(["--orka-plugin"])
    );
}

#[test]
fn one_package_holds_hosted_mcp_for_one_host_and_the_local_connector_for_the_other() {
    let (mut archive, version) = bundle().unwrap();
    let elsewhere = reqwest::Url::parse("https://other.example.test/mcp").unwrap();
    for (listed, hosted_path, local_path) in [
        ("codex", CODEX_MCP, CLAUDE_MCP),
        ("claude_code", CLAUDE_MCP, CODEX_MCP),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("marketplace");
        let mixed = Transports::advertised(&instance("self-hosted", Some(json!([listed]))));
        create_marketplace(&root, &mut archive, &mixed).unwrap();
        // Orka recognizes its own package, so a later check can update it.
        assert_eq!(
            local_source_version(&root),
            Some(version.clone()),
            "{listed}"
        );
        assert!(package_matches_bundle(&root, &mut archive, &mixed));
        for other in [LOCAL, Transports::advertised(&instance("cloud", None))] {
            assert!(!package_matches_bundle(&root, &mut archive, &other));
        }
        let source = root.join(PLUGIN_PATH);
        let server =
            |path: &str| json_file(&source.join(path)).unwrap()["mcpServers"]["orka"].clone();
        assert_eq!(server(hosted_path)["url"], HOSTED);
        assert_eq!(server(local_path)["args"], json!(["--orka-plugin"]));
        // Orka names one Hosted MCP endpoint, so a package naming two isn't its own.
        put(
            &source.join(local_path),
            hosted_manifest(&elsewhere, local_path == CLAUDE_MCP),
        );
        assert_eq!(local_source_version(&root), None, "{listed}");
    }
}

#[test]
fn a_self_hosted_service_moves_a_hosted_install_back_to_the_local_connector() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("marketplace");
    let codex = temp.path().join("codex");
    let (mut archive, version) = bundle().unwrap();
    // An earlier Orka set Codex up with a self-hosted service's Hosted MCP,
    // which Codex can't sign in to.
    let earlier = Transports {
        codex: hosted(HOSTED),
        claude: hosted(HOSTED),
        opencode: Transport::Local,
        pi: Transport::Local,
        antigravity: Transport::Local,
    };
    create_marketplace(&root, &mut archive, &earlier).unwrap();
    let assistants = [
        cli(&codex, &root, Tool::Codex, true, &version),
        Assistant {
            tool: Tool::Claude,
            binary: None,
        },
    ];
    db::atomic(
        &assistants[0].transport_record(&root),
        earlier.codex.key().as_bytes(),
    )
    .unwrap();
    let now = Transports::advertised(&instance("self-hosted", None));

    // The local connector can't find a copy of the app run from a disk image,
    // so Orka asks for the app to be moved before it switches, with or without
    // a newer plugin.
    let blocked = now.install_blocked(Some(Status::AppLocationRequired));
    for installed in ["old", "new"] {
        fs::copy(codex.join(installed), codex.join("installed")).unwrap();
        for update in [false, true] {
            let held = check_or_update(&root, &assistants, update, blocked, &now).unwrap();
            assert_eq!(
                held.hosts[0].status,
                Status::AppLocationRequired,
                "{installed}"
            );
            assert!(waits_to_switch(&held.hosts[0]), "{installed}");
        }
        assert!(package_matches_bundle(&root, &mut archive, &earlier));
    }

    let found = check_or_update(&root, &assistants, false, None, &now).unwrap();
    assert_eq!(found.hosts[0].status, Status::UpdateAvailable);
    assert!(!waits_to_switch(&found.hosts[0]));
    let updated = check_or_update(&root, &assistants, true, None, &now).unwrap();
    assert_eq!(updated.hosts[0].status, Status::Updated);
    assert_eq!(updated.hosts[0].transport, Some(Transport::Local));
    assert!(switched(&updated.hosts[0]));
    assert!(package_matches_bundle(&root, &mut archive, &LOCAL));
    assert_eq!(
        fs::read_to_string(assistants[0].transport_record(&root)).unwrap(),
        "local"
    );
    let settled = check_or_update(&root, &assistants, false, None, &now).unwrap();
    assert_eq!(settled.hosts[0].status, Status::UpToDate);
    assert!(!switched(&settled.hosts[0]));
}

#[test]
fn a_held_switch_holds_the_package_both_hosts_read() {
    let (mut archive, version) = bundle().unwrap();
    let earlier = Transports {
        codex: hosted(HOSTED),
        claude: hosted(HOSTED),
        opencode: Transport::Local,
        pi: Transport::Local,
        antigravity: Transport::Local,
    };
    // One host keeps Hosted MCP and only needs the newer plugin. The other
    // moves to the local connector, which can't find this copy of the app,
    // even when it is a disabled Codex plugin. Only a moving host that Orka
    // can update waits to switch.
    for (listed, codex_enabled, codex_installed, expected, waiting) in [
        (
            "codex",
            true,
            "old",
            [Status::AppLocationRequired; 2],
            [false, true],
        ),
        (
            "claude_code",
            false,
            "old",
            [Status::Disabled, Status::AppLocationRequired],
            [false, false],
        ),
        (
            "claude_code",
            false,
            "new",
            [Status::Disabled, Status::AppLocationRequired],
            [false, false],
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("marketplace");
        let (codex, claude) = (temp.path().join("codex"), temp.path().join("claude"));
        create_marketplace(&root, &mut archive, &earlier).unwrap();
        let assistants = [
            cli(&codex, &root, Tool::Codex, codex_enabled, &version),
            cli(&claude, &root, Tool::Claude, true, &version),
        ];
        fs::copy(codex.join(codex_installed), codex.join("installed")).unwrap();
        for assistant in &assistants {
            db::atomic(
                &assistant.transport_record(&root),
                earlier.of(assistant.tool).key().as_bytes(),
            )
            .unwrap();
        }
        let now = Transports::advertised(&instance("self-hosted", Some(json!([listed]))));
        let blocked = now.install_blocked(Some(Status::AppLocationRequired));
        let held = check_or_update(&root, &assistants, true, blocked, &now).unwrap();
        let case = format!("{listed} {codex_installed}");
        assert_eq!(statuses(&held.hosts), expected, "{case}");
        let held_switches: Vec<bool> = held.hosts.iter().map(waits_to_switch).collect();
        assert_eq!(held_switches, waiting, "{case}");
        assert!(
            package_matches_bundle(&root, &mut archive, &earlier),
            "{case}"
        );
        assert!(
            !codex.join("calls").exists() && !claude.join("calls").exists(),
            "{case}"
        );
    }
}

#[test]
fn a_host_keeping_its_transport_doesnt_hold_the_package() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("marketplace");
    let (codex, claude) = (temp.path().join("codex"), temp.path().join("claude"));
    let (mut archive, version) = bundle().unwrap();
    // A disabled Codex plugin already runs the local connector. Claude Code
    // keeps Hosted MCP and only needs the newer plugin.
    let now = Transports::advertised(&instance("self-hosted", Some(json!(["claude_code"]))));
    create_marketplace(&root, &mut archive, &now).unwrap();
    let assistants = [
        cli(&codex, &root, Tool::Codex, false, &version),
        cli(&claude, &root, Tool::Claude, true, &version),
    ];
    for assistant in &assistants {
        db::atomic(
            &assistant.transport_record(&root),
            now.of(assistant.tool).key().as_bytes(),
        )
        .unwrap();
    }
    let blocked = now.install_blocked(Some(Status::AppLocationRequired));
    let updated = check_or_update(&root, &assistants, true, blocked, &now).unwrap();
    assert_eq!(
        statuses(&updated.hosts),
        [Status::Disabled, Status::Updated]
    );
    assert!(package_matches_bundle(&root, &mut archive, &now));
    assert!(!codex.join("calls").exists() && claude.join("calls").exists());
}

#[test]
fn where_the_app_is_matters_while_the_package_holds_a_local_connector() {
    let hosted_pair = Transports {
        codex: hosted(HOSTED),
        claude: hosted(HOSTED),
        opencode: Transport::Local,
        pi: Transport::Local,
        antigravity: Transport::Local,
    };
    let mixed = Transports {
        codex: hosted(HOSTED),
        claude: Transport::Local,
        opencode: Transport::Local,
        pi: Transport::Local,
        antigravity: Transport::Local,
    };
    for (transports, location) in [
        (&LOCAL, Some(Status::AppLocationRequired)),
        (&mixed, Some(Status::AppLocationRequired)),
        (&hosted_pair, None),
    ] {
        assert_eq!(
            transports.install_blocked(Some(Status::AppLocationRequired)),
            location
        );
        for status in [Status::DefaultProfileRequired, Status::Unavailable] {
            assert_eq!(transports.install_blocked(Some(status)), Some(status));
        }
        assert_eq!(transports.install_blocked(None), None);
    }
}

fn statuses(hosts: &[HostStatus]) -> Vec<Status> {
    hosts.iter().map(|host| host.status).collect()
}

fn put(path: &Path, value: Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn fixture(root: &Path, version: &str) {
    put(
        &root.join(CATALOGS[0]),
        json!({
            "name": MARKETPLACE,
            "plugins": [
                {"name": "orka", "version": version, "source": "./plugins/orka"},
                {"name": "another-plugin", "source": "./plugins/another"}
            ]
        }),
    );
    let source = root.join(PLUGIN_PATH);
    for manifest in [CODEX_MANIFEST, CLAUDE_MANIFEST] {
        put(
            &source.join(manifest),
            json!({"name": "orka", "version": version}),
        );
    }
    put(
        &source.join(".mcp.json"),
        json!({"mcpServers": {"orka": {"command": LEGACY_BRIDGE, "args": ["--orka-plugin"]}}}),
    );
    fs::write(source.join("obsolete.txt"), "only in the old package").unwrap();
}

fn cli(directory: &Path, root: &Path, tool: Tool, enabled: bool, bundled: &Version) -> Assistant {
    fs::create_dir_all(directory).unwrap();
    let source = root.join(PLUGIN_PATH);
    for (file, version) in [("old", Version::new(0, 3, 0)), ("new", bundled.clone())] {
        let output = match tool {
            Tool::Codex => json!({"installed": [{
                "pluginId": PLUGIN_ID, "version": version.to_string(), "enabled": enabled,
                "source": {"source": "local", "path": source}
            }]}),
            Tool::Claude => json!([{
                "id": PLUGIN_ID, "version": version.to_string(), "enabled": enabled,
                "scope": "user", "readFromFolder": source
            }]),
            Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
        };
        put(&directory.join(file), output);
    }
    let marketplace = match tool {
        Tool::Codex => json!({"marketplaces": [{
            "name": MARKETPLACE, "root": root,
            "marketplaceSource": {"sourceType": "local", "source": root}
        }]}),
        Tool::Claude => json!([{
            "name": MARKETPLACE, "source": "directory", "path": root, "installLocation": root
        }]),
        Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
    };
    put(&directory.join("marketplace"), marketplace);
    fs::copy(
        directory.join("marketplace"),
        directory.join("local-marketplace"),
    )
    .unwrap();
    fs::copy(directory.join("old"), directory.join("installed")).unwrap();
    let apply = match tool {
        Tool::Codex => r#""plugin add orka@orka-production --json""#,
        Tool::Claude => {
            r#""plugin install orka@orka-production --scope user --json"|"plugin update orka@orka-production --scope user --json""#
        }
        Tool::Pi | Tool::OpenCode | Tool::Antigravity => unreachable!(),
    };
    let script = format!(
        r#"#!/bin/sh
cd "$(/usr/bin/dirname "$0")" || exit 1
printf '%s\n' "$*" >> runs
case "$*" in
  "mcp logout orka"|"mcp logout plugin:orka:orka")
    printf '%s\n' "$*" >> sign-outs
    if [ -f fail-sign-out ]; then exit 1; fi
    printf 'Signed out\n'
    ;;
  "plugin list --json")
    if [ -f fail-unfiltered ]; then exit 2; fi
    /bin/cat installed
    ;;
  "plugin list --marketplace orka-production --json")
    if [ -f scoped ]; then /bin/cat scoped; else /bin/cat installed; fi
    ;;
  "--version")
    if [ -f version ]; then /bin/cat version; else printf '2.1.289\n'; fi
    ;;
  "plugin marketplace list --json") /bin/cat marketplace ;;
  "plugin marketplace add "*)
    printf '%s\n' "$*" >> marketplace-calls
    /bin/cp local-marketplace marketplace
    printf '{{}}\n'
    ;;
  {apply})
    printf '%s\n' "$*" >> calls
    if [ -f fail ]; then exit 2; fi
    /bin/cp new installed
    printf '{{}}\n'
    ;;
  *) exit 2 ;;
esac
"#
    );
    let path = directory.join("assistant-cli");
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    Assistant {
        tool,
        binary: Some(path),
    }
}

#[test]
fn an_endpoint_change_retries_when_the_same_version_remains_installed() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("marketplace");
    let codex = temp.path().join("codex");
    let (mut archive, version) = bundle().unwrap();
    create_marketplace(&root, &mut archive, &LOCAL).unwrap();
    let assistants = [
        cli(&codex, &root, Tool::Codex, true, &version),
        Assistant {
            tool: Tool::Claude,
            binary: None,
        },
    ];
    fs::copy(codex.join("new"), codex.join("installed")).unwrap();
    fs::write(codex.join("fail"), "").unwrap();
    let transport = Transports::advertised(&instance("cloud", None));

    let first = check_or_update(&root, &assistants, true, None, &transport).unwrap();
    assert_eq!(first.hosts[0].status, Status::Error);
    assert!(!switched(&first.hosts[0]));
    assert!(package_matches_bundle(&root, &mut archive, &transport));
    let retry_needed = check_or_update(&root, &assistants, false, None, &transport).unwrap();
    assert_eq!(retry_needed.hosts[0].status, Status::UpdateAvailable);

    fs::remove_file(codex.join("fail")).unwrap();
    let retry = check_or_update(&root, &assistants, true, None, &transport).unwrap();
    assert_eq!(retry.hosts[0].status, Status::Updated);
    assert!(switched(&retry.hosts[0]));
    assert_eq!(
        fs::read_to_string(codex.join("calls"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    let settled = check_or_update(&root, &assistants, false, None, &transport).unwrap();
    assert_eq!(settled.hosts[0].status, Status::UpToDate);

    let installed = codex.join("installed");
    let mut listing = json_file(&installed).unwrap();
    listing["installed"][0]["enabled"] = json!(false);
    put(&installed, listing);
    let other = Transports {
        codex: hosted("https://other.example.test/mcp"),
        claude: hosted("https://other.example.test/mcp"),
        opencode: Transport::Local,
        pi: Transport::Local,
        antigravity: Transport::Local,
    };
    let ignored = check_or_update(&root, &assistants, true, None, &other).unwrap();
    assert_eq!(ignored.hosts[0].status, Status::Disabled);
    assert!(package_matches_bundle(&root, &mut archive, &transport));
}

#[test]
fn only_a_move_between_transports_is_reported_as_a_switch() {
    let temp = tempfile::tempdir().unwrap();
    let (_, version) = bundle().unwrap();
    // Codex without the Orka plugin, in a home of its own.
    let without_plugin = |home: &str| {
        let root = temp.path().join(home).join("marketplace");
        let codex = temp.path().join(home).join("codex");
        let assistants = [
            cli(&codex, &root, Tool::Codex, true, &version),
            Assistant {
                tool: Tool::Claude,
                binary: None,
            },
        ];
        put(&codex.join("marketplace"), json!({"marketplaces": []}));
        put(&codex.join("installed"), json!({"installed": []}));
        (root, assistants)
    };
    let cloud = Transports::advertised(&instance("cloud", None));

    // A first install has nothing to switch from.
    let (root, assistants) = without_plugin("first");
    let installed = install_plugin(&root, &assistants[0], None, &cloud).unwrap();
    assert_eq!(installed.status, Status::Installed);
    assert!(!switched(&installed));

    // An install from before Orka recorded transports has the local connector.
    // A new address needs a new sign-in, made the same way.
    let (root, assistants) = without_plugin("earlier");
    let installed = install_plugin(&root, &assistants[0], None, &LOCAL).unwrap();
    assert_eq!(installed.status, Status::Installed);
    assert!(!assistants[0].transport_record(&root).exists());
    let moved = Transports {
        codex: hosted("https://standalone.example.test/mcp"),
        claude: hosted("https://standalone.example.test/mcp"),
        opencode: Transport::Local,
        pi: Transport::Local,
        antigravity: Transport::Local,
    };
    for (transports, moves) in [(&cloud, true), (&moved, false), (&LOCAL, true)] {
        let updated = check_or_update(&root, &assistants, true, None, transports).unwrap();
        assert_eq!(updated.hosts[0].status, Status::Updated);
        assert_eq!(
            fs::read_to_string(assistants[0].transport_record(&root)).unwrap(),
            transports.codex.key()
        );
        assert_eq!(switched(&updated.hosts[0]), moves, "{:?}", transports.codex);
    }
}

#[test]
fn a_new_address_that_waits_for_the_app_isnt_a_switch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("marketplace");
    let (codex, claude) = (temp.path().join("codex"), temp.path().join("claude"));
    let (mut archive, version) = bundle().unwrap();
    let earlier = Transports {
        codex: hosted("https://other.example.test/mcp"),
        claude: Transport::Local,
        opencode: Transport::Local,
        pi: Transport::Local,
        antigravity: Transport::Local,
    };
    create_marketplace(&root, &mut archive, &earlier).unwrap();
    let assistants = [
        cli(&codex, &root, Tool::Codex, true, &version),
        cli(&claude, &root, Tool::Claude, true, &version),
    ];
    for (assistant, home) in assistants.iter().zip([&codex, &claude]) {
        fs::copy(home.join("new"), home.join("installed")).unwrap();
        db::atomic(
            &assistant.transport_record(&root),
            earlier.of(assistant.tool).key().as_bytes(),
        )
        .unwrap();
    }
    // Codex keeps Hosted MCP at a new address. Claude Code keeps the local
    // connector, which can't find this copy of the app, so the package waits.
    let now = Transports::advertised(&instance("self-hosted", Some(json!(["codex"]))));
    let blocked = now.install_blocked(Some(Status::AppLocationRequired));
    let held = check_or_update(&root, &assistants, true, blocked, &now).unwrap();
    assert_eq!(
        statuses(&held.hosts),
        [Status::AppLocationRequired, Status::UpToDate]
    );
    assert!(!waits_to_switch(&held.hosts[0]));
    assert!(package_matches_bundle(&root, &mut archive, &earlier));
}

#[test]
fn creates_the_marketplace_and_installs_only_the_selected_host() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("local share").join("marketplace");
    let (_, version) = bundle().unwrap();
    let first = tmp.path().join("first");
    let second = tmp.path().join("second");
    let assistants = [
        cli(&first, &root, Tool::Codex, true, &version),
        cli(&second, &root, Tool::Claude, true, &version),
    ];
    put(&first.join("marketplace"), json!({"marketplaces": []}));
    put(&first.join("installed"), json!({"installed": []}));
    put(&second.join("marketplace"), json!([]));
    put(&second.join("installed"), json!([]));
    let status = check_or_update(&root, &assistants, false, None, &LOCAL).unwrap();
    assert_eq!(statuses(&status.hosts), [Status::NotInstalled; 2]);
    assert!(!root.exists());
    assert_eq!(
        install_plugin(&root, &assistants[0], None, &LOCAL)
            .unwrap()
            .status,
        Status::Installed
    );
    assert_eq!(local_source_version(&root), Some(version));
    assert!(root
        .join(PLUGIN_PATH)
        .join("skills/orka-project-context/SKILL.md")
        .is_file());
    assert!(first.join("marketplace-calls").is_file());
    assert!(!second.join("marketplace-calls").exists());
    assert!(!second.join("calls").exists());
    assert_eq!(
        install_plugin(&root, &assistants[0], None, &LOCAL)
            .unwrap()
            .status,
        Status::UpToDate
    );
    assert_eq!(
        fs::read_to_string(first.join("calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );

    fs::write(second.join("fail"), "").unwrap();
    assert_eq!(
        install_plugin(&root, &assistants[1], None, &LOCAL)
            .unwrap()
            .status,
        Status::InstallError
    );
    fs::remove_file(second.join("fail")).unwrap();
    assert_eq!(
        install_plugin(&root, &assistants[1], None, &LOCAL)
            .unwrap()
            .status,
        Status::Installed
    );
    assert_eq!(
        fs::read_to_string(second.join("marketplace-calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let calls = fs::read_to_string(second.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 2);
    assert!(calls.lines().all(|call| call.contains(" install ")));
}

#[test]
fn a_missing_cli_is_reported_apart_from_a_failing_one() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("marketplace");
    let (_, version) = bundle().unwrap();
    let failing = tmp.path().join("failing");
    let assistants = [
        Assistant {
            tool: Tool::Codex,
            binary: None,
        },
        cli(&failing, &root, Tool::Claude, true, &version),
    ];
    fs::write(failing.join("fail-unfiltered"), "").unwrap();
    let status = check_or_update(&root, &assistants, false, None, &LOCAL).unwrap();
    assert_eq!(
        statuses(&status.hosts),
        [Status::NotFound, Status::Unavailable]
    );
    assert_eq!(
        install_plugin(&root, &assistants[0], None, &LOCAL)
            .unwrap()
            .status,
        Status::NotFound
    );
}

#[test]
fn installation_leaves_external_plugins_and_marketplaces_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("marketplace");
    let (_, version) = bundle().unwrap();
    let first = tmp.path().join("first");
    let second = tmp.path().join("second");
    let assistants = [
        cli(&first, &root, Tool::Codex, true, &version),
        cli(&second, &root, Tool::Claude, true, &version),
    ];
    put(
        &first.join("installed"),
        json!({"installed": [{"pluginId": "orka@another-marketplace"}]}),
    );
    put(&first.join("scoped"), json!({"installed": []}));
    put(&first.join("marketplace"), json!({"marketplaces": []}));
    put(&second.join("installed"), json!([]));
    put(
        &second.join("marketplace"),
        json!([{"name": MARKETPLACE, "source": "github"}]),
    );
    assert_eq!(
        install_plugin(&root, &assistants[0], None, &LOCAL)
            .unwrap()
            .status,
        Status::ManagedElsewhere
    );
    assert_eq!(
        install_plugin(&root, &assistants[1], None, &LOCAL)
            .unwrap()
            .status,
        Status::MarketplaceConflict
    );
    assert!(!root.exists());
    for host in [first, second] {
        assert!(!host.join("marketplace-calls").exists());
        assert!(!host.join("calls").exists());
    }
}

#[test]
fn ineligible_install_does_not_write_the_local_marketplace() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("marketplace");
    let (_, version) = bundle().unwrap();
    let host = tmp.path().join("host");
    let assistant = cli(&host, &root, Tool::Claude, true, &version);
    put(&host.join("marketplace"), json!([]));
    put(&host.join("installed"), json!([]));
    for blocked in [Status::AppLocationRequired, Status::DefaultProfileRequired] {
        assert_eq!(
            install_plugin(&root, &assistant, Some(blocked), &LOCAL)
                .unwrap()
                .status,
            blocked,
        );
    }
    fs::write(host.join("version"), "2.1.288 (local build)").unwrap();
    assert_eq!(
        install_plugin(&root, &assistant, None, &LOCAL)
            .unwrap()
            .status,
        Status::HostUpdateRequired,
    );
    assert!(!root.exists());
    assert!(!host.join("marketplace-calls").exists());
    assert!(!host.join("calls").exists());
}

#[test]
fn installation_requires_an_explicit_update_for_an_older_or_incomplete_package() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("marketplace");
    let (_, version) = bundle().unwrap();
    fixture(&root, "0.3.0");
    let first = tmp.path().join("first");
    let second = tmp.path().join("second");
    let assistants = [
        cli(&first, &root, Tool::Codex, true, &version),
        cli(&second, &root, Tool::Claude, true, &version),
    ];
    put(&first.join("installed"), json!({"installed": []}));
    assert_eq!(
        install_plugin(&root, &assistants[0], None, &LOCAL)
            .unwrap()
            .status,
        Status::PackageUpdateRequired,
    );
    assert_eq!(local_source_version(&root), Some(Version::new(0, 3, 0)));
    assert!(!first.join("calls").exists());
    assert!(!second.join("calls").exists());

    let report = check_or_update(&root, &assistants, true, None, &LOCAL).unwrap();
    assert_eq!(
        statuses(&report.hosts),
        [Status::NotInstalled, Status::Updated]
    );
    assert_eq!(local_source_version(&root), Some(version));
    let skill = root
        .join(PLUGIN_PATH)
        .join("skills/orka-project-context/SKILL.md");
    fs::remove_file(&skill).unwrap();
    assert_eq!(
        install_plugin(&root, &assistants[0], None, &LOCAL)
            .unwrap()
            .status,
        Status::PackageUpdateRequired,
    );
    assert!(!first.join("calls").exists());
    let report = check_or_update(&root, &assistants, true, None, &LOCAL).unwrap();
    assert_eq!(
        statuses(&report.hosts),
        [Status::NotInstalled, Status::UpToDate]
    );
    assert!(skill.is_file());
    assert_eq!(
        install_plugin(&root, &assistants[0], None, &LOCAL)
            .unwrap()
            .status,
        Status::Installed,
    );
    assert_eq!(
        fs::read_to_string(second.join("calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn applies_complete_package_and_retries_only_the_failed_host() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("marketplace");
    fixture(&root, "0.3.0");
    let original_catalog = fs::read(root.join(CATALOGS[0])).unwrap();
    let (_, version) = bundle().unwrap();
    let codex = tmp.path().join("codex");
    let claude = tmp.path().join("claude");
    let assistants = [
        cli(&codex, &root, Tool::Codex, true, &version),
        cli(&claude, &root, Tool::Claude, false, &version),
    ];
    fs::write(codex.join("fail-unfiltered"), "").unwrap();
    fs::write(claude.join("fail"), "").unwrap();
    let status = check_or_update(&root, &assistants, false, None, &LOCAL).unwrap();
    assert_eq!(statuses(&status.hosts), [Status::UpdateAvailable; 2]);
    assert!(!codex.join("calls").exists());
    assert!(!claude.join("calls").exists());

    let result = check_or_update(&root, &assistants, true, None, &LOCAL).unwrap();
    assert_eq!(statuses(&result.hosts), [Status::Updated, Status::Error]);
    // A newer plugin alone doesn't change how Codex connects.
    assert!(!switched(&result.hosts[0]));
    let source = root.join(PLUGIN_PATH);
    for manifest in [CODEX_MANIFEST, CLAUDE_MANIFEST] {
        assert_eq!(
            plugin_version(&json_file(&source.join(manifest)).unwrap()),
            Some(version.clone())
        );
    }
    assert!(source
        .join("skills/orka-project-context/SKILL.md")
        .is_file());
    assert!(!source.join("obsolete.txt").exists());
    assert_eq!(fs::read(root.join(CATALOGS[0])).unwrap(), original_catalog);
    // The new package uses the bundled resolver and still counts as standard.
    assert_eq!(local_source_version(&root), Some(version.clone()));
    let resolver = fs::metadata(source.join("libexec/orka-mcp")).unwrap();
    assert_eq!(resolver.permissions().mode() & 0o111, 0o111);

    fs::remove_file(claude.join("fail")).unwrap();
    let retry = check_or_update(&root, &assistants, true, None, &LOCAL).unwrap();
    assert_eq!(statuses(&retry.hosts), [Status::UpToDate, Status::Updated]);
    assert_eq!(
        fs::read_to_string(codex.join("calls"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(
        fs::read_to_string(claude.join("calls"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[test]
fn skips_disabled_codex_and_custom_claude_marketplace() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("marketplace");
    fixture(&root, "0.3.0");
    let (_, version) = bundle().unwrap();
    let codex = tmp.path().join("codex");
    let claude = tmp.path().join("claude");
    let assistants = [
        cli(&codex, &root, Tool::Codex, false, &version),
        cli(&claude, &root, Tool::Claude, true, &version),
    ];
    put(
        &claude.join("marketplace"),
        json!([{"name": MARKETPLACE, "source": "github", "path": root}]),
    );
    let result = check_or_update(&root, &assistants, true, None, &LOCAL).unwrap();
    assert_eq!(
        statuses(&result.hosts),
        [Status::Disabled, Status::ManagedElsewhere]
    );
    assert!(!codex.join("calls").exists());
    assert!(!claude.join("calls").exists());
    assert!(root.join(PLUGIN_PATH).join("obsolete.txt").is_file());
}

#[test]
fn refuses_newer_symlinked_or_overridden_plugin_sources() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("marketplace");
    let (_, version) = bundle().unwrap();
    fixture(&root, "42.0.0");
    let codex = temp.path().join("codex");
    let claude = temp.path().join("claude");
    let assistants = [
        cli(&codex, &root, Tool::Codex, true, &version),
        cli(&claude, &root, Tool::Claude, true, &version),
    ];
    fs::copy(codex.join("new"), codex.join("installed")).unwrap();
    let result = check_or_update(&root, &assistants, true, None, &LOCAL).unwrap();
    assert_eq!(
        statuses(&result.hosts),
        [Status::UpToDate, Status::ManagedElsewhere]
    );
    assert!(!codex.join("calls").exists());
    assert!(!claude.join("calls").exists());
    assert_eq!(local_source_version(&root), Some(Version::new(42, 0, 0)));

    fixture(&root, "0.3.0");
    assert_eq!(local_source_version(&root), Some(Version::new(0, 3, 0)));
    let source = root.join(PLUGIN_PATH);
    let external = temp.path().join("elsewhere");
    fs::rename(&source, &external).unwrap();
    symlink(&external, &source).unwrap();
    assert!(local_source_version(&root).is_none());
    fs::remove_file(&source).unwrap();
    fs::rename(&external, source).unwrap();

    put(
        &root.join(CATALOGS[0]),
        json!({
            "name": MARKETPLACE,
            "plugins": [{"name": "orka", "source": "./plugins/orka", "mcpServers": {}}]
        }),
    );
    assert!(local_source_version(&root).is_none());
}

#[test]
fn recognizes_only_standard_resolver_configs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("marketplace");
    fixture(&root, "0.3.4");
    let source = root.join(PLUGIN_PATH);
    let server = |command: &str, args: Value| json!({"mcpServers": {"orka": {"command": command, "args": args}}});
    let mut codex_mcp = server("./libexec/orka-mcp", json!(["--orka-plugin"]));
    codex_mcp["mcpServers"]["orka"]["cwd"] = json!(".");
    // Without forwarded env vars the Codex config is not the standard one.
    put(&source.join(CODEX_MCP), codex_mcp.clone());
    put(
        &source.join(CODEX_MANIFEST),
        json!({"name": "orka", "version": "0.3.4", "mcpServers": CODEX_MCP}),
    );
    put(
        &source.join(".mcp.json"),
        server(CLAUDE_BRIDGE, json!(["--orka-plugin"])),
    );
    assert!(local_source_version(&root).is_none());
    codex_mcp["mcpServers"]["orka"]["env_vars"] = json!(["ORKA_PLUGIN_BIN", "ORKA_PROFILE"]);
    put(
        &source.join(".mcp.json"),
        server(CLAUDE_BRIDGE, json!(["--orka-plugin"])),
    );
    put(&source.join(CODEX_MCP), codex_mcp.clone());
    // Legacy manifests point Codex at .mcp.json; the new resolver needs its own file.
    put(
        &source.join(CODEX_MANIFEST),
        json!({"name": "orka", "version": "0.3.4", "mcpServers": "./.mcp.json"}),
    );
    assert!(local_source_version(&root).is_none());
    put(
        &source.join(CODEX_MANIFEST),
        json!({"name": "orka", "version": "0.3.4", "mcpServers": CODEX_MCP}),
    );
    assert_eq!(local_source_version(&root), Some(Version::new(0, 3, 4)));

    let profile = json!(["--orka-plugin", "--profile", "demo"]);
    put(
        &source.join(".mcp.json"),
        server(CLAUDE_BRIDGE, profile.clone()),
    );
    assert!(local_source_version(&root).is_none());
    put(
        &source.join(".mcp.json"),
        server(CLAUDE_BRIDGE, json!(["--orka-plugin"])),
    );
    codex_mcp["mcpServers"]["orka"]["args"] = profile;
    put(&source.join(CODEX_MCP), codex_mcp);
    assert!(local_source_version(&root).is_none());
    put(
        &source.join(".mcp.json"),
        server(
            "/tmp/Orka.app/Contents/MacOS/orka-desktop",
            json!(["--orka-plugin"]),
        ),
    );
    assert!(local_source_version(&root).is_none());
}

#[test]
fn records_bridge_path_per_profile_without_following_symlinks() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let state = home.join("Library/Application Support/com.orka.v1");
    let app = Path::new("/Somewhere Else/Orka.app/Contents/MacOS/portable-workspace-mac");
    write_bridge(home, "default", app).unwrap();
    let record = state.join("plugin-bridge");
    assert_eq!(
        fs::read_to_string(&record).unwrap(),
        format!("{}\n", app.display())
    );
    assert_eq!(
        fs::metadata(&record).unwrap().permissions().mode() & 0o777,
        0o600
    );
    write_bridge(home, "demo", app).unwrap();
    assert!(state.join("profiles/demo/plugin-bridge").is_file());
    assert!(!home.join("orka").exists());

    for bad in ["relative/portable-workspace-mac", "/tmp/Orka\n/bin"] {
        assert!(write_bridge(home, "default", Path::new(bad)).is_err());
    }
    assert_eq!(
        fs::read_to_string(&record).unwrap(),
        format!("{}\n", app.display())
    );

    // A symlinked target is replaced, never written through.
    let outside = home.join("outside");
    fs::write(&outside, "keep").unwrap();
    fs::remove_file(&record).unwrap();
    symlink(&outside, &record).unwrap();
    write_bridge(home, "default", app).unwrap();
    assert!(fs::symlink_metadata(&record).unwrap().is_file());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");

    // A symlinked profile directory is refused.
    let elsewhere = home.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, state.join("profiles/linked")).unwrap();
    assert!(write_bridge(home, "linked", app).is_err());
    assert!(!elsewhere.join("plugin-bridge").exists());
}

#[test]
fn resolver_package_preserves_the_install_location_gate_for_unbundled_binaries() {
    assert_eq!(
        packaged_install_blocked(),
        Some(Status::AppLocationRequired)
    );
}

#[test]
fn records_only_packaged_app_bridges() {
    for path in [
        "/Applications/Orka.app/Contents/MacOS/portable-workspace-mac",
        "/Users/me/Applications/Orka.app/Contents/MacOS/portable-workspace-mac",
        "/Users/me/Tools/Orka Beta.app/Contents/MacOS/orka-desktop",
        "/Users/me/Previous/Orka.app/Contents/MacOS/portable-workspace-mac",
    ] {
        assert!(recordable_bridge(Path::new(path)), "{path}");
    }
    for path in [
        "Orka.app/Contents/MacOS/portable-workspace-mac",
        "/Users/me/orka/apps/mac/src-tauri/target/debug/portable-workspace-mac",
        "/Applications/Orka.app/Contents/MacOS/other",
        "/Applications/Orka.app/Contents/Resources/portable-workspace-mac",
        "/Volumes/Orka/Orka.app/Contents/MacOS/portable-workspace-mac",
        "/private/var/folders/x/T/AppTranslocation/ABC/d/Orka.app/Contents/MacOS/portable-workspace-mac",
        "/Users/me/Library/Application Support/com.orka.updates/x/Orka.app/Contents/MacOS/portable-workspace-mac",
        "/Users/me/Library/Application Support/com.orka.updates/x/Previous/Orka.app/Contents/MacOS/portable-workspace-mac",
        "/Applications/../tmp/Orka.app/Contents/MacOS/portable-workspace-mac",
        "/Applications/.app/Contents/MacOS/portable-workspace-mac",
    ] {
        assert!(!recordable_bridge(Path::new(path)), "{path}");
    }
}

/// The sign-outs a fake CLI made by `cli` ran.
fn sign_outs(directory: &Path) -> Vec<String> {
    fs::read_to_string(directory.join("sign-outs"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_change_of_account_signs_each_plugin_out_with_its_assistants_command() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("marketplace");
    fs::create_dir_all(&root).unwrap();
    let (_, version) = bundle().unwrap();
    let cloud = Transports::advertised(&instance("cloud", None));
    for (tool, server) in [(Tool::Codex, "orka"), (Tool::Claude, "plugin:orka:orka")] {
        let directory = temp.path().join(format!("{tool:?}"));
        let assistant = cli(&directory, &root, tool, true, &version);
        fs::write(assistant.transport_record(&root), cloud.of(tool).key()).unwrap();
        assert_eq!(assistant.sign_out_of_orka(&root), SignOut::Done);
        assert_eq!(sign_outs(&directory), [format!("mcp logout {server}")]);

        // The assistant refuses, so the person signs it out.
        fs::write(directory.join("fail-sign-out"), "").unwrap();
        assert_eq!(assistant.sign_out_of_orka(&root), SignOut::Left);
    }
}

#[test]
fn only_a_plugin_turned_on_with_hosted_mcp_is_signed_out() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("marketplace");
    fs::create_dir_all(&root).unwrap();
    let (_, version) = bundle().unwrap();
    let cloud = Transports::advertised(&instance("cloud", None));
    for tool in [Tool::Codex, Tool::Claude] {
        let directory = temp.path().join(format!("{tool:?}"));
        let assistant = cli(&directory, &root, tool, true, &version);
        let record = assistant.transport_record(&root);

        // The local connector, from before Orka recorded one or recorded,
        // holds no sign-in, so the CLI doesn't even run.
        assert_eq!(assistant.sign_out_of_orka(&root), SignOut::Nothing);
        fs::write(&record, Transport::Local.key()).unwrap();
        assert_eq!(assistant.sign_out_of_orka(&root), SignOut::Nothing);
        assert!(!directory.join("runs").exists());

        // Hosted MCP, but the plugin is turned off, or isn't there.
        fs::write(&record, cloud.of(tool).key()).unwrap();
        let off = cli(&directory, &root, tool, false, &version);
        assert_eq!(off.sign_out_of_orka(&root), SignOut::Nothing);
        let none = match tool {
            Tool::Codex => json!({"installed": []}),
            _ => json!([]),
        };
        put(&directory.join("installed"), none);
        assert_eq!(assistant.sign_out_of_orka(&root), SignOut::Nothing);
        // Nor without its CLI.
        let missing = Assistant { tool, binary: None };
        assert_eq!(missing.sign_out_of_orka(&root), SignOut::Nothing);
        assert!(sign_outs(&directory).is_empty());

        // A move that didn't finish may have left Hosted MCP in place.
        let on = cli(&directory, &root, tool, true, &version);
        fs::write(&record, "pending").unwrap();
        assert_eq!(on.sign_out_of_orka(&root), SignOut::Done);
        assert_eq!(sign_outs(&directory).len(), 1);

        // A list that doesn't say whether the plugin is on leaves it to the
        // sign-out.
        let installed = directory.join("installed");
        let mut list: Value = serde_json::from_slice(&fs::read(&installed).unwrap()).unwrap();
        let entries = match tool {
            Tool::Codex => &mut list["installed"],
            _ => &mut list,
        };
        entries[0].as_object_mut().unwrap().remove("enabled");
        put(&installed, list);
        assert_eq!(on.sign_out_of_orka(&root), SignOut::Done);
        assert_eq!(sign_outs(&directory).len(), 2);
    }
}

#[test]
fn a_list_that_fails_leaves_it_to_the_sign_out_itself() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("marketplace");
    fs::create_dir_all(&root).unwrap();
    let (_, version) = bundle().unwrap();
    let claude = temp.path().join("claude");
    let assistant = cli(&claude, &root, Tool::Claude, true, &version);
    let cloud = Transports::advertised(&instance("cloud", None));
    fs::write(assistant.transport_record(&root), cloud.claude.key()).unwrap();
    fs::write(claude.join("fail-unfiltered"), "").unwrap();
    assert_eq!(assistant.sign_out_of_orka(&root), SignOut::Done);
    fs::write(claude.join("fail-sign-out"), "").unwrap();
    assert_eq!(assistant.sign_out_of_orka(&root), SignOut::Left);
}

#[test]
fn an_assistant_whose_setup_orka_cant_read_is_left_to_the_person() {
    fn unreadable(_: Transport) -> Result<pi::Pi> {
        Err("Thencee couldn’t find its own app. Reopen Thencee and try again.".into())
    }
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().to_path_buf();
    let sidecar = folder.join(<pi::Pi as global::Assistant>::SIDECAR);
    let mut set_up =
        json!({"command": "/Applications/Thencee.app", "profile": "default", "version": "0.3.3"});
    // Not set up, or set up with the local connector, it holds no sign-in.
    assert_eq!(
        sign_out_global(Ok(folder.clone()), unreadable),
        SignOut::Nothing
    );
    put(&sidecar, set_up.clone());
    assert_eq!(
        sign_out_global(Ok(folder.clone()), unreadable),
        SignOut::Nothing
    );
    // Set up with Hosted MCP, it may still be signed in.
    set_up["url"] = json!(HOSTED);
    put(&sidecar, set_up);
    assert_eq!(sign_out_global(Ok(folder), unreadable), SignOut::Left);
}

/// Puts an executable where Orka looks for the assistant's CLI before
/// anywhere else, so that no test reaches a real assistant.
fn found_first(name: &str, script: &str) {
    let bin = db::home().unwrap().join(".local/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join(name), script).unwrap();
    fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o700)).unwrap();
}

/// Codex, Claude Code, Pi and Antigravity in the test home, each with Orka's
/// Hosted MCP server at `url`, and fake CLIs that record their calls.
/// OpenCode isn't installed.
fn hosted_everywhere(url: &str) -> PathBuf {
    let home = db::home().unwrap();
    let root = marketplace_root().unwrap();
    let (_, version) = bundle().unwrap();
    let transports = Transports {
        codex: hosted(url),
        claude: hosted(url),
        opencode: Transport::Local,
        pi: hosted(url),
        antigravity: hosted(url),
    };
    for (tool, name, plugins, marketplaces) in [
        (
            Tool::Codex,
            "codex",
            json!({"installed": []}),
            json!({"marketplaces": []}),
        ),
        (Tool::Claude, "claude", json!([]), json!([])),
    ] {
        let directory = home.join(name);
        let assistant = cli(&directory, &root, tool, true, &version);
        // Orka installs its plugin, as Install in Settings does.
        put(&directory.join("installed"), plugins);
        put(&directory.join("marketplace"), marketplaces);
        let installed = install_plugin(&root, &assistant, None, &transports).unwrap();
        assert_eq!(installed.status, Status::Installed);
        let fake = assistant.binary.unwrap();
        found_first(
            name,
            &format!("#!/bin/sh\nexec '{}' \"$@\"\n", fake.display()),
        );
    }
    // Pi 1.10, whose `mcp` commands change its `mcp.json` as Pi's do.
    found_first(
        "pi",
        &format!(
            r#"#!/usr/bin/env python3
import json, os, sys
arguments = sys.argv[1:]
with open({calls:?}, "a") as calls:
    calls.write(" ".join(arguments) + "\n")
if arguments == ["--version"]:
    sys.exit(print("1.10.0"))
if arguments == ["mcp", "logout", "orka"]:
    failures = os.path.join(os.path.dirname({calls:?}), "pi-sign-out-failures")
    left = int(open(failures).read()) if os.path.exists(failures) else 0
    if left:
        open(failures, "w").write(str(left - 1))
    sys.exit(1 if left else 0)
folder = os.environ["PI_CODING_AGENT_DIR"]
path = os.path.join(folder, "mcp.json")
config = json.load(open(path)) if os.path.exists(path) else {{}}
servers = config.setdefault("mcpServers", {{}})
if arguments[:6] == ["mcp", "add", "orka", "--exposure", "direct", "--url"]:
    servers["orka"] = {{"url": arguments[6], "exposure": "direct"}}
elif arguments[:6] == ["mcp", "add", "orka", "--exposure", "direct", "--"]:
    servers["orka"] = {{"command": arguments[6], "args": arguments[7:], "exposure": "direct"}}
elif arguments == ["mcp", "remove", "orka"] and "orka" in servers:
    del servers["orka"]
else:
    sys.exit(2)
os.makedirs(folder, exist_ok=True)
json.dump(config, open(path, "w"))
"#,
            calls = home.join("pi-calls").display().to_string()
        ),
    );
    found_first(
        "agy",
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nexit 2\n",
            home.join("agy-calls").display()
        ),
    );
    let pi = pi::Pi::current(hosted(url)).unwrap().install(None);
    assert_eq!(pi.status, Status::Installed, "{:?}", pi.message);
    let antigravity = antigravity::Antigravity::current(hosted(url))
        .unwrap()
        .install(None);
    assert_eq!(antigravity.status, Status::Installed);
    home
}

/// Each call `hosted_everywhere`'s fake Codex or Claude Code CLI ran.
fn runs(home: &Path, name: &str) -> Vec<String> {
    fs::read_to_string(home.join(name).join("runs"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Each sign-out the assistants' CLIs ran, as `<CLI>: <arguments>`.
fn signed_out(home: &Path) -> Vec<String> {
    let mut runs = Vec::new();
    for (name, calls) in [
        ("codex", "codex/sign-outs"),
        ("claude", "claude/sign-outs"),
        ("pi", "pi-calls"),
    ] {
        for call in fs::read_to_string(home.join(calls))
            .unwrap_or_default()
            .lines()
        {
            if call.starts_with("mcp logout") {
                runs.push(format!("{name}: {call}"));
            }
        }
    }
    runs
}

fn signed_in_as(account: &str, origin: &str) {
    let db = db::open().unwrap();
    db::set(
        &db,
        "config",
        &json!({"apiUrl": origin, "mode": "self-hosted", "syncMinutes": 15}),
    )
    .unwrap();
    crate::auth::test_session(&json!({
        "user": {"id": account},
        "access_token": "fixture-access",
        "refresh_token": "fixture-refresh",
    }))
    .unwrap();
}

/// A self-hosted service that offers password sign-in, and Hosted MCP at
/// `hosted` to the `local_assistants` it names. Each password sign-in signs
/// in as the next of `accounts`.
async fn fixture_service(
    listener: tokio::net::TcpListener,
    hosted: String,
    local_assistants: Value,
    accounts: Vec<String>,
) {
    let mut accounts = accounts.into_iter();
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = tokio::io::BufReader::new(socket);
        let (route, _) = crate::test_http::read_request(&mut socket).await;
        let response = match route.as_str() {
            "GET /v2/instance" => json!({
                "version": 1, "mode": "self-hosted",
                "auth": {"password": true, "github": false, "emailCode": false},
                "hostedMcp": 1,
                "hostedMcpServer": {"url": hosted, "localAssistants": local_assistants},
            }),
            "POST /auth/token?grant_type=password" => json!({
                "user": {"id": accounts.next().unwrap()},
                "access_token": "fixture-access",
                "refresh_token": "fixture-refresh",
            }),
            _ => {
                crate::test_http::respond(socket, 404, &json!({})).await;
                continue;
            }
        };
        crate::test_http::respond(socket, 200, &response).await;
    }
}

const SERVICE: &str = "https://orka.example.test";

fn new_account() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// What the app's attention check finds, on whichever screen it lands.
fn attention() -> Value {
    crate::plugin_connection::plugin_connection_attention(false, None).unwrap()
}

#[tokio::test]
async fn signing_out_of_orka_signs_each_assistant_out() {
    let _fixture = crate::tests::Fixture::new();
    crate::test_support::install_memory_keychain();
    let home = hosted_everywhere(HOSTED);
    signed_in_as(&new_account(), SERVICE);
    crate::commands::sign_out(None).await.unwrap();
    let all = [
        "codex: mcp logout orka",
        "claude: mcp logout plugin:orka:orka",
        "pi: mcp logout orka",
    ];
    assert_eq!(signed_out(&home), all);
    // Antigravity signs out of a server only in its own /mcp panel, so
    // Settings asks the person to.
    assert!(!home.join("agy-calls").exists());
    assert_eq!(pending_sign_outs(), [Tool::Antigravity]);
    let status = serde_json::to_value(plugin_updates(false, None).unwrap()).unwrap();
    assert_eq!(status["signOuts"], json!(["antigravity"]));
    assert_eq!(attention()["signOuts"]["hosts"], json!(["antigravity"]));

    // Signed out already, signing out again signs nothing out.
    crate::commands::sign_out(None).await.unwrap();
    assert_eq!(signed_out(&home), all);
    assert_eq!(pending_sign_outs(), [Tool::Antigravity]);

    dismiss_assistant_sign_out(Tool::Antigravity).await.unwrap();
    assert!(pending_sign_outs().is_empty());
    assert!(!sign_outs_path().unwrap().exists());
    let status = serde_json::to_value(plugin_updates(false, None).unwrap()).unwrap();
    assert!(status.get("signOuts").is_none());
}

#[tokio::test]
async fn a_change_that_leaves_assistants_to_the_person_is_noticed_once() {
    let _fixture = crate::tests::Fixture::new();
    let shown = |notice: &Value| {
        let id = notice["signOuts"]["id"].as_str().unwrap().to_owned();
        assert!(
            crate::plugin_connection::plugin_connection_attention(false, Some(id))
                .unwrap()
                .is_null()
        );
    };
    // A change that signs out each assistant it reaches leaves nothing to say.
    record_sign_outs(&[(Tool::Codex, SignOut::Done), (Tool::Pi, SignOut::Nothing)]).unwrap();
    assert!(attention().is_null());

    // One that leaves assistants to the person names them until a notice
    // has shown them.
    record_sign_outs(&[
        (Tool::Codex, SignOut::Done),
        (Tool::Antigravity, SignOut::Left),
        (Tool::Claude, SignOut::Left),
    ])
    .unwrap();
    let notice = attention();
    assert_eq!(
        notice["signOuts"]["hosts"],
        json!(["claude", "antigravity"])
    );
    assert_eq!(attention(), notice);
    shown(&notice);
    // It doesn't show again, though Settings lists them until the person is
    // done.
    assert!(attention().is_null());
    assert_eq!(pending_sign_outs(), [Tool::Claude, Tool::Antigravity]);
    dismiss_assistant_sign_out(Tool::Claude).await.unwrap();
    assert!(attention().is_null());

    // A later change that leaves one again is noticed again, and the report
    // of the earlier notice doesn't hide it.
    record_sign_outs(&[(Tool::Antigravity, SignOut::Left)]).unwrap();
    let later = attention();
    assert_eq!(later["signOuts"]["hosts"], json!(["antigravity"]));
    assert_ne!(later["signOuts"]["id"], notice["signOuts"]["id"]);
    shown(&notice);
    assert_eq!(attention(), later);

    // Once the person is done with each one, there's nothing to notice.
    dismiss_assistant_sign_out(Tool::Antigravity).await.unwrap();
    assert!(attention().is_null());
}

#[tokio::test]
async fn an_assistant_without_orkas_hosted_mcp_server_has_nothing_to_sign_out() {
    let _fixture = crate::tests::Fixture::new();
    crate::test_support::install_memory_keychain();
    let home = hosted_everywhere(HOSTED);
    // Codex and Claude Code with the local connector, Pi's and Antigravity's
    // setups removed. OpenCode was never set up.
    let root = marketplace_root().unwrap();
    for record in [".codex-transport", ".claude-transport"] {
        fs::write(root.join(record), Transport::Local.key()).unwrap();
    }
    pi::Pi::current(Transport::Local).unwrap().remove().unwrap();
    antigravity::Antigravity::current(Transport::Local)
        .unwrap()
        .remove()
        .unwrap();
    let before = [runs(&home, "codex"), runs(&home, "claude")];
    signed_in_as(&new_account(), SERVICE);
    crate::commands::sign_out(None).await.unwrap();
    assert!(signed_out(&home).is_empty());
    assert_eq!([runs(&home, "codex"), runs(&home, "claude")], before);
    assert!(pending_sign_outs().is_empty());
    assert!(!sign_outs_path().unwrap().exists());
}

#[tokio::test]
async fn signing_in_as_another_account_signs_each_assistant_out() {
    let _fixture = crate::tests::Fixture::new();
    crate::test_support::install_memory_keychain();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (maya, sam) = (new_account(), new_account());
    let service = tokio::spawn(fixture_service(
        listener,
        format!("{origin}/mcp/hosted"),
        json!(["codex", "claude_code", "pi", "antigravity"]),
        vec![maya.clone(), sam.clone(), maya.clone()],
    ));
    let home = hosted_everywhere(HOSTED);
    // Maya signed in before Orka remembered whom the assistants act for.
    signed_in_as(&maya, &origin);
    let sign_in = |email: &str| crate::commands::sign_in(email.into(), "fixture-password".into());
    // Sign in in the sync panel, after the service ended the session.
    let sign_in_again = || crate::commands::sign_out(Some(true));

    // Maya's session lapsed, and she signs in again.
    sign_in_again().await.unwrap();
    assert_eq!(db::CacheScope::current().unwrap().account(), None);
    assert_eq!(
        sign_in("maya@example.test").await.unwrap()["signedIn"],
        true
    );
    assert!(signed_out(&home).is_empty());
    assert!(pending_sign_outs().is_empty());

    // It lapses again, and Sam signs in on the same Mac.
    sign_in_again().await.unwrap();
    assert!(signed_out(&home).is_empty());
    assert_eq!(sign_in("sam@example.test").await.unwrap()["signedIn"], true);
    assert_eq!(
        db::CacheScope::current().unwrap().account(),
        Some(sam.as_str())
    );
    assert_eq!(signed_out(&home).len(), 3);
    assert_eq!(pending_sign_outs(), [Tool::Antigravity]);
    assert_eq!(attention()["signOuts"]["hosts"], json!(["antigravity"]));

    // After signing out, which signs them out, the next sign-in doesn't.
    crate::commands::sign_out(None).await.unwrap();
    assert_eq!(signed_out(&home).len(), 6);
    assert_eq!(
        sign_in("maya@example.test").await.unwrap()["signedIn"],
        true
    );
    assert_eq!(signed_out(&home).len(), 6);
    service.abort();
}

#[tokio::test]
async fn switching_service_signs_each_assistant_out() {
    let _fixture = crate::tests::Fixture::new();
    crate::test_support::install_memory_keychain();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let service = tokio::spawn(fixture_service(
        listener,
        format!("{origin}/mcp/hosted"),
        json!(["codex", "claude_code", "pi", "antigravity"]),
        Vec::new(),
    ));
    let home = hosted_everywhere(HOSTED);
    signed_in_as(&new_account(), SERVICE);
    crate::commands::switch_service(json!({"apiUrl": origin, "syncMinutes": 15}))
        .await
        .unwrap();
    assert_eq!(db::CacheScope::current().unwrap().origin(), origin);
    assert_eq!(db::CacheScope::current().unwrap().account(), None);
    // Codex and Claude Code sign out, move to the new service's Hosted MCP
    // server and sign out again. Pi's and Antigravity's setups also run this
    // app, which Orka can't set up from a test build, so they wait for Update
    // in Settings, and sign out where they are.
    let root = marketplace_root().unwrap();
    let moved = hosted(&format!("{origin}/mcp/hosted")).key();
    for (name, record, add, logout) in [
        (
            "codex",
            ".codex-transport",
            "plugin add orka@orka-production --json",
            "mcp logout orka",
        ),
        (
            "claude",
            ".claude-transport",
            "plugin update orka@orka-production --scope user --json",
            "mcp logout plugin:orka:orka",
        ),
    ] {
        assert_eq!(fs::read_to_string(root.join(record)).unwrap(), moved);
        let runs = runs(&home, name);
        let added = runs.iter().rposition(|run| run == add).unwrap();
        assert!(runs[..added].iter().any(|run| run == logout), "{runs:?}");
        assert_eq!(runs[added + 1..].last().unwrap(), logout, "{runs:?}");
    }
    assert_eq!(signed_out(&home).len(), 6);
    assert_eq!(pending_sign_outs(), [Tool::Antigravity]);
    assert_eq!(attention()["signOuts"]["hosts"], json!(["antigravity"]));
    service.abort();
}

#[tokio::test]
async fn choosing_another_service_while_signed_out_moves_the_assistants() {
    let _fixture = crate::tests::Fixture::new();
    crate::test_support::install_memory_keychain();
    let mut services = Vec::new();
    let mut origins = Vec::new();
    for hosted_at in [None, Some("/mcp/hosted")] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let url = hosted_at.map_or(HOSTED.to_owned(), |path| format!("{origin}{path}"));
        services.push(tokio::spawn(fixture_service(
            listener,
            url,
            json!(["codex", "claude_code", "pi", "antigravity"]),
            Vec::new(),
        )));
        origins.push(origin);
    }
    let home = hosted_everywhere(HOSTED);
    signed_in_as(&new_account(), SERVICE);
    crate::commands::sign_out(None).await.unwrap();
    assert_eq!(signed_out(&home).len(), 3);
    dismiss_assistant_sign_out(Tool::Antigravity).await.unwrap();
    // Signing out returns to the fixture's own database, which it signed in.
    db::set(&db::open().unwrap(), "user", &Value::Null).unwrap();
    let configure =
        |origin: &str| crate::commands::configure(json!({"apiUrl": origin, "syncMinutes": 15}));

    // A service whose Hosted MCP server the assistants already reach moves
    // none of them, and with nobody signed in, none signs out.
    configure(&origins[0]).await.unwrap();
    assert_eq!(signed_out(&home).len(), 3);
    assert!(pending_sign_outs().is_empty());

    // Another moves Codex and Claude Code, and each assistant it moves
    // signs out, before and after the move.
    configure(&origins[1]).await.unwrap();
    let moved = hosted(&format!("{}/mcp/hosted", origins[1])).key();
    let root = marketplace_root().unwrap();
    for record in [".codex-transport", ".claude-transport"] {
        assert_eq!(fs::read_to_string(root.join(record)).unwrap(), moved);
    }
    assert_eq!(signed_out(&home).len(), 3 + 6);
    assert_eq!(pending_sign_outs(), [Tool::Antigravity]);
    assert_eq!(attention()["signOuts"]["hosts"], json!(["antigravity"]));

    // Saving the same service again changes nothing.
    configure(&origins[1]).await.unwrap();
    assert_eq!(signed_out(&home).len(), 3 + 6);
    for service in services {
        service.abort();
    }
}

#[test]
fn a_new_service_moves_only_the_assistants_whose_connector_it_changes() {
    const OTHER: &str = "https://other.example.test/mcp";
    let _fixture = crate::tests::Fixture::new();
    let home = hosted_everywhere(HOSTED);
    // Pi is on another service's Hosted MCP server.
    let pi = pi::Pi::current(hosted(OTHER)).unwrap();
    assert_eq!(pi.check_or_update(true, None).status, Status::Updated);
    let pi_calls = || fs::read_to_string(home.join("pi-calls")).unwrap();
    let before = pi_calls();
    let ran = [runs(&home, "codex"), runs(&home, "claude")];

    // The service keeps Codex and Claude Code where they are, moves Pi to
    // its Hosted MCP server and Antigravity to the local connector.
    let next = Transports::advertised(&json!({
        "mode": "self-hosted", "hostedMcp": 1,
        "hostedMcpServer": {"url": HOSTED, "localAssistants": ["codex", "claude_code", "pi"]},
    }));
    // Pi signs out of the service left, and Orka checks its version first.
    // That this fails asks nothing of the person: once Pi has moved, `pi mcp
    // logout orka` reaches only its new connector.
    let failures = home.join("pi-sign-out-failures");
    fs::write(&failures, "1").unwrap();
    let moved = move_each(&next, None);
    assert_eq!(moved.moving, [Tool::Pi, Tool::Antigravity]);
    assert_eq!([runs(&home, "codex"), runs(&home, "claude")], ran);
    assert_eq!(
        pi_calls()[before.len()..],
        format!("--version\nmcp logout orka\n--version\nmcp add orka --exposure direct --url {HOSTED}\n")
    );
    let antigravity = antigravity::config_dir()
        .unwrap()
        .join(<antigravity::Antigravity as global::Assistant>::SIDECAR);
    assert!(antigravity.is_file());
    assert_eq!(global::hosted_url(&antigravity), None);
    // Pi signs out again there. Antigravity's local connector holds no
    // sign-in.
    let before = pi_calls();
    account_changed(moved, false);
    assert_eq!(&pi_calls()[before.len()..], "--version\nmcp logout orka\n");
    assert!(pending_sign_outs().is_empty());
    // A sign-out that fails then is left to the person.
    fs::write(&failures, "1").unwrap();
    account_changed(Moved::default(), true);
    assert_eq!(pending_sign_outs(), [Tool::Pi]);

    // Nothing left to move runs no CLI.
    let before = pi_calls();
    assert!(move_each(&next, None).moving.is_empty());
    assert_eq!(pi_calls(), before);
    assert!(!home.join("agy-calls").exists());
}
