//! Opening browser handoffs and team sessions as Markdown, against a fake
//! service and a fake Dashboard.

// Release builds ignore THENCEE_TEST_HOME, so these tests would use your
// real ~/.thencee and keychain. They build only without --release.
#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::{json, Value};
use std::{fs, sync::OnceLock};

const HANDOFF: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
const OTHER_HANDOFF: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";
const PROMPT: &str = "# Orka handoff: Fix the sync bug\n\nDownload and extract the ZIP.\n";

/// The API's own examples of the session route, from its contract.
fn contract() -> &'static Value {
    static CONTRACT: OnceLock<Value> = OnceLock::new();
    CONTRACT.get_or_init(|| fixture("cli-login.json"))
}

/// The contract's text at `pointer`.
fn text(pointer: &str) -> &'static str {
    contract().pointer(pointer).and_then(Value::as_str).unwrap()
}

/// The session and project of the contract's request.
fn session() -> &'static str {
    text("/handoffRequest/sessionId")
}

fn project() -> &'static str {
    text("/handoffRequest/projectId")
}

fn markdown() -> &'static str {
    text("/handoffResponse/markdown")
}

fn starter() -> &'static str {
    text("/handoffResponse/starterPrompt")
}

/// The contract's handoff, under another file name.
fn handoff(filename: &str) -> Value {
    let mut answer = contract()["handoffResponse"].clone();
    answer["filename"] = json!(filename);
    answer
}

/// The contract's handoff for the session `request` asks for.
fn handoff_for(request: &Request) -> Response {
    let mut answer = contract()["handoffResponse"].clone();
    answer["sources"][0]["id"] = request.json()["sessionId"].clone();
    reply(200, answer)
}

/// The file a session's handoff gets in `.thencee/handoffs/`: the server's
/// name, then the session and the revision it holds.
fn session_file(stem: &str, session: &str) -> String {
    format!("{stem}-{session}-r3.md")
}

/// The part of a session's file name that comes from the contract's name,
/// which names the project: thencee keeps only the start of the project's
/// ID, so the whole name stays within 64 characters.
fn project_stem() -> String {
    format!("orka-handoff-{}", &project()[..8])
}

/// The file a link's handoff gets: the server's name, then the start of
/// its token's SHA-256, which doesn't show the token.
fn link_file(token: &str) -> String {
    format!("fix-the-sync-bug-{}.md", &digest(token.as_bytes())[..8])
}

/// The contract's error answer called `name`.
fn refusal(name: &str) -> Response {
    let error = &contract()["errors"][name];
    reply(
        error["status"].as_u64().unwrap() as u16,
        error["body"].clone(),
    )
}

/// A service whose session route answers with `answer`.
fn service(answer: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Server {
    Server::start(
        move |request| match (request.method.as_str(), request.path()) {
            ("POST", "/v2/cli/handoff") => answer(request),
            _ => reply(404, json!({"error":"Not found"})),
        },
    )
}

/// A browser handoff's prompt, as the Dashboard sends it.
fn prompt(body: &str) -> Response {
    bytes(body.as_bytes())
        .header("Content-Type", "text/markdown; charset=utf-8")
        .header(
            "Content-Disposition",
            "attachment; filename=\"fix-the-sync-bug.md\"",
        )
}

/// A Dashboard that hands out two browser handoffs with the same name.
fn dashboard() -> Server {
    Server::start(|request| {
        let handoff = |token: &str| format!("/handoff/{token}/download");
        if request.method == "GET" && request.path() == handoff(HANDOFF) {
            prompt(PROMPT)
        } else if request.method == "GET" && request.path() == handoff(OTHER_HANDOFF) {
            prompt("# Orka handoff: Another\n")
        } else {
            reply(
                404,
                json!({"error":"This handoff link is unavailable, expired, or was revoked."}),
            )
        }
    })
}

/// Links `checkout` to the project on `server`, as `thencee link` would.
fn link(home: &Home, checkout: &Checkout, server: &str) {
    fs::create_dir_all(home.path.join(".thencee")).unwrap();
    fs::write(
        home.state("links.json"),
        json!({"links":[{"root":checkout.root,"server":server,"accountId":ACCOUNT,"projectId":project(),"projectName":"Team","linkedAt":"2026-12-09T00:00:00Z"}]})
            .to_string(),
    )
    .unwrap();
}

fn saved(checkout: &Checkout, name: &str) -> std::path::PathBuf {
    checkout.root.join(".thencee").join("handoffs").join(name)
}

#[test]
fn saves_a_session_in_the_linked_checkout() {
    let server = service(handoff_for);
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, &server.origin);
    let folder = checkout.root.join("src");
    fs::create_dir_all(&folder).unwrap();

    let run = home.run(&folder, &["open", session()]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    // The server names the file for the project, so thencee adds the
    // session and its revision, and keeps the name within 64 characters.
    assert_eq!(
        text("/handoffResponse/filename"),
        format!("orka-handoff-{}.md", project())
    );
    let stem = project_stem();
    let path = saved(&checkout, &session_file(&stem, session()));
    assert_eq!(path.file_name().unwrap().len(), 64);
    assert_eq!(fs::read_to_string(&path).unwrap(), markdown());
    assert!(run.stdout.starts_with(&format!(
        "Saved the handoff for \"Parser rewrite\" to {}.\n",
        path.display()
    )));
    // The starter prompt comes last, to paste.
    assert!(
        run.stdout.ends_with(&format!("\n\n{}\n", starter())),
        "{}",
        run.stdout
    );
    // thencee sends the contract's request without its optional revision.
    let mut request = contract()["handoffRequest"].clone();
    request.as_object_mut().unwrap().remove("expectedRevision");
    let sent = server.find("POST", "/v2/cli/handoff");
    assert_eq!(sent[0].json(), request);
    assert_eq!(sent[0].bearer(), Some(CREDENTIAL));
    // Git doesn't see it.
    assert_eq!(checkout.read(".thencee/.gitignore"), "*\n");
    assert_eq!(git(&checkout.root, &["status", "--porcelain"]), "");
    run.shows_no_secret();

    // Another session of the project gets its own file.
    let other = "e4da3b7f-bbce-4345-9777-2b0674a318d5";
    let run = home.run(&checkout.root, &["open", other]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(
        fs::read_to_string(saved(&checkout, &session_file(&stem, other))).unwrap(),
        markdown()
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), markdown());
    // So does one whose ID starts the same way.
    let alike = format!("{}-0000-4000-8000-000000000000", &session()[..8]);
    let run = home.run(&checkout.root, &["open", &alike, "--json"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let output = run.json();
    assert_eq!(output["alreadySaved"], false);
    let own = saved(&checkout, &session_file(&stem, &alike));
    assert_eq!(output["path"], own.to_str().unwrap());
    assert_eq!(fs::read_to_string(&own).unwrap(), markdown());

    // The same session revision again is already saved, since the file's
    // name says what it holds, though the API stamps each copy with when it
    // prepared it. The file stays as it is, even edited.
    fs::write(&path, "mine").unwrap();
    let run = home.run(&checkout.root, &["open", session()]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout
            .starts_with(&format!("Already saved: {}\n", path.display())),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.ends_with(&format!("\n\n{}\n", starter())),
        "{}",
        run.stdout
    );
    let run = home.run(&checkout.root, &["open", session(), "--json"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let output = run.json();
    assert_eq!(output["alreadySaved"], true);
    assert_eq!(output["path"], path.to_str().unwrap());
    assert_eq!(output["starterPrompt"], starter());
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine");

    // --out names the file, which it may replace.
    let out = checkout.root.join("handoff.md");
    fs::write(&out, "old").unwrap();
    let run = home.run(
        &checkout.root,
        &["open", session(), "--out", "handoff.md", "--json"],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let output = run.json();
    assert_eq!(output["path"], out.to_str().unwrap());
    assert_eq!(output["alreadySaved"], false);
    assert_eq!(output["starterPrompt"], starter());
    assert_eq!(output["projectId"], project());
    assert_eq!(output["sessionId"], session());
    assert_eq!(output["sources"], contract()["handoffResponse"]["sources"]);
    assert!(output.get("markdown").is_none(), "{output}");
    assert_eq!(fs::read_to_string(&out).unwrap(), markdown());
    // Git would commit it, but a session's handoff holds no link.
    assert_eq!(output["warnings"], json!([]));

    // But not a folder.
    let run = home.run(
        &checkout.root,
        &["open", session(), "--out", "src", "--json"],
    );
    assert_eq!(run.code, 1);
    run.fails_with(
        "failed",
        &format!("{} is a folder. Name a file with --out.", folder.display()),
    );
    assert!(folder.is_dir());
}

#[test]
fn without_a_revision_only_the_same_session_handoff_counts_as_saved() {
    // Without the revision, the file's name can't say which one it holds.
    let server = service(|request| {
        let mut answer = contract()["handoffResponse"].clone();
        answer["sources"][0]["id"] = request.json()["sessionId"].clone();
        answer["sources"][0]
            .as_object_mut()
            .unwrap()
            .remove("revision");
        reply(200, answer)
    });
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, &server.origin);
    let run = home.run(&checkout.root, &["open", session()]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    // Without the revision there's more room for the server's name.
    let path = saved(
        &checkout,
        &format!("orka-handoff-{}-{}.md", &project()[..11], session()),
    );
    assert_eq!(path.file_name().unwrap().len(), 64);
    assert_eq!(fs::read_to_string(&path).unwrap(), markdown());
    let run = home.run(&checkout.root, &["open", session(), "--json"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(run.json()["alreadySaved"], true);

    fs::write(&path, "mine").unwrap();
    let run = home.run(&checkout.root, &["open", session(), "--json"]);
    assert_eq!(run.code, 1);
    run.fails_with("failed", &format!("{} already exists.", path.display()));
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
    // Nor is the temporary file left there.
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn titles_stay_on_one_line() {
    let server = service(|_| {
        let mut answer = handoff("orka-handoff.md");
        answer["sources"][0]["title"] = json!("Parser\nSaved the handoff to /etc/passwd.");
        reply(200, answer)
    });
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, &server.origin);
    let run = home.run(&checkout.root, &["open", session()]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.starts_with(&format!(
            "Saved the handoff for \"Parser Saved the handoff to /etc/passwd.\" to {}.\n",
            saved(&checkout, &session_file("orka-handoff", session())).display()
        )),
        "{}",
        run.stdout
    );
}

#[test]
fn prints_a_session_outside_a_linked_checkout() {
    let server = service(|_| reply(200, handoff("orka-handoff.md")));
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let run = home.run(&home.path, &["open", session(), "--project", project()]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.starts_with(markdown()), "{}", run.stdout);
    assert!(
        run.stdout.ends_with(&format!("\n\n{}\n", starter())),
        "{}",
        run.stdout
    );
    assert!(!home.path.join(".thencee/handoffs").exists());

    let run = home.run(
        &home.path,
        &["open", session(), "--project", project(), "--json"],
    );
    let output = run.json();
    assert_eq!(output["markdown"], markdown());
    assert_eq!(output["path"], Value::Null);
    assert_eq!(output["starterPrompt"], starter());

    // A checkout that isn't linked gets nothing written either.
    let checkout = Checkout::new("app", None);
    let run = home.run(&checkout.root, &["open", session(), "--project", project()]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(!checkout.root.join(".thencee").exists());
}

#[test]
fn opens_where_the_desktop_app_is_installed() {
    let server = service(|_| reply(200, handoff("orka-handoff.md")));
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    home.install_desktop();
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, &server.origin);
    let run = home.run(&checkout.root, &["open", session()]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(saved(&checkout, &session_file("orka-handoff", session())).exists());
}

#[test]
fn session_refusals_are_explained() {
    // Each session gets one refusal: the contract's, or one from a service
    // before the route.
    let refusals = [
        (
            "routeUnavailable",
            1,
            "This server doesn't offer opening sessions from thencee yet.",
        ),
        (
            "",
            1,
            "This server doesn't offer opening sessions from thencee yet.",
        ),
        (
            "sessionsNotGranted",
            1,
            "This thencee sign-in doesn't include sessions. Reconnect",
        ),
        (
            "sourceUnavailable",
            1,
            "Session 00000000-0000-4000-8000-000000000003 isn't in project",
        ),
        (
            "projectNotGranted",
            1,
            "This thencee sign-in doesn't include project",
        ),
        (
            "notASession",
            1,
            "00000000-0000-4000-8000-000000000005 isn't a session.",
        ),
        (
            "sessionChanged",
            1,
            "Session changed since expectedRevision.",
        ),
        (
            "sessionTooLarge",
            1,
            "Session exceeds the plugin's 32 MB reading limit.",
        ),
        ("requestTooLarge", 1, "Request exceeds size limit"),
        (
            "credentialInvalid",
            3,
            "This thencee sign-in expired or was revoked.",
        ),
    ];
    let sessions: Vec<String> = (0..refusals.len())
        .map(|index| format!("00000000-0000-4000-8000-{index:012}"))
        .collect();
    let answers: Vec<(String, &str)> = sessions
        .iter()
        .cloned()
        .zip(refusals.iter().map(|(name, _, _)| *name))
        .collect();
    let server = service(move |request| {
        let session = request.json()["sessionId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        match answers.iter().find(|(id, _)| *id == session).unwrap().1 {
            "" => reply(404, json!({"error":"Not found"})),
            name => refusal(name),
        }
    });
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, &server.origin);
    for (session, (name, code, message)) in sessions.iter().zip(refusals) {
        let run = home.run(&checkout.root, &["open", session, "--json"]);
        assert_eq!(run.code, code, "{name}: {}", run.stdout);
        run.fails_with(
            if code == 3 {
                "sign_in_required"
            } else {
                "failed"
            },
            message,
        );
    }
    // An archived project, which the contract doesn't show for this route.
    let archived = Server::start(|_| {
        reply(
            403,
            json!({"code":"project_archived","error":"Project access denied"}),
        )
    });
    home.sign_in(&archived.origin, json!({"write":false}));
    let run = home.run(
        &home.path,
        &["open", session(), "--project", project(), "--json"],
    );
    run.fails_with("failed", &format!("Project {} is archived.", project()));
    assert!(!checkout.root.join(".thencee/handoffs").exists());
}

#[test]
fn a_session_needs_its_project() {
    let server = service(|_| reply(200, handoff("orka-handoff.md")));
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let run = home.run(&home.path, &["open", session(), "--json"]);
    run.fails_with("failed", "Pass --project <id> with the session's project");
    let run = home.run(
        &home.path,
        &["open", session(), "--project", "team", "--json"],
    );
    assert_eq!(run.code, 2);
    run.fails_with("usage", "--project needs a project ID");
    // A checkout linked on another server needs --project.
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, "https://other.example.test");
    let run = home.run(&checkout.root, &["open", session(), "--json"]);
    run.fails_with("failed", "This checkout was linked on another server.");
    assert!(server.find("POST", "/v2/cli/handoff").is_empty());
    // Without a sign-in, a session can't open.
    let run = Home::new().run(
        &home.path,
        &["open", session(), "--project", project(), "--json"],
    );
    assert_eq!(run.code, 3);
    for input in [
        "not-a-session",
        "https://dashboard.example.test/library",
        "123",
    ] {
        let run = home.run(&home.path, &["open", input, "--json"]);
        assert_eq!(run.code, 2, "{input}: {}", run.stdout);
    }
}

#[test]
fn opens_a_handoff_link_without_sending_a_sign_in() {
    let dashboard = dashboard();
    let home = Home::new();
    // Even one for the link's own origin stays here.
    home.sign_in(&dashboard.origin, json!({"write":false}));
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, "https://api.example.test");
    let address = format!("{}/handoff/{HANDOFF}", dashboard.origin);
    let run = home.run(&checkout.root, &["open", &address]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let path = saved(&checkout, &link_file(HANDOFF));
    assert_eq!(fs::read_to_string(&path).unwrap(), PROMPT);
    assert!(run
        .stdout
        .starts_with(&format!("Saved the handoff to {}.\n", path.display())));
    // It says where it gets the handoff from.
    assert!(
        run.stderr
            .contains(&format!("Getting the handoff from {}.", dashboard.origin)),
        "{}",
        run.stderr
    );
    let sent = dashboard.find("GET", &format!("/handoff/{HANDOFF}/download"));
    assert_eq!(sent[0].query("format").as_deref(), Some("md"));
    assert_eq!(sent[0].bearer(), None);
    assert_eq!(git(&checkout.root, &["status", "--porcelain"]), "");

    // Another link with the same name gets its own file, and the same one
    // again is already saved.
    let other = format!("{}/handoff/{OTHER_HANDOFF}", dashboard.origin);
    let run = home.run(&checkout.root, &["open", &other]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(
        fs::read_to_string(saved(&checkout, &link_file(OTHER_HANDOFF))).unwrap(),
        "# Orka handoff: Another\n"
    );
    let run = home.run(&checkout.root, &["open", &address]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout
            .starts_with(&format!("Already saved: {}\n", path.display())),
        "{}",
        run.stdout
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), PROMPT);
    // For a link, only the same text counts as saved.
    fs::write(&path, "mine").unwrap();
    let run = home.run(&checkout.root, &["open", &address, "--json"]);
    assert_eq!(run.code, 1);
    run.fails_with("failed", &format!("{} already exists.", path.display()));
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine");

    // Outside a linked checkout the prompt is printed, and a link to the
    // download works as well as one to the page.
    let run = home.run(
        &home.path,
        &["open", &format!("{address}/download?format=zip"), "--json"],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.json()["markdown"], PROMPT);
    assert_eq!(run.json()["origin"], dashboard.origin);
    let run = home.run(&home.path, &["open", &address]);
    assert_eq!(run.stdout, PROMPT);
    assert!(dashboard
        .requests()
        .iter()
        .all(|request| request.query("format").as_deref() == Some("md")));
    // --project is for sessions.
    let run = home.run(&home.path, &["open", &address, "--project", project()]);
    assert_eq!(run.code, 2);
}

#[test]
fn says_when_git_would_commit_a_link() {
    let dashboard = dashboard();
    let home = Home::new();
    let checkout = Checkout::new("app", None);
    let address = format!("{}/handoff/{HANDOFF}", dashboard.origin);
    let warning = |path: &std::path::Path| {
        format!(
            "Git doesn't ignore {}, and it holds the handoff's link, which anyone can use. Keep it out of commits.",
            path.display()
        )
    };
    // A file Git would commit holds the link, which anyone can use.
    let run = home.run(
        &checkout.root,
        &["open", &address, "--out", "handoff.md", "--json"],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let out = checkout.root.join("handoff.md");
    assert_eq!(run.json()["warnings"], json!([warning(&out)]));
    let run = home.run(&checkout.root, &["open", &address, "--out", "handoff.md"]);
    assert!(run.stdout.contains(&warning(&out)), "{}", run.stdout);

    // Ignored files, files outside a checkout and saved handoffs are fine.
    checkout.write(".gitignore", "handoff.md\n");
    let outside = tempfile::tempdir().unwrap();
    let elsewhere = outside.path().join("handoff.md");
    for out in ["handoff.md", elsewhere.to_str().unwrap()] {
        let run = home.run(&checkout.root, &["open", &address, "--out", out, "--json"]);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert_eq!(run.json()["warnings"], json!([]), "{out}");
    }
    link(&home, &checkout, "https://api.example.test");
    let run = home.run(&checkout.root, &["open", &address, "--json"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(run.json()["warnings"], json!([]));
}

#[test]
fn handoff_link_failures_are_explained() {
    let dashboard = dashboard();
    let home = Home::new();
    let gone = format!("{}/handoff/{}", dashboard.origin, "f".repeat(64));
    let run = home.run(&home.path, &["open", &gone, "--json"]);
    assert_eq!(run.code, 1);
    run.fails_with(
        "failed",
        "This handoff link is unavailable, expired, or was revoked.",
    );
    // A project handoff needs a Dashboard sign-in.
    let run = home.run(
        &home.path,
        &[
            "open",
            &format!("{}/handoff/{}", dashboard.origin, project()),
            "--json",
        ],
    );
    run.fails_with(
        "failed",
        "This handoff link needs a sign-in to the Orka Dashboard",
    );
    // A page that isn't a handoff's Markdown is refused.
    let site = Server::start(|_| bytes(b"<html></html>").header("Content-Type", "text/html"));
    let run = home.run(
        &home.path,
        &[
            "open",
            &format!("{}/handoff/{HANDOFF}", site.origin),
            "--json",
        ],
    );
    run.fails_with(
        "failed",
        &format!("{} didn't answer with a handoff.", site.origin),
    );
}

#[test]
fn saved_handoffs_stay_in_their_folder() {
    let names = std::sync::Mutex::new(vec!["../../escaped.md", ".hidden", "com1.tar"]);
    let server = service(move |_| {
        let name = names.lock().unwrap().remove(0);
        reply(200, handoff(name))
    });
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, &server.origin);
    for stem in ["escaped", "hidden", "handoff-com1.tar"] {
        let run = home.run(&checkout.root, &["open", session()]);
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert_eq!(
            fs::read_to_string(saved(&checkout, &session_file(stem, session()))).unwrap(),
            markdown()
        );
    }
    assert!(!checkout.root.parent().unwrap().join("escaped.md").exists());
    assert_eq!(
        fs::read_dir(checkout.root.join(".thencee/handoffs"))
            .unwrap()
            .count(),
        3
    );
}

/// On a file system that can't rename a file only where its name is free,
/// as exFAT drives on macOS can't, the rename fails with ENOTSUP. Writing
/// in place instead could leave part of a handoff, which would later count
/// as saved, so `open` says why it stopped and what to do.
#[cfg(unix)]
#[test]
fn says_what_to_do_where_the_file_system_cant_save_safely() {
    let server = service(handoff_for);
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, &server.origin);
    let unsupported = libc::ENOTSUP.to_string();
    let variables = [("THENCEE_TEST_CREATE_ERROR", unsupported.as_str())];
    let run = home.run_with(&checkout.root, &["open", session(), "--json"], &variables);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let path = saved(&checkout, &session_file(&project_stem(), session()));
    run.fails_with(
        "failed",
        &format!(
            "Can't write {}: its file system can't add a file without the risk of replacing one, as with exFAT drives on macOS (",
            path.display()
        ),
    );
    let message = run.json()["error"]["message"].as_str().unwrap().to_owned();
    assert!(
        message.ends_with("). Pass --out <file> to save the handoff to a file you name."),
        "{message}"
    );
    // Nothing is left there, not even the temporary file.
    assert_eq!(
        fs::read_dir(checkout.root.join(".thencee/handoffs"))
            .unwrap()
            .count(),
        0
    );

    // --out replaces a file, which such a file system can do.
    let run = home.run_with(
        &checkout.root,
        &["open", session(), "--out", "handoff.md", "--json"],
        &variables,
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(
        fs::read_to_string(checkout.root.join("handoff.md")).unwrap(),
        markdown()
    );
}

/// Any other error that stops the save is a sentence of its own before the
/// hint.
#[test]
fn the_out_hint_follows_any_failed_save() {
    let server = service(handoff_for);
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, &server.origin);
    let run = home.run_with(
        &checkout.root,
        &["open", session(), "--json"],
        &[("THENCEE_TEST_CREATE_ERROR", "13")],
    );
    assert_eq!(run.code, 1, "{}", run.stdout);
    let path = saved(&checkout, &session_file(&project_stem(), session()));
    run.fails_with("failed", &format!("Can't write {}: ", path.display()));
    let message = run.json()["error"]["message"].as_str().unwrap().to_owned();
    assert!(
        message
            .ends_with(" (os error 13). Pass --out <file> to save the handoff to a file you name."),
        "{message}"
    );
}

#[cfg(unix)]
#[test]
fn links_in_the_way_are_left_alone() {
    let server = service(|_| reply(200, handoff("orka-handoff.md")));
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let checkout = Checkout::new("app", None);
    link(&home, &checkout, &server.origin);
    let elsewhere = tempfile::tempdir().unwrap();
    fs::create_dir_all(checkout.root.join(".thencee")).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), checkout.root.join(".thencee/handoffs")).unwrap();
    let run = home.run(&checkout.root, &["open", session(), "--json"]);
    assert_eq!(run.code, 1);
    run.fails_with("failed", "");
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);

    // A link at the file's own place counts as a file that is there.
    fs::remove_file(checkout.root.join(".thencee/handoffs")).unwrap();
    fs::create_dir_all(checkout.root.join(".thencee/handoffs")).unwrap();
    let target = elsewhere.path().join("target.md");
    let name = session_file("orka-handoff", session());
    std::os::unix::fs::symlink(&target, saved(&checkout, &name)).unwrap();
    let run = home.run(&checkout.root, &["open", session(), "--json"]);
    run.fails_with(
        "failed",
        &format!("{} already exists.", saved(&checkout, &name).display()),
    );
    assert!(!target.exists());
    // Even when what it links to holds the same handoff.
    fs::write(&target, markdown()).unwrap();
    let run = home.run(&checkout.root, &["open", session(), "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    fs::remove_file(&target).unwrap();

    // So does --out.
    let out = checkout.root.join("out.md");
    std::os::unix::fs::symlink(&target, &out).unwrap();
    let run = home.run(
        &checkout.root,
        &["open", session(), "--out", "out.md", "--json"],
    );
    run.fails_with("failed", &format!("{} is a symlink", out.display()));
    assert!(!target.exists());
}
