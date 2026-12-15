#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

const PROJECT: &str = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
const SESSION: &str = "08fb012d-563e-4718-80c1-93befdedc887";
const OTHER: &str = "33cb5952-341e-4cf6-8881-f1c147237072";
const SECRET: &str = "thencee_cli_DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD";
const SPONSORED: &str = "thencee_agent_DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD";
const REQUEST: &str = "Please review the parser.";
const ANSWER: &str = "The parser now accepts Unicode.";

const SESSION_COPY: &str = "application/vnd.thencee.session-copy+json";

fn copy() -> Value {
    json!({"projectId":PROJECT,"sessionId":SESSION,"revision":4,"turns":[
        {"role":"user","text":format!("{REQUEST}\nCredential: {SECRET}\nSponsored: {SPONSORED}")},
        {"role":"assistant","text":ANSWER}
    ]})
}

fn service(grants_project: bool, status: u16, content_type: &'static str, body: Value) -> Server {
    Server::start(move |request| {
        assert_eq!(request.bearer(), Some(CREDENTIAL));
        match (request.method.as_str(), request.path()) {
            ("GET", "/v2/cli/credential") => reply(
                200,
                json!({"accountId":ACCOUNT,"grant":{
                    "projectIds":if grants_project {json!([PROJECT])} else {json!([])},
                    "kinds":[],"personal":false,"write":false
                }}),
            ),
            ("POST", "/v2/cli/handoff") => {
                assert_eq!(request.headers.get("accept").unwrap(), SESSION_COPY);
                assert_eq!(
                    request.json(),
                    json!({"projectId":PROJECT,"sessionId":SESSION})
                );
                reply(status, body.clone()).header("Content-Type", content_type)
            }
            _ => panic!("unexpected route: {} {}", request.method, request.path()),
        }
    })
}

fn native(home: &Home, checkout: &Checkout, provider: &str) -> Run {
    home.run(
        &checkout.root,
        &[
            "open",
            SESSION,
            "--project",
            PROJECT,
            "--native",
            provider,
            "--json",
        ],
    )
}

fn imported(result: &Run) -> (PathBuf, String, Vec<Value>) {
    assert_eq!(result.code, 0, "{}{}", result.stdout, result.stderr);
    let output = result.json();
    assert_eq!(output["revision"], 4);
    let path = PathBuf::from(output["path"].as_str().unwrap());
    let id = output["nativeId"].as_str().unwrap().to_owned();
    assert_ne!(id, SESSION);
    uuid::Uuid::parse_str(&id).unwrap();
    let native = fs::read_to_string(&path).unwrap();
    assert!(native.contains(REQUEST) && native.contains(ANSWER));
    assert!(native.contains("[REDACTED]"));
    for omitted in [
        SECRET,
        SPONSORED,
        "private tool command",
        "private tool output",
        "private-path-from-source",
    ] {
        assert!(!native.contains(omitted));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    (
        path,
        id,
        native
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect(),
    )
}

#[test]
fn opens_only_the_named_team_session_as_fresh_codex_and_claude_history() {
    let server = service(true, 200, SESSION_COPY, copy());
    let home = Home::new();
    home.sign_in(&server.origin, json!({"projectIds":[],"kinds":[]}));
    let checkout = Checkout::new("work", None);
    let existing = home.path.join(".codex/session_index.jsonl");
    fs::create_dir_all(existing.parent().unwrap()).unwrap();
    fs::write(&existing, b"existing index\n").unwrap();

    let codex = native(&home, &checkout, "codex");
    let (codex_path, codex_id, records) = imported(&codex);
    assert!(codex_path.starts_with(home.path.join(".codex/sessions")));
    assert_eq!(records[0]["payload"]["id"], codex_id);
    assert_eq!(records[0]["payload"]["cwd"], json!(checkout.root));
    assert_eq!(
        codex.json()["resumeCommand"],
        format!("codex resume {codex_id}")
    );

    let claude = native(&home, &checkout, "claude");
    let (claude_path, claude_id, records) = imported(&claude);
    assert!(claude_path.starts_with(home.path.join(".claude/projects")));
    assert_eq!(records.len(), 2);
    assert_eq!(records[1]["parentUuid"], records[0]["uuid"]);
    assert_eq!(records[1]["sessionId"], claude_id);
    assert_eq!(
        claude.json()["resumeCommand"],
        format!("claude --resume {claude_id}")
    );

    let (new_path, new_id, _) = imported(&native(&home, &checkout, "codex"));
    assert_ne!(new_path, codex_path);
    assert_ne!(new_id, codex_id);
    assert_eq!(fs::read(existing).unwrap(), b"existing index\n");
    assert!(!checkout.root.join(".thencee").exists());
    assert_eq!(server.find("POST", "/v2/cli/handoff").len(), 3);
    assert_eq!(server.requests().len(), 6);
}

#[test]
fn unauthorized_legacy_and_invalid_copies_never_create_history() {
    let mut wrong_session = copy();
    wrong_session["sessionId"] = json!(OTHER);
    let mut with_tool = copy();
    with_tool["turns"][0]["tools"] = json!(["private tool command"]);
    let mut malformed_role = copy();
    malformed_role["turns"][1]["role"] = json!("tool");
    for (granted, status, content_type, body, expected) in [
        (false, 200, SESSION_COPY, copy(), 1),
        (
            true,
            403,
            "application/json",
            json!({"code":"not_granted","error":"This thencee sign-in did not include sessions"}),
            1,
        ),
        (
            true,
            401,
            "application/json",
            json!({"code":"credential_revoked"}),
            3,
        ),
        (
            true,
            200,
            "application/json",
            json!({"markdown":"# A handoff"}),
            1,
        ),
        (true, 200, SESSION_COPY, wrong_session, 1),
        (true, 200, SESSION_COPY, with_tool, 1),
        (true, 200, SESSION_COPY, malformed_role, 1),
    ] {
        let server = service(granted, status, content_type, body);
        let home = Home::new();
        home.sign_in(&server.origin, json!({}));
        let checkout = Checkout::new("work", None);
        let run = native(&home, &checkout, "codex");
        assert_eq!(run.code, expected, "{}{}", run.stdout, run.stderr);
        assert!(!home.path.join(".codex").exists());
        assert_eq!(
            server.find("POST", "/v2/cli/handoff").len(),
            usize::from(granted)
        );
        assert_eq!(server.requests().len(), 1 + usize::from(granted));
        if status == 200 && content_type == "application/json" {
            assert!(run.json()["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Markdown handoff"));
        }
    }
}

#[test]
fn custom_provider_home_is_reported_for_resume() {
    let server = service(true, 200, SESSION_COPY, copy());
    let home = Home::new();
    home.sign_in(&server.origin, json!({}));
    let checkout = Checkout::new("work", None);
    let custom = home.path.join("custom provider home");
    let vars = [("CODEX_HOME", custom.to_str().unwrap())];
    let args = ["open", SESSION, "--project", PROJECT, "--native", "codex"];
    let text = home.run_with(&checkout.root, &args, &vars);
    assert_eq!(text.code, 0, "{}{}", text.stdout, text.stderr);
    assert!(text
        .stdout
        .contains("Keep CODEX_HOME set to the same folder when resuming."));
    let mut json_args = args.to_vec();
    json_args.push("--json");
    let output = home.run_with(&checkout.root, &json_args, &vars);
    let (path, _, _) = imported(&output);
    assert!(path.starts_with(&custom));
    assert_eq!(output.json()["providerHomeVariable"], "CODEX_HOME");
    assert_eq!(output.json()["providerHome"], json!(custom));
}

#[test]
fn native_options_preserve_markdown_and_the_desktops_ownership() {
    let server = service(true, 200, SESSION_COPY, copy());
    let home = Home::new();
    home.sign_in(&server.origin, json!({}));
    let checkout = Checkout::new("work", None);
    let run = home.run(
        &checkout.root,
        &[
            "open",
            SESSION,
            "--project",
            PROJECT,
            "--out",
            "note.md",
            "--native",
            "claude",
            "--json",
        ],
    );
    assert_eq!(run.code, 2);
    assert!(!checkout.root.join("note.md").exists());
    home.install_desktop();
    assert_eq!(native(&home, &checkout, "claude").code, 4);
    assert!(server.requests().is_empty());
}

#[cfg(unix)]
#[test]
fn refuses_to_write_through_a_native_home_symlink() {
    let server = service(true, 200, SESSION_COPY, copy());
    let home = Home::new();
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), home.path.join(".codex")).unwrap();
    home.sign_in(&server.origin, json!({}));
    let checkout = Checkout::new("work", None);
    assert_eq!(native(&home, &checkout, "codex").code, 1);
    assert!(!elsewhere.path().join("sessions").exists());
}
