#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::json;

const PROJECT: &str = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
#[cfg(target_os = "linux")]
fn grant(projects: &[&str]) -> serde_json::Value {
    json!({"projectIds":projects,"write":true,"personal":true,"kinds":["memory","skill","session","plan"]})
}

const OTHER_ACCOUNT: &str = "d9aa01ef-ebca-4647-b1ae-23fb46214df8";

#[cfg(target_os = "linux")]
#[test]
fn explicit_target_flags_do_not_expand_the_live_cli_grant() {
    let home = Home::new();
    desktop(
        &home,
        r#"
if [ "$1" = --orka-version ]; then
    printf '%s\n' '{"version":"0.3.36","syncContract":2}'
    exit 0
fi
exit 5
"#,
    );
    let server = Server::start(|request| {
        assert_eq!(request.path(), "/v2/cli/credential");
        reply(200, json!({"accountId":ACCOUNT,"grant":grant(&[])}))
    });
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT]}));
    let run = home.run(
        &home.path,
        &[
            "sync",
            "--json",
            "--server",
            &server.origin,
            "--account",
            ACCOUNT,
            "--project",
            PROJECT,
        ],
    );
    assert_eq!(server.find("GET", "/v2/cli/credential").len(), 1);
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(run.json()["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no matching project"));
}

#[cfg(target_os = "linux")]
#[test]
fn a_read_only_grant_never_starts_a_desktop_upload_pass() {
    let home = Home::new();
    let server = Server::start(|request| {
        assert_eq!(request.path(), "/v2/cli/credential");
        let mut grant = grant(&[PROJECT]);
        grant["write"] = json!(false);
        reply(200, json!({"accountId":ACCOUNT,"grant":grant}))
    });
    home.sign_in(&server.origin, grant(&[PROJECT]));
    desktop(&home, "exit 5");
    let run = home.run(
        &home.path,
        &[
            "sync",
            "--json",
            "--project",
            PROJECT,
            "--server",
            &server.origin,
            "--account",
            ACCOUNT,
        ],
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(run.json()["error"]["message"]
        .as_str()
        .unwrap()
        .contains("full Orka desktop sync"));
}

#[cfg(target_os = "linux")]
#[test]
fn a_team_only_or_kind_limited_grant_cannot_start_either_writer_on_a_linked_checkout() {
    for restriction in ["only me", "kind"] {
        let server = Server::start(move |request| match request.path() {
            "/v2/projects" => reply(
                200,
                json!([{"id":PROJECT,"name":"Consumer project","role":"member","knowledgeRole":"consumer","sources":[]}]),
            ),
            "/v2/cli/credential" => {
                let mut grant = grant(&[PROJECT]);
                if restriction == "only me" {
                    grant["personal"] = json!(false);
                } else {
                    grant["kinds"] = json!(["memory", "skill"]);
                }
                reply(200, json!({"accountId":ACCOUNT,"grant":grant}))
            }
            _ => reply(400, json!({"error":"Unexpected request"})),
        });
        let home = Home::new();
        home.sign_in(&server.origin, grant(&[PROJECT]));
        let checkout = Checkout::new("work", None);
        let link = home.run(&checkout.root, &["link", "--project", PROJECT]);
        assert_eq!(link.code, 0, "{}{}", link.stdout, link.stderr);
        desktop(
            &home,
            r#"printf 'started' > "$THENCEE_TEST_HOME/app-started"
exit 77"#,
        );

        let run = home.run(&checkout.root, &["sync", "--json", "--project", PROJECT]);
        assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
        assert!(run.json()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Sync now"));
        assert!(!home.path.join("app-started").exists());
        assert!(!checkout.root.join(".thencee/memory/index.md").exists());
        assert!(server.find("GET", "/v2/sync/pull").is_empty());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_desktop_without_the_script_gate_is_never_asked_to_sync() {
    let home = Home::new();
    let server =
        Server::start(|_| reply(200, json!({"accountId":ACCOUNT,"grant":grant(&[PROJECT])})));
    home.sign_in(&server.origin, grant(&[PROJECT]));
    desktop(
        &home,
        r#"
if [ "$1" = --orka-version ]; then
    printf '%s\n' '{"version":"0.3.36","syncContract":1}'
    exit 0
fi
exit 5
"#,
    );
    let run = home.run(&home.path, &["sync", "--json", "--project", PROJECT]);
    assert_eq!(run.code, 4, "{}{}", run.stdout, run.stderr);
    assert_eq!(run.json()["error"]["code"], "desktop_owns_sync");
}

#[cfg(target_os = "linux")]
fn desktop(home: &Home, program: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    let binary = home.path.join("system/usr/bin/orka");
    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, format!("#!/bin/sh\n{program}")).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn delegates_only_the_named_scope_after_probing_the_contract() {
    let home = Home::new();
    let server = Server::start(|request| {
        assert_eq!(request.path(), "/v2/cli/credential");
        assert_eq!(request.bearer(), Some(CREDENTIAL));
        reply(200, json!({"accountId":ACCOUNT,"grant":grant(&[PROJECT])}))
    });
    desktop(
        &home,
        &format!(
            r#"
if [ "$1" = --orka-version ]; then
    printf '%s\n' '{{"version":"0.3.36","syncContract":2}}'
    exit 0
fi
test -z "$THENCEE_TOKEN" || exit 9
test "$*" = '--orka-sync --json --expect-account {ACCOUNT} --expect-service {origin} --project {PROJECT} --wait 0' || exit 9
printf '%s\n' '{{"ok":true,"projects":[{{"id":"{PROJECT}","name":"Work","pulled":3,"pushed":1,"conflicts":0,"errors":[],"held":[{{"resourceId":"{PROJECT}","title":"Waiting skill","scripts":["scripts/check.sh"]}}]}}]}}'
"#,
            origin = server.origin
        ),
    );
    home.sign_in(&server.origin, grant(&[PROJECT]));
    let run = home.run_with(
        &home.path,
        &[
            "sync",
            "--json",
            "--server",
            &server.origin,
            "--account",
            ACCOUNT,
            "--project",
            PROJECT,
            "--full",
            "--wait",
            "0",
        ],
        &[
            ("THENCEE_TOKEN", CREDENTIAL),
            ("THENCEE_SERVER", &server.origin),
        ],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(run.json()["mode"], "desktop");
    assert_eq!(run.json()["projects"][0]["pulled"], 3);
    assert_eq!(run.json()["held"][0]["projectId"], PROJECT);
    assert!(run.json()["held"][0]["next"]
        .as_str()
        .unwrap()
        .contains("--project"));
}

#[cfg(target_os = "linux")]
#[test]
fn an_authorized_run_names_the_signed_out_app() {
    let home = Home::new();
    let server = Server::start(|request| {
        assert_eq!(request.path(), "/v2/cli/credential");
        reply(200, json!({"accountId":ACCOUNT,"grant":grant(&[PROJECT])}))
    });
    home.sign_in(&server.origin, grant(&[PROJECT]));
    desktop(
        &home,
        r#"
if [ "$1" = --orka-version ]; then
    printf '%s\n' '{"version":"0.3.36","syncContract":2}'
    exit 0
fi
printf '%s\n' '{"ok":false,"error":{"code":"not_signed_in","message":"Sign in to Orka."}}'
exit 3
"#,
    );
    let run = home.run(
        &home.path,
        &[
            "sync",
            "--json",
            "--server",
            &server.origin,
            "--account",
            ACCOUNT,
            "--project",
            PROJECT,
        ],
    );
    assert_eq!(run.code, 4, "{}{}", run.stdout, run.stderr);
    assert_eq!(run.json()["error"]["code"], "desktop_not_signed_in");
}

#[cfg(target_os = "linux")]
#[test]
fn an_untargeted_command_delegates_the_live_grant_and_cannot_run_all_desktop_projects() {
    let home = Home::new();
    let server = Server::start(|request| {
        assert_eq!(request.path(), "/v2/cli/credential");
        reply(200, json!({"accountId":ACCOUNT,"grant":grant(&[PROJECT])}))
    });
    home.sign_in(&server.origin, json!({"projectIds":[]}));
    desktop(
        &home,
        &format!(
            r#"
if [ "$1" = --orka-version ]; then
    printf '%s\n' '{{"version":"0.3.36","syncContract":2}}'
    exit 0
fi
test "$*" = '--orka-sync --json --expect-account {ACCOUNT} --expect-service {} --project {PROJECT}' || exit 9
printf '%s\n' '{{"ok":true,"projects":[{{"id":"{PROJECT}"}}]}}'
"#,
            server.origin
        ),
    );
    let run = home.run(
        &home.path,
        &[
            "sync",
            "--json",
            "--server",
            &server.origin,
            "--account",
            ACCOUNT,
        ],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(run.json()["projects"][0]["id"], PROJECT);
}

#[test]
fn standalone_rejects_a_different_account_before_the_feed_is_read() {
    let server = Server::start(|request| match request.path() {
        "/v2/projects" => reply(
            200,
            json!([{"id":PROJECT,"name":"Work","role":"owner","sources":[]}]),
        ),
        _ => reply(400, json!({"error":"unexpected request"})),
    });
    let home = Home::new();
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT]}));
    let checkout = Checkout::new("work", None);
    let linked = home.run(&checkout.root, &["link", "--project", PROJECT]);
    assert_eq!(linked.code, 0, "{}{}", linked.stdout, linked.stderr);
    let run = home.run(
        &checkout.root,
        &[
            "sync",
            "--json",
            "--server",
            &server.origin,
            "--account",
            OTHER_ACCOUNT,
        ],
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert_eq!(run.json()["error"]["code"], "sign_in_mismatch");
    assert!(server.find("GET", "/v2/sync/pull").is_empty());
}

/// Orka Cloud's former address is still Orka Cloud: a sync the assistant asks
/// for on one address runs with the sign-in at the other.
#[test]
fn a_sync_for_orka_cloud_takes_the_sign_in_at_either_address() {
    let (former, current) = ("https://api.tryorka.ai", "https://api.thencee.com");
    for (signed_in, requested) in [(former, current), (current, former)] {
        let home = Home::new();
        home.sign_in(signed_in, json!({"projectIds":[PROJECT]}));
        let checkout = Checkout::new("work", None);
        std::fs::write(
            home.state("links.json"),
            json!({"links":[{"root":checkout.root,"server":signed_in,"accountId":ACCOUNT,"projectId":PROJECT,"projectName":"Work","linkedAt":"2026-12-09T00:00:00Z"}]})
                .to_string(),
        )
        .unwrap();
        // The error names the address the sync went to.
        let run = home.run_with(
            &checkout.root,
            &[
                "sync",
                "--json",
                "--server",
                requested,
                "--account",
                ACCOUNT,
            ],
            &CLOSED_PROXY,
        );
        run.fails_with("failed", &format!("Can't reach {signed_in}."));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_terminal_can_approve_the_reported_exact_desktop_version_once() {
    const SKILL: &str = "bb88a91a-d753-4c21-83dc-b24519179a44";
    const SCRIPT: &str = "scripts/check.sh";
    let hash = digest(b"echo fixture");
    let fingerprint = digest(json!({(SCRIPT):[&hash,true]}).to_string().as_bytes());
    let server = Server::start(move |request| match request.path() {
        "/v2/cli/credential" => reply(200, json!({"accountId":ACCOUNT,"grant":grant(&[PROJECT])})),
        "/v2/instance" => reply(200, json!({})),
        "/v2/sync/pull" => reply(
            200,
            json!({"events":[{"resource":{
                "resourceId":SKILL,"kind":"skill","logicalPath":"fixture","revision":1,
                "files":[{"path":SCRIPT,"hash":hash,"executable":true}]
            }}]}),
        ),
        _ => reply(400, json!({"error":"Unexpected fixture request"})),
    });
    let home = Home::new();
    home.sign_in(&server.origin, grant(&[PROJECT]));
    desktop(
        &home,
        &format!(
            r#"
if [ "$1" = --orka-version ]; then
    printf '%s\n' '{{"version":"0.3.36","syncContract":2}}'
    exit 0
fi
printf '%s\n' '{{"ok":true,"projects":[{{"id":"{PROJECT}","held":[{{"resourceId":"{SKILL}","title":"fixture","fingerprint":"{fingerprint}","scripts":["{SCRIPT}"]}}]}}]}}'
"#
        ),
    );
    let report = home.run_terminal(&["sync", "--project", PROJECT, "--json"], b"");
    assert_eq!(report.code, 0, "{}", report.stdout);
    let json = report.json();
    assert_eq!(json["held"][0]["resourceId"], SKILL);
    assert!(server.find("GET", "/v2/sync/pull").is_empty());

    let args = &["sync", "--project", PROJECT];
    let approval = home.run_terminal(args, b"y\n");
    assert_eq!(approval.code, 0, "{}", approval.stdout);
    let output = approval.stdout;
    assert!(output.contains("Approve scripts in skill"), "{output}");
    assert!(output.contains("Scripts approved"), "{output}");
    let repeated = home.run_terminal(args, b"");
    assert_eq!(repeated.code, 0, "{}", repeated.stdout);
    let again = repeated.stdout;
    assert!(!again.contains("Approve scripts in skill"), "{again}");
    let marked = digest(
        json!([
            server.origin,
            ACCOUNT,
            PROJECT,
            SKILL,
            fingerprint,
            "approved"
        ])
        .to_string()
        .as_bytes(),
    );
    assert_eq!(
        std::fs::read(home.state(&format!("skill-approvals/{marked}"))).unwrap(),
        b"yes"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn desktop_only_me_notice_precedes_the_pass_and_json_never_acknowledges_it() {
    let home = Home::new();
    let acknowledged = home.path.join("acknowledged");
    let server = Server::start(move |request| {
        const SETTINGS: &str = "/v2/cloud/private-cloud-settings";
        let mut preferences = json!({
            "allowMcpRead":true, "captureItems":true, "captureKinds":["memory"],
            "captureNoticeAt": null
        });
        match (request.method.as_str(), request.path()) {
            ("GET", "/v2/cli/credential") => {
                reply(200, json!({"accountId":ACCOUNT,"grant":grant(&[PROJECT])}))
            }
            ("GET", "/v2/instance") => {
                reply(200, json!({"itemCapture":1,"automaticItemCapture":1}))
            }
            ("GET", SETTINGS) => reply(200, preferences),
            ("POST", SETTINGS) => {
                assert_eq!(request.json(), json!({"noticeSeen":true}));
                std::fs::write(&acknowledged, "seen").unwrap();
                preferences["captureNoticeAt"] = json!("2026-12-10T09:00:00.000Z");
                reply(200, preferences)
            }
            _ => reply(404, json!({"error":"Unexpected fixture request"})),
        }
    });
    home.sign_in(&server.origin, grant(&[PROJECT]));
    desktop(
        &home,
        &format!(
            r#"
if [ "$1" = --orka-version ]; then
    printf '%s\n' '{{"version":"0.3.36","syncContract":2}}'
    exit 0
fi
if [ -e "$THENCEE_TEST_HOME/expect-notice" ]; then
    test -e "$THENCEE_TEST_HOME/acknowledged" || exit 9
fi
printf '%s\n' '{{"ok":true,"projects":[{{"id":"{PROJECT}","name":"Work","pulled":1}}]}}'
"#
        ),
    );
    let json = home.run(&home.path, &["sync", "--json", "--project", PROJECT]);
    assert_eq!(json.code, 0, "{}{}", json.stdout, json.stderr);
    assert!(server
        .find("POST", "/v2/cloud/private-cloud-settings")
        .is_empty());
    assert!(!home.path.join("acknowledged").exists());

    std::fs::write(home.path.join("expect-notice"), "before app launch").unwrap();
    let reviewed = home.run_terminal(&["sync", "--project", PROJECT], b"k\n");
    assert_eq!(reviewed.code, 0, "{}", reviewed.stdout);
    assert!(reviewed.stdout.contains("Keep saving on [k]"));
    assert!(reviewed.stdout.contains("Work: 1 pulled"));
    assert!(home.path.join("acknowledged").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn revocation_during_the_only_me_notice_prevents_the_desktop_pass() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let access_revoked = AtomicBool::new(false);
    let server = Server::start(move |request| match request.path() {
        "/v2/cli/credential" if access_revoked.load(Ordering::Relaxed) => reply(
            401,
            json!({"code":"cli_credential_invalid","error":"The sign-in was revoked"}),
        ),
        "/v2/cli/credential" => reply(200, json!({"accountId":ACCOUNT,"grant":grant(&[PROJECT])})),
        "/v2/instance" => reply(200, json!({"itemCapture":1,"automaticItemCapture":1})),
        "/v2/cloud/private-cloud-settings" => {
            access_revoked.store(true, Ordering::Relaxed);
            reply(
                200,
                json!({"allowMcpRead":true,"captureItems":true,"captureKinds":["memory"],"captureNoticeAt":null}),
            )
        }
        _ => reply(404, json!({})),
    });
    let home = Home::new();
    home.sign_in(&server.origin, grant(&[PROJECT]));
    desktop(
        &home,
        r#"
if [ "$1" = --orka-version ]; then
    printf '%s\n' '{"version":"0.3.36","syncContract":2}'
    exit 0
fi
touch "$THENCEE_TEST_HOME/launched"
"#,
    );

    let reviewed = home.run_terminal(&["sync", "--project", PROJECT], b"\n");
    assert_eq!(reviewed.code, 3, "{}", reviewed.stdout);
    assert!(reviewed.stdout.contains("Keep saving on [k]"));
    assert!(!home.path.join("launched").exists());
    assert_eq!(server.find("GET", "/v2/cli/credential").len(), 2);
}

#[cfg(target_os = "linux")]
#[test]
fn project_removed_after_one_desktop_pass_is_never_started() {
    const SECOND: &str = "ad1d3540-84ab-4ce7-a1d8-07b4db3950eb";

    let home = Home::new();
    let first_completed = home.path.join("first-completed");
    let server = Server::start(move |request| {
        assert_eq!(request.path(), "/v2/cli/credential");
        let projects = if first_completed.exists() {
            &[PROJECT][..]
        } else {
            &[PROJECT, SECOND][..]
        };
        reply(200, json!({"accountId":ACCOUNT,"grant":grant(projects)}))
    });
    home.sign_in(&server.origin, grant(&[PROJECT, SECOND]));
    desktop(
        &home,
        &format!(
            r#"
if [ "$1" = --orka-version ]; then
    printf '%s\n' '{{"version":"0.3.36","syncContract":2}}'
    exit 0
fi
if [ "$8" = "{PROJECT}" ]; then
    touch "$THENCEE_TEST_HOME/first-completed"
    printf '%s\n' '{{"ok":true,"projects":[{{"id":"{PROJECT}"}}]}}'
else
    touch "$THENCEE_TEST_HOME/ungranted-pass"
fi
"#
        ),
    );

    let run = home.run(&home.path, &["sync", "--json"]);
    assert_ne!(run.code, 0);
    assert_eq!(run.json()["projects"][0]["id"], PROJECT);
    assert!(run.json()["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no longer grants"));
    assert!(!home.path.join("ungranted-pass").exists());
    assert_eq!(server.find("GET", "/v2/cli/credential").len(), 3);
}
