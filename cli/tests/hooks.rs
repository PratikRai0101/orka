#![cfg(all(debug_assertions, unix))]

mod common;

use common::*;
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
};

const PROJECT: &str = "a3d3be24-437f-4d36-95f9-b662942a0762";
const CLAUDE_FILE: &str = ".claude/settings.local.json";
const CODEX_FILE: &str = ".codex/hooks.json";
const EVENT: &str = "UserPromptSubmit";

fn settings(checkout: &Checkout, file: &str) -> Value {
    serde_json::from_str(&checkout.read(file)).unwrap()
}

fn command(config: &Value) -> &str {
    let owned: Vec<_> = config["hooks"][EVENT]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter_map(|entry| entry["command"].as_str())
        .filter(|command| command.contains("--thencee-prompt-hook"))
        .collect();
    assert_eq!(owned.len(), 1, "{config}");
    owned[0]
}

fn invoke(home: &Home, cwd: &Path, command: &str, input: Value) -> Value {
    let mut child = Command::new("/bin/sh")
        .args(["-c", command])
        .current_dir(cwd)
        .env("THENCEE_TEST_HOME", &home.path)
        .env("HOME", &home.path)
        .env("PATH", "")
        .env_remove("THENCEE_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn prompt(cwd: &Path, session: &str) -> Value {
    json!({
        "hook_event_name": EVENT,
        "cwd": cwd,
        "session_id": session,
        "prompt": "Which quartz notarization settings should I use?",
        "transcript_path": cwd.join("should-not-be-read.jsonl"),
    })
}

fn connect(home: &Home, checkout: &Checkout, server: &Server) {
    home.sign_in(
        &server.origin,
        json!({"projectIds":[PROJECT],"kinds":["memory"]}),
    );
    let link = home.run(&checkout.root, &["link", "--project", PROJECT, "--json"]);
    assert_eq!(link.code, 0, "{}{}", link.stdout, link.stderr);
}

fn project() -> Response {
    reply(
        200,
        json!([{"id":PROJECT,"name":"Team","governed":true,"role":"owner","sources":[]}]),
    )
}

#[test]
fn each_provider_uses_the_last_authorized_local_context_and_respects_scope() {
    let home = Home::new();
    let checkout = Checkout::new("author's checkout", None);
    let story = [
        (
            "Release",
            "release.md",
            "",
            "Use the quartz notarization profile approved for releases.",
        ),
        (
            "Docs",
            "docs.md",
            "docs",
            "Use the quartz notarization profile for documentation.",
        ),
        (
            "Held",
            "held.md",
            "",
            "The quartz notarization held choice needs a review.",
        ),
        (
            "Instructions",
            "instructions/AGENTS.md",
            "",
            "A quartz notarization instruction waiting for approval.",
        ),
        (
            "Hidden",
            "hidden.md",
            "",
            "Hidden quartz notarization text.",
        ),
    ];
    let mut events = Vec::new();
    let mut blobs = std::collections::HashMap::new();
    for (index, (name, logical, scope, content)) in story.into_iter().enumerate() {
        let resource_id = format!("a1a1a1a1-0000-4000-8000-{index:012}");
        let hash = digest(content.as_bytes());
        let access = if name == "Hidden" { "hidden" } else { "read" };
        events.push(json!({"resource":{
            "resourceId":resource_id,"kind":"memory","source":"shared","title":name,"logicalPath":logical,
            "revision":index+1,"deleted":false,"memory":{"provider":"manual","scope":scope},
            "access":{"mode":access},"files":[{"path":"content.md","hash":hash,"size":content.len()}],
        }}));
        blobs.insert(hash, content);
    }
    for index in 5..12 {
        let resource_id = format!("a1a1a1a1-0000-4000-8000-{index:012}");
        let content = match index {
            5 => "Renew the zebra warranty after repair.",
            6 => "A zebra warranty covers hardware defects.",
            7 => "Refer zebra warranty questions to service.",
            8 => "File the zebra warranty record with your receipt.",
            9 => "Extend the zebra warranty before its term ends.",
            10 => "Check annual zebra warranty coverage.",
            _ => "Review the zebra warranty claim process.",
        };
        let hash = digest(content.as_bytes());
        events.push(json!({"resource":{
            "resourceId":resource_id,"kind":"memory","source":"shared","title":format!("Warranty {index}"),
            "logicalPath":format!("warranty-{index}.md"),"revision":index+1,"deleted":false,
            "memory":{"provider":"manual"},"access":{"mode":"read"},
            "files":[{"path":"content.md","hash":hash,"size":content.len()}],
        }}));
        blobs.insert(hash, content);
    }
    let held = events[2]["resource"]["resourceId"].clone();
    let hidden_release = Arc::new(Mutex::new(false));
    let hide = hidden_release.clone();
    let access = Arc::new(Mutex::new("live"));
    let service_access = access.clone();
    let service = Server::start(move |request| match request.path() {
        "/v2/projects" => project(),
        "/v2/cli/credential" => match *service_access.lock().unwrap() {
            "offline" => reply(503, json!({"error":"Service unavailable"})),
            "revoked" => reply(401, json!({"error":"The credential was revoked"})),
            "reduced" => reply(
                200,
                json!({"accountId":ACCOUNT,"grant":{"projectIds":[],"kinds":["memory"]}}),
            ),
            _ => reply(
                200,
                json!({"accountId":ACCOUNT,"grant":{"projectIds":[PROJECT],"kinds":["memory"]}}),
            ),
        },
        "/v2/sync/pull" => {
            if *service_access.lock().unwrap() == "denied" {
                return reply(
                    403,
                    json!({"code":"not_granted","error":"Project access denied"}),
                );
            }
            let mut current = events.clone();
            if *hide.lock().unwrap() {
                current[0]["resource"]["access"]["mode"] = json!("hidden");
            }
            reply(
                200,
                json!({"reset":true,"events":current,"cursor":5,"policyRevision":1,
                "hasMore":false,"governed":true,"heldMemoryIds":[held]}),
            )
        }
        "/v2/instance" | "/v2/projects/capabilities" => reply(200, json!({})),
        path if path.starts_with("/v2/blobs/") => blobs
            .get(path.rsplit('/').next().unwrap())
            .map_or_else(|| reply(404, json!({})), |body| bytes(body.as_bytes())),
        _ => reply(404, json!({"error":request.target})),
    });
    connect(&home, &checkout, &service);
    for provider in ["claude", "codex"] {
        assert_eq!(
            home.run(&checkout.root, &["hook", "install", provider, "--json"])
                .json()["installed"],
            true
        );
    }
    let claude = settings(&checkout, CLAUDE_FILE);
    let codex = settings(&checkout, CODEX_FILE);
    let claude = command(&claude);
    let codex = command(&codex);
    assert_eq!(
        invoke(
            &home,
            &checkout.root,
            claude,
            prompt(&checkout.root, "before")
        ),
        json!({})
    );
    let pull = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(pull.code, 0, "{}{}", pull.stdout, pull.stderr);
    let request_count = service.requests().len();

    for command in [claude, codex] {
        let answer = invoke(
            &home,
            &checkout.root,
            command,
            prompt(&checkout.root, "one"),
        );
        let output = &answer["hookSpecificOutput"];
        assert_eq!(output["hookEventName"], EVENT);
        let excerpt = output["additionalContext"].as_str().unwrap();
        assert!(excerpt.contains("profile approved for releases"));
        for excluded in [
            "documentation",
            "held choice",
            "waiting for approval",
            "Hidden",
        ] {
            assert!(!excerpt.contains(excluded), "{excerpt}");
        }
        assert_eq!(
            invoke(
                &home,
                &checkout.root,
                command,
                prompt(&checkout.root, "one")
            ),
            json!({})
        );
        let docs = checkout.root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let answer = invoke(&home, &docs, command, prompt(&docs, "two"));
        assert!(answer["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("for documentation"));
    }
    let other = Checkout::new("second checkout", None);
    assert_eq!(
        invoke(
            &home,
            &other.root,
            claude,
            prompt(&checkout.root, "outside")
        ),
        json!({})
    );
    assert_eq!(service.requests().len(), request_count);
    let mut bounded = prompt(&checkout.root, "many");
    bounded["prompt"] = json!("zebra warranty");
    let answer = invoke(&home, &checkout.root, codex, bounded);
    let excerpt = answer["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert_eq!(excerpt.matches("[manual]").count(), 4);

    let context = |session| {
        invoke(
            &home,
            &checkout.root,
            codex,
            prompt(&checkout.root, session),
        )
    };
    git(
        &checkout.root,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example/unlinked.git",
        ],
    );
    assert_eq!(context("changed-primary-remote"), json!({}));
    assert_eq!(service.requests().len(), request_count);
    git(&checkout.root, &["remote", "remove", "origin"]);
    assert!(context("original-primary-remote")["hookSpecificOutput"].is_object());

    *access.lock().unwrap() = "offline";
    let status = home.run(&checkout.root, &["status", "--json"]);
    assert_eq!(status.json()["state"], "cached");
    assert!(context("temporary-outage")["hookSpecificOutput"].is_object());

    *access.lock().unwrap() = "denied";
    let pull = home.run(&checkout.root, &["pull", "--json"]);
    assert_ne!(pull.code, 0, "{}{}", pull.stdout, pull.stderr);
    assert_eq!(context("denied-project"), json!({}));
    *access.lock().unwrap() = "live";
    let pull = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(pull.code, 0, "{}{}", pull.stdout, pull.stderr);
    assert!(context("fresh-after-denial")["hookSpecificOutput"].is_object());

    *access.lock().unwrap() = "reduced";
    let status = home.run(&checkout.root, &["status", "--json"]);
    assert_eq!(status.json()["grant"]["projectIds"], json!([]));
    assert_eq!(context("reduced-project"), json!({}));
    *access.lock().unwrap() = "live";
    let status = home.run(&checkout.root, &["status", "--json"]);
    assert_eq!(status.json()["grant"]["projectIds"], json!([PROJECT]));
    assert_eq!(context("reinstated-with-old-cache"), json!({}));
    let pull = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(pull.code, 0, "{}{}", pull.stdout, pull.stderr);
    assert!(context("fresh-after-reinstatement")["hookSpecificOutput"].is_object());

    *hidden_release.lock().unwrap() = true;
    let pull = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(pull.code, 0, "{}{}", pull.stdout, pull.stderr);
    assert_eq!(
        invoke(
            &home,
            &checkout.root,
            codex,
            prompt(&checkout.root, "hidden")
        ),
        json!({})
    );

    *hidden_release.lock().unwrap() = false;
    let pull = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(pull.code, 0, "{}{}", pull.stdout, pull.stderr);
    *access.lock().unwrap() = "revoked";
    let status = home.run(&checkout.root, &["status", "--json"]);
    assert_eq!(status.json()["state"], "revoked");
    assert_eq!(context("revoked-sign-in"), json!({}));

    let mut signed = home.read_state("config.json");
    signed["session"]["accountId"] = json!("ed485b1f-6162-4cd6-9c53-ddd5159b50f1");
    fs::write(home.state("config.json"), signed.to_string()).unwrap();
    assert_eq!(
        invoke(
            &home,
            &checkout.root,
            claude,
            prompt(&checkout.root, "changed")
        ),
        json!({})
    );
}

#[test]
fn failed_install_and_repeated_removal_preserve_foreign_hook_settings() {
    let home = Home::new();
    let checkout = Checkout::new("mixed", None);
    let service = Server::start(|request| {
        if request.path() == "/v2/projects" {
            project()
        } else {
            reply(404, json!({}))
        }
    });
    connect(&home, &checkout, &service);
    let original = json!({"permissions":{"allow":["Read"]},"hooks":{
        EVENT:[{"matcher":"","hooks":[{"type":"command","command":"user-hook","timeout":10}]}],
        "Stop":[{"hooks":[{"type":"command","command":"user-stop"}]}],
    }});
    checkout.write(CLAUDE_FILE, &original.to_string());
    let git_before = checkout.read(".git/info/exclude");
    let failed = home.run_with(
        &checkout.root,
        &["hook", "install", "claude", "--json"],
        &[("THENCEE_TEST_MOVE", "13:settings.local.json")],
    );
    assert_ne!(failed.code, 0);
    assert_eq!(settings(&checkout, CLAUDE_FILE), original);
    let retry = home.run(&checkout.root, &["hook", "install", "claude", "--json"]);
    assert_eq!(retry.json()["changed"], true);
    let configured = settings(&checkout, CLAUDE_FILE);
    command(&configured);
    assert_eq!(configured["hooks"][EVENT][0], original["hooks"][EVENT][0]);
    assert_eq!(
        git(&checkout.root, &["check-ignore", "--", CLAUDE_FILE]).trim(),
        CLAUDE_FILE
    );
    assert_eq!(
        home.run(&checkout.root, &["hook", "install", "claude", "--json"])
            .json()["changed"],
        false
    );
    assert_eq!(
        home.run(&checkout.root, &["hook", "remove", "claude", "--json"])
            .json()["changed"],
        true
    );
    assert_eq!(
        home.run(&checkout.root, &["hook", "remove", "claude", "--json"])
            .json()["changed"],
        false
    );
    assert_eq!(settings(&checkout, CLAUDE_FILE), original);
    assert_eq!(checkout.read(".git/info/exclude"), git_before);
}

#[test]
fn installation_leaves_tracked_symlinked_and_desktop_managed_hooks_alone() {
    let home = Home::new();
    let checkout = Checkout::new("guarded", None);
    let service = Server::start(|request| {
        if request.path() == "/v2/projects" {
            project()
        } else {
            reply(404, json!({}))
        }
    });
    connect(&home, &checkout, &service);
    checkout.write(CODEX_FILE, "{}\n");
    git(&checkout.root, &["add", "--", CODEX_FILE]);
    assert_ne!(
        home.run(&checkout.root, &["hook", "install", "codex"]).code,
        0
    );
    assert_eq!(checkout.read(CODEX_FILE), "{}\n");
    let outside = home.path.join("outside.json");
    fs::write(&outside, "{}\n").unwrap();
    fs::create_dir(checkout.root.join(".claude")).unwrap();
    std::os::unix::fs::symlink(&outside, checkout.root.join(CLAUDE_FILE)).unwrap();
    assert_ne!(
        home.run(&checkout.root, &["hook", "install", "claude"])
            .code,
        0
    );
    assert_eq!(fs::read_to_string(&outside).unwrap(), "{}\n");

    fs::remove_file(checkout.root.join(CLAUDE_FILE)).unwrap();
    let desktop = json!({"hooks":{EVENT:[{"hooks":[{"type":"command","command":"'/Applications/Orka' --orka-hook claude"}]}]}});
    checkout.write(CLAUDE_FILE, &desktop.to_string());
    assert_ne!(
        home.run(&checkout.root, &["hook", "install", "claude"])
            .code,
        0
    );
    assert_eq!(settings(&checkout, CLAUDE_FILE), desktop);
    fs::create_dir_all(home.path.join("data/com.orka.v1")).unwrap();
    let refusal = home.run(&checkout.root, &["hook", "install", "claude", "--json"]);
    assert_eq!(refusal.json()["error"]["code"], "desktop_owns_sync");
}
