#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const SETTINGS: &str = "/v2/cloud/private-cloud-settings";
const NOTICE: &str = "2026-12-10T09:00:00.000Z";
const PROJECT: &str = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";

fn grant(write: bool, personal: bool) -> Value {
    json!({
        "write": write, "personal": personal,
        "projectIds": [PROJECT], "kinds": ["session", "skill", "memory", "plan"],
    })
}

fn fixture(grant: Value) -> (Home, Server, Arc<Mutex<Value>>) {
    let home = Home::new();
    let settings = Arc::new(Mutex::new(json!({
        "allowMcpRead": true,
        "captureItems": true,
        "captureKinds": ["session", "skill", "memory"],
        "captureNoticeAt": null,
    })));
    let service = settings.clone();
    let live = grant.clone();
    let server = Server::start(move |request| {
        assert_eq!(request.bearer(), Some(CREDENTIAL));
        match (request.method.as_str(), request.path()) {
            ("GET", "/v2/instance") => {
                reply(200, json!({"itemCapture": 1, "automaticItemCapture": 1}))
            }
            ("GET", "/v2/cli/credential") => reply(200, json!({"accountId":ACCOUNT, "grant":live})),
            ("GET", SETTINGS) => reply(200, service.lock().unwrap().clone()),
            ("POST", SETTINGS) => {
                let mut current = service.lock().unwrap();
                if request.json() == json!({"captureItems":false}) && live["write"] == true {
                    current["captureItems"] = json!(false);
                } else if request.json() == json!({"noticeSeen":true})
                    && live["write"] == true
                    && live["personal"] == true
                    && current["allowMcpRead"] == true
                {
                    current["captureNoticeAt"] = json!(NOTICE);
                } else {
                    return reply(
                        403,
                        json!({"code":"not_granted","error":"This thencee sign-in doesn't include Only me items."}),
                    );
                }
                reply(200, current.clone())
            }
            _ => reply(404, json!({"error":"Unexpected fixture request"})),
        }
    });
    home.sign_in(&server.origin, grant);
    (home, server, settings)
}

#[test]
fn only_me_status_reads_without_acknowledging_anything() {
    let (home, server, settings) = fixture(grant(true, true));
    let status = home.run(&home.path, &["only-me", "status", "--json"]);
    assert_eq!(status.code, 0);
    assert_eq!(status.json()["state"], "notice_required");
    assert_eq!(status.json()["settings"], *settings.lock().unwrap());
    status.shows_no_secret();

    let text = home.run(&home.path, &["only-me"]);
    assert_eq!(text.code, 0);
    assert!(text.stdout.contains("awaits your choice"));
    assert!(text.stdout.contains("thencee only-me review"));

    let scripted = home.run(&home.path, &["only-me", "review", "--json"]);
    scripted.fails_with(
        "usage",
        "Run `thencee only-me review` in your own terminal.",
    );
    assert!(server.find("POST", SETTINGS).is_empty());
}

#[test]
fn only_me_opt_out_narrows_a_writing_grant_without_only_me_items() {
    let (home, server, settings) = fixture(grant(true, false));
    {
        let mut settings = settings.lock().unwrap();
        settings["allowMcpRead"] = json!(false);
        settings["captureKinds"] = json!(["skill"]);
    }
    let result = home.run(&home.path, &["only-me", "off", "--json"]);
    assert_eq!(result.code, 0);
    assert_eq!(result.json()["state"], "off");
    assert_eq!(
        result.json()["settings"],
        json!({
            "allowMcpRead": false, "captureItems": false,
            "captureKinds": ["skill"], "captureNoticeAt": null,
        })
    );
    let post = server.find("POST", SETTINGS);
    assert_eq!(post.len(), 1);
    assert_eq!(post[0].json(), json!({"captureItems":false}));

    let later = home.run(&home.path, &["only-me", "status", "--json"]);
    assert_eq!(later.json()["settings"], *settings.lock().unwrap());
}

#[test]
fn only_me_read_only_sign_in_can_check_status_but_cannot_opt_out() {
    let (home, server, _) = fixture(grant(false, true));
    let status = home.run(&home.path, &["only-me", "status", "--json"]);
    assert_eq!(status.json()["state"], "unavailable");
    assert_eq!(status.json()["canChange"], false);
    let off = home.run(&home.path, &["only-me", "off", "--json"]);
    off.fails_with("failed", "This thencee sign-in is read-only.");
    assert!(server.find("POST", SETTINGS).is_empty());
}

#[test]
fn only_me_older_service_reports_unsupported_without_writing() {
    let home = Home::new();
    let server = Server::start(|request| match request.path() {
        "/v2/instance" => reply(200, json!({"privateCloud":1})),
        "/v2/cli/credential" => reply(200, json!({"accountId":ACCOUNT, "grant":grant(true, true)})),
        _ => reply(404, json!({"error":"Unexpected fixture request"})),
    });
    home.sign_in(&server.origin, grant(true, true));
    let status = home.run(&home.path, &["only-me", "status", "--json"]);
    assert_eq!(
        status.json(),
        json!({"ok":true,"supported":false,"state":"unsupported"})
    );
    let off = home.run(&home.path, &["only-me", "off", "--json"]);
    off.fails_with(
        "failed",
        "This server doesn't offer Only me saving settings.",
    );
    assert!(server
        .requests()
        .iter()
        .all(|request| request.path() != SETTINGS));
}

#[cfg(target_os = "linux")]
#[test]
fn only_me_terminal_choice_acknowledges_only_an_explicit_keep() {
    let (home, server, settings) = fixture(grant(true, true));
    let args = &["only-me", "review"];
    let skipped = home.run_terminal(args, b"\n");
    assert_eq!(skipped.code, 0, "{}", skipped.stdout);
    assert!(skipped.stdout.contains("Keep saving on [k]"));
    assert!(server.find("POST", SETTINGS).is_empty());

    let kept = home.run_terminal(args, b"k\n");
    assert_eq!(kept.code, 0, "{}", kept.stdout);
    assert!(kept.stdout.contains("Automatic Only me saving is on"));
    assert_eq!(settings.lock().unwrap()["captureNoticeAt"], NOTICE);
    let recorded = server.find("POST", SETTINGS);
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].json(), json!({"noticeSeen":true}));

    let again = home.run_terminal(args, b"");
    assert_eq!(again.code, 0, "{}", again.stdout);
    assert!(!again.stdout.contains("Keep saving on"));
    assert_eq!(server.find("POST", SETTINGS).len(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn only_me_terminal_choice_can_turn_capture_off_without_enabling_anything() {
    let (home, server, settings) = fixture(grant(true, true));
    let off = home.run_terminal(&["only-me", "review"], b"o\n");
    assert_eq!(off.code, 0, "{}", off.stdout);
    assert!(off.stdout.contains("Automatic Only me saving is off"));
    assert_eq!(settings.lock().unwrap()["captureNoticeAt"], Value::Null);
    let post = server.find("POST", SETTINGS);
    assert_eq!(post.len(), 1);
    assert_eq!(post[0].json(), json!({"captureItems":false}));
}
