//! Linking checkouts to projects against a fake service.

// Release builds ignore THENCEE_TEST_HOME, so these tests would use your
// real ~/.thencee and keychain. They build only without --release.
#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::{json, Value};

const PROJECT: &str = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
const SOURCE: &str = "a3b2c1d0-5e6f-4a7b-8c9d-0e1f2a3b4c5d";

fn projects() -> Value {
    json!([
        {"id":PROJECT,"name":"Team","sources":[
            {"id":SOURCE,"name":"app","remoteKey":remote_key("github.com/org/app")},
            {"id":"api-source","name":"api","remoteKey":remote_key("github.com/org/api")}
        ]},
        {"id":"site-project","name":"Site","remoteKey":remote_key("github.com/org/site"),"sources":[]},
        {"id":"old-project","name":"Old","archivedAt":"2026-01-01T00:00:00Z","remoteKey":remote_key("github.com/org/app")}
    ])
}

fn service(projects: Value) -> Server {
    Server::start(move |request| match request.path() {
        "/v2/projects" => reply(200, projects.clone()),
        _ => reply(404, json!({"error":"Not found"})),
    })
}

fn signed_in(server: &Server) -> Home {
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":true}));
    home
}

#[test]
fn links_the_project_that_matches_the_remote() {
    let server = service(projects());
    let home = signed_in(&server);
    let checkout = Checkout::new("app", Some("git@github.com:Org/app.git"));
    let folder = checkout.root.join("src");
    std::fs::create_dir_all(&folder).unwrap();
    let run = home.run(&folder, &["link", "--json"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let output = run.json();
    assert_eq!(output["link"]["projectId"], PROJECT);
    assert_eq!(output["link"]["sourceId"], SOURCE);
    assert_eq!(output["link"]["root"], checkout.root.to_str().unwrap());
    assert_eq!(output["link"]["accountId"], ACCOUNT);
    assert_eq!(output["project"], json!({"id":PROJECT,"name":"Team"}));
    let links = home.read_state("links.json");
    assert_eq!(links["links"][0]["projectId"], PROJECT);
    assert_eq!(
        server.find("GET", "/v2/projects")[0].bearer(),
        Some(CREDENTIAL)
    );

    let run = home.run(&checkout.root, &["status"]);
    assert!(run
        .stdout
        .contains(&format!("{} → Team ({PROJECT})", checkout.root.display())));

    // A project's own remote key picks it too.
    let checkout = Checkout::new("site", Some("https://github.com/org/site"));
    let run = home.run(&checkout.root, &["link"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run
        .stdout
        .starts_with(&format!("Linked {} to Site.", checkout.root.display())));
}

#[test]
fn explains_when_no_project_or_several_match() {
    let mut list = projects();
    list.as_array_mut().unwrap().push(json!({"id":"fork","name":"Fork","sources":[{"id":"f","name":"app","remoteKey":remote_key("github.com/org/app")}]}));
    let server = service(list);
    let home = signed_in(&server);

    let unknown = Checkout::new("tool", Some("https://github.com/org/tool"));
    let run = home.run(&unknown.root, &["link"]);
    assert_eq!(run.code, 1);
    assert!(run
        .stderr
        .contains("No project available to this sign-in matches this checkout's Git remote."));
    assert!(
        run.stderr.contains(&format!("{PROJECT}  Team")),
        "{}",
        run.stderr
    );
    // Archived projects aren't offered.
    assert!(!run.stderr.contains("old-project"));

    // Without a remote there's nothing to match.
    let local = Checkout::new("app", None);
    let run = home.run(&local.root, &["link"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains(
            "This checkout has no Git remote, so thencee can't tell which project it belongs to. Run `thencee link --project <id>` with one of:"
        ),
        "{}",
        run.stderr
    );

    let app = Checkout::new("app", Some("https://github.com/org/app"));
    let run = home.run(&app.root, &["link"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("Several projects match this checkout."));

    let run = home.run(&app.root, &["link", "--project", PROJECT]);
    assert_eq!(run.code, 0, "{}", run.stderr);

    // A project whose repositories don't include this checkout is refused.
    let run = home.run(&unknown.root, &["link", "--project", PROJECT]);
    assert_eq!(run.code, 1);
    assert!(run
        .stderr
        .contains("This checkout doesn't match any repository in Team."));
    let run = home.run(&unknown.root, &["link", "--project", "missing", "--json"]);
    assert_eq!(run.code, 1);
    assert_eq!(run.json()["error"]["code"], "failed");
    assert!(run.json()["error"]["message"]
        .as_str()
        .unwrap()
        .starts_with("Project missing isn't available to this sign-in."));
    // An ID that may be a secret, such as a token pasted in its place,
    // isn't repeated.
    let token = format!("{}-{PROJECT}", "a".repeat(32));
    let run = home.run(&unknown.root, &["link", "--project", &token]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr
            .contains("That project isn't available to this sign-in."),
        "{}",
        run.stderr
    );
    assert!(!run.stderr.contains(&token), "{}", run.stderr);

    // Only checkouts can be linked.
    let plain = tempfile::tempdir().unwrap();
    let run = home.run(plain.path(), &["link"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("isn't inside a Git checkout"));

    // A home folder that is a Git repository is refused for what it is.
    git(&home.path, &["init", "--quiet"]);
    let notes = home.path.join("notes/deep");
    std::fs::create_dir_all(&notes).unwrap();
    for folder in [&notes, &home.path] {
        let run = home.run(folder, &["link"]);
        assert_eq!(run.code, 1);
        assert!(
            run.stderr.contains("It is your home folder."),
            "{}",
            run.stderr
        );
    }
}

#[test]
fn refuses_to_write_where_the_desktop_app_is_installed() {
    let app = if cfg!(target_os = "macos") {
        "Orka for Mac"
    } else {
        "Orka"
    };
    let server = service(projects());
    let home = signed_in(&server);
    let checkout = Checkout::new("app", Some("https://github.com/org/app"));
    // Refused before anything is sent.
    let refusal = |home: &Home| {
        let sent = server.requests().len();
        let mut messages = Vec::new();
        for command in ["link", "pull"] {
            let run = home.run(&checkout.root, &[command, "--json"]);
            assert_eq!(run.code, 4, "{command}");
            let error = run.json()["error"].clone();
            assert_eq!(error["code"], "desktop_owns_sync");
            messages.push(error["message"].as_str().unwrap().to_owned());
        }
        assert_eq!(messages[0], messages[1]);
        assert_eq!(server.requests().len(), sent);
        messages.remove(0)
    };

    // Only the data folder: it may be left over after uninstalling.
    home.install_desktop();
    // Joined part by part, as thencee joins them, so the separators match
    // on Windows.
    let data = home.path.join("data").join("com.orka.v1");
    let message = refusal(&home);
    assert_eq!(
        message,
        format!("{app}'s data folder is on this machine ({}), so thencee treats {app} as installed and won't write into folders here. If you've uninstalled {app} and don't need its data, removing that folder lets thencee write here.", data.display())
    );
    let run = home.run(&checkout.root, &["status"]);
    assert!(
        run.stdout
            .contains(&format!("{app}: its data folder is at {}", data.display())),
        "{}",
        run.stdout
    );

    // The app itself is named, without the hint.
    let installed = if cfg!(target_os = "macos") {
        home.path.join("system/Applications/Orka.app")
    } else if cfg!(windows) {
        home.path.join("data").join("Orka").join("uninstall.exe")
    } else {
        home.path.join("system/usr/bin/orka")
    };
    std::fs::create_dir_all(&installed).unwrap();
    let message = refusal(&home);
    assert_eq!(
        message,
        format!("{app} is installed on this machine ({}), so it keeps this checkout in sync. Connect the folder in the app instead; thencee won't write into folders here.", installed.display())
    );
    let run = home.run(&checkout.root, &["status"]);
    assert!(
        run.stdout
            .contains(&format!("{app}: installed ({})", installed.display())),
        "{}",
        run.stdout
    );
}

/// An answer too large to be the service's is never read whole.
#[test]
fn oversized_answers_are_refused() {
    let mut body = b"{\"pad\":\"".to_vec();
    body.resize(65 << 20, b'a');
    body.extend(b"\"}");
    let body = std::sync::Arc::new(body);
    let server = Server::start(move |_| bytes(&body));
    let home = signed_in(&server);
    let checkout = Checkout::new("app", Some("https://github.com/org/app.git"));
    let run = home.run(&checkout.root, &["link"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert_eq!(
        run.stderr,
        format!(
            "thencee: {} answered with more than 64 MiB, so thencee stopped reading.\n",
            server.origin
        )
    );
}

#[test]
fn needs_a_sign_in() {
    let home = Home::new();
    let checkout = Checkout::new("app", Some("https://github.com/org/app"));
    let run = home.run(&checkout.root, &["link", "--json"]);
    assert_eq!(run.code, 3);
    assert_eq!(run.json()["error"]["code"], "sign_in_required");
}

#[test]
fn warns_instead_of_blocking_when_git_remote_mismatches() {
    let server = service(json!([
        {
            "id": PROJECT,
            "name": "Team",
            "sources": [
                {"id": SOURCE, "name": "app", "remoteKey": remote_key("github.com/org/app")},
                {"id": "api-source", "name": "api", "remoteKey": remote_key("github.com/org/api")}
            ]
        },
        {
            "id": "solo-project",
            "name": "Solo",
            "sources": [
                {"id": "solo-source", "name": "backend", "remoteKey": remote_key("github.com/org/backend")}
            ]
        }
    ]));
    let home = signed_in(&server);

    // Folder matching a named source with a different remote warns and links.
    let named_fork = Checkout::new("app", Some("https://github.com/member/fork.git"));
    let run = home.run(&named_fork.root, &["link", "--project", PROJECT]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("Warning: this checkout's Git remote doesn't match"),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("Linked "), "{}", run.stdout);

    // Single-source project with a differently named folder and mismatched remote warns and links.
    let solo_fork = Checkout::new("my-fork", Some("https://github.com/member/other.git"));
    let run = home.run(
        &solo_fork.root,
        &["link", "--project", "solo-project", "--json"],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    let body = run.json();
    assert_eq!(body["remoteMismatch"], true);
    assert_eq!(body["link"]["remoteMismatch"], true);
    assert_eq!(body["link"]["sourceId"], "solo-source");
}
