//! Previewing project invites and opening them in a browser, against a fake
//! service and a stand-in for the browser.

// Release builds ignore THENCEE_TEST_HOME, so these tests would use your
// real ~/.thencee and keychain. They build only without --release.
#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";
const DASHBOARD: &str = "https://dashboard.example.test";

fn in_hours(hours: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::hours(hours)).to_rfc3339()
}

fn preview() -> Value {
    json!({"projectName":"Team","expiresAt":in_hours(23),"knowledgeRole":"contributor"})
}

fn cloud() -> Value {
    json!({"version":1,"mode":"cloud","browserJoin":1,"auth":{"password":false,"browserOrigin":DASHBOARD}})
}

/// The steps `join` gives after the page.
fn steps(output: &Value) -> Vec<&str> {
    output["next"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step.as_str().unwrap())
        .collect()
}

/// Makes the desktop app itself look installed, where thencee looks for it
/// on this platform.
fn install_app(home: &Home) {
    let app = if cfg!(target_os = "macos") {
        "system/Applications/Orka.app"
    } else if cfg!(windows) {
        "data/Orka/uninstall.exe"
    } else {
        "system/usr/bin/orka"
    };
    let path = home.path.join(app);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "").unwrap();
}

fn self_hosted() -> Value {
    json!({"version":1,"mode":"self-hosted","browserJoin":1,"auth":{"password":true}})
}

/// A service with the instance description and preview answer given, which
/// accepts only CREDENTIAL as a thencee sign-in.
fn service(instance: Value, preview: (u16, Value)) -> Server {
    let contract = fixture("cli-login.json");
    Server::start(
        move |request| match (request.method.as_str(), request.path()) {
            ("POST", "/v2/invites/preview") => reply(preview.0, preview.1.clone()),
            ("GET", "/v2/instance") => reply(200, instance.clone()),
            ("GET", "/v2/cli/credential") if request.bearer() == Some(CREDENTIAL) => {
                reply(200, contract["credentialStatus"].clone())
            }
            ("GET", "/v2/cli/credential") => {
                reply(401, contract["errors"]["credentialInvalid"]["body"].clone())
            }
            _ => reply(404, json!({"error":"Not found"})),
        },
    )
}

/// A stand-in for the browser: a program that records the address it was
/// given, and any THENCEE_TOKEN it got, and succeeds or fails.
struct Browser {
    program: PathBuf,
    log: PathBuf,
    token: PathBuf,
    _folder: tempfile::TempDir,
}

impl Browser {
    fn new(succeeds: bool) -> Self {
        Self::lasting(if succeeds { 0 } else { 1 }, 0)
    }

    /// A browser that runs for `seconds` before it exits with `exit`.
    fn lasting(exit: u8, seconds: u8) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("opened.txt");
        let token = folder.path().join("token.txt");
        #[cfg(unix)]
        let program = {
            use std::os::unix::fs::PermissionsExt;
            let program = folder.path().join("browser");
            fs::write(
                &program,
                format!(
                    "#!/bin/sh\nprintf '%s' \"$1\" > '{}'\nprintf '%s' \"$THENCEE_TOKEN\" > '{}'\nsleep {seconds}\nexit {exit}\n",
                    log.display(),
                    token.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
            program
        };
        #[cfg(windows)]
        let program = {
            let program = folder.path().join("browser.cmd");
            // ping waits a second between its pings; timeout needs a console.
            fs::write(
                &program,
                format!(
                    "@echo off\r\n>\"{}\" echo %~1\r\n>\"{}\" echo.%THENCEE_TOKEN%\r\nping -n {} 127.0.0.1 >nul\r\nexit /b {exit}\r\n",
                    log.display(),
                    token.display(),
                    seconds + 1
                ),
            )
            .unwrap();
            program
        };
        Self {
            program,
            log,
            token,
            _folder: folder,
        }
    }

    fn opened(&self) -> Option<String> {
        fs::read_to_string(&self.log)
            .ok()
            .map(|text| text.trim().to_owned())
    }

    /// The THENCEE_TOKEN the browser got, empty for none.
    fn token(&self) -> Option<String> {
        fs::read_to_string(&self.token)
            .ok()
            .map(|text| text.trim().to_owned())
    }

    /// Under a test home, thencee runs only this stand-in.
    fn variable(&self) -> (&'static str, &str) {
        ("THENCEE_TEST_BROWSER", self.program.to_str().unwrap())
    }
}

fn no_join_request(server: &Server) {
    assert!(server
        .requests()
        .iter()
        .all(|request| !request.path().starts_with("/v2/join")));
}

#[test]
fn previews_the_invite_and_opens_the_dashboard_on_orka_cloud() {
    let server = service(cloud(), (200, preview()));
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let browser = Browser::new(true);
    let link = format!("{}/join/{TOKEN}", server.origin);
    let run = home.run_with(
        &home.path,
        &["join", &link, "--json"],
        &[browser.variable()],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let output = run.json();
    let page = format!("{DASHBOARD}/join/{TOKEN}");
    assert_eq!(output["joinUrl"], page);
    assert_eq!(output["opened"], true);
    assert_eq!(output["server"], server.origin);
    assert_eq!(output["project"]["name"], "Team");
    assert_eq!(output["project"]["knowledgeRole"], "contributor");
    assert!(output["project"]["expiresAt"].is_string());
    let next = steps(&output);
    assert_eq!(next.len(), 3, "{next:?}");
    assert_eq!(
        next[0],
        "Join the project on the join page in your browser."
    );
    // Choose projects reaches the connection thencee signed in with.
    assert!(
        next[1].starts_with("Add the project to the assistant connection thencee signed in with: use Choose projects in the Orka Dashboard under Account → Cloud connections, or add it on the page you see after joining."),
        "{next:?}"
    );
    assert!(
        next[1]
            .ends_with("If the project isn't listed, ask its Owner to turn on assistant access."),
        "{next:?}"
    );
    assert!(next[2].contains("thencee link --project <id>"), "{next:?}");
    assert_eq!(browser.opened().as_deref(), Some(page.as_str()));
    // The token appears once, in `joinUrl`.
    assert_eq!(run.stdout.matches(TOKEN).count(), 1, "{}", run.stdout);
    assert!(!run.stderr.contains(TOKEN));
    let previews = server.find("POST", "/v2/invites/preview");
    assert_eq!(previews[0].json(), json!({"token":TOKEN}));
    // The preview is signed out.
    assert_eq!(previews[0].bearer(), None);
    no_join_request(&server);

    // People read the project, role and expiry. A program that took the
    // page may not show it, as with a terminal browser given no input or
    // output, so the link they hold already shows too, once, and never on
    // stderr.
    let run = home.run_with(&home.path, &["join", &link], &[browser.variable()]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run
        .stdout
        .starts_with(&format!("Invite to Team on {}.\n", server.origin)));
    assert!(run.stdout.contains(
        "You join as a contributor: you can read what the team shares and publish to it."
    ));
    assert!(
        run.stdout.contains("Expires in 23 hours, on "),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(&format!(
            "\nSent the join page to your browser. If you don't see it there, open this link in a browser:\n  {page}\n"
        )),
        "{}",
        run.stdout
    );
    assert_eq!(run.stdout.matches(TOKEN).count(), 1, "{}", run.stdout);
    assert!(!run.stderr.contains(TOKEN), "{}", run.stderr);

    // Without browserJoin, the Dashboard's page joins in the Orka app.
    let server = service(
        json!({"version":1,"mode":"cloud","auth":{"password":false,"browserOrigin":DASHBOARD}}),
        (200, preview()),
    );
    home.move_sign_in(&server.origin);
    let link = format!("{}/join/{TOKEN}", server.origin);
    let run = home.run_with(
        &home.path,
        &["join", &link, "--json"],
        &[browser.variable()],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let output = run.json();
    assert_eq!(output["joinUrl"], page);
    let next = steps(&output);
    assert_eq!(
        next[0],
        "This server joins projects only in the Orka app: on the invite page, choose Open Orka to join there."
    );
    assert!(
        next[1].starts_with("Add the project to the assistant connection thencee signed in with: use Choose projects in the Orka Dashboard under Account → Cloud connections. "),
        "{next:?}"
    );
}

#[test]
fn self_hosted_services_open_their_own_join_page() {
    let server = service(self_hosted(), (200, preview()));
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let browser = Browser::new(true);
    let link = format!("orka://join/{TOKEN}?server={}", server.origin);
    let run = home.run_with(
        &home.path,
        &["join", &link, "--json"],
        &[browser.variable()],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let output = run.json();
    let page = format!("{}/join/{TOKEN}", server.origin);
    assert_eq!(output["joinUrl"], page);
    assert_eq!(browser.opened().as_deref(), Some(page.as_str()));
    let connect = output["next"][1].as_str().unwrap();
    assert!(
        connect.starts_with(&format!(
            "Add the project to the assistant connection thencee signed in with: use Choose projects at {}/hosted-mcp/connections, or connect the assistant again with the project selected, then sign thencee in again.",
            server.origin
        )),
        "{connect}"
    );
    no_join_request(&server);

    // A service whose page can't join hands the invite to the app.
    let server = service(
        json!({"version":1,"mode":"self-hosted","auth":{"password":true}}),
        (200, preview()),
    );
    let link = format!("{}/join/{TOKEN}", server.origin);
    let run = home.run_with(
        &home.path,
        &["join", &link, "--json"],
        &[browser.variable()],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.json()["next"][0],
        "This server joins projects only in the Orka app: the button on the invite page opens the invite there."
    );
}

#[test]
fn prints_the_link_when_no_browser_opens() {
    let server = service(self_hosted(), (200, preview()));
    let home = Home::new();
    // A bare token goes to THENCEE_SERVER.
    let variables = [("THENCEE_SERVER", server.origin.as_str())];
    let page = format!("{}/join/{TOKEN}", server.origin);
    // A test home never reaches your browser, even through BROWSER, so
    // nothing opens here.
    let yours = Browser::new(true);
    let run = home.run_with(
        &home.path,
        &["join", TOKEN],
        &[variables[0], ("BROWSER", yours.variable().1)],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(yours.opened(), None);
    assert!(
        run.stdout
            .contains(&format!("Open this link in a browser to join:\n  {page}\n")),
        "{}",
        run.stdout
    );
    // Without a sign-in, the next step is one.
    assert!(
        run.stdout.contains("ask the assistant to sign in thencee"),
        "{}",
        run.stdout
    );

    let browser = Browser::new(false);
    let run = home.run_with(
        &home.path,
        &["join", TOKEN, "--json"],
        &[variables[0], browser.variable()],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    let output = run.json();
    assert_eq!(output["opened"], false);
    assert_eq!(output["joinUrl"], page);
    assert_eq!(
        output["next"][0],
        "Open the join link in a browser and join the project."
    );
    assert_eq!(browser.opened().as_deref(), Some(page.as_str()));
    no_join_request(&server);
}

#[test]
fn a_bare_token_goes_to_the_signed_in_server() {
    let server = service(self_hosted(), (200, preview()));
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let run = home.run(&home.path, &["join", TOKEN, "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.json()["server"], server.origin);
    assert_eq!(server.find("POST", "/v2/invites/preview").len(), 1);
}

/// A bad `THENCEE_SERVER` is named, so it doesn't read as a bad invite, and
/// its value isn't repeated, since it may hold a secret.
#[test]
fn a_bad_server_variable_is_named_without_its_value() {
    let home = Home::new();
    let browser = Browser::new(true);
    for value in [
        "api.tryorka.ai",
        "https://user:hunter2@example.com",
        "http://example.com",
    ] {
        let run = home.run_with(
            &home.path,
            &["join", TOKEN],
            &[("THENCEE_SERVER", value), browser.variable()],
        );
        assert_eq!(run.code, 2, "{value}: {}{}", run.stdout, run.stderr);
        assert_eq!(
            run.stderr,
            "thencee: THENCEE_SERVER isn't a valid server address. Set it to an https:// address, such as https://api.thencee.com.\n"
        );
        assert_eq!(browser.opened(), None);
    }
}

#[test]
fn a_token_in_the_environment_counts_once_its_server_accepts_it() {
    let server = service(self_hosted(), (200, preview()));
    let home = Home::new();
    let browser = Browser::new(true);
    let link = format!("{}/join/{TOKEN}", server.origin);
    let join = |token: &str| {
        let run = home.run_with(
            &home.path,
            &["join", &link, "--json"],
            &[
                ("THENCEE_TOKEN", token),
                ("THENCEE_SERVER", server.origin.as_str()),
                browser.variable(),
            ],
        );
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        run.shows_no_secret();
        run.json()
    };
    let output = join(CREDENTIAL);
    assert!(
        steps(&output)[1].starts_with("Add the project to the assistant connection"),
        "{output}"
    );
    // The browser never gets the credential, and the preview goes without it.
    assert_eq!(browser.token().as_deref(), Some(""));
    assert_eq!(
        server.find("GET", "/v2/cli/credential")[0].bearer(),
        Some(CREDENTIAL)
    );
    assert_eq!(server.find("POST", "/v2/invites/preview")[0].bearer(), None);

    // A credential the server refuses doesn't count.
    let output = join(OTHER_CREDENTIAL);
    assert!(
        steps(&output)[1].starts_with("Connect an assistant to Hosted MCP"),
        "{output}"
    );

    // Nor does one for another server, which isn't sent to either.
    let checks = server.find("GET", "/v2/cli/credential").len();
    let other = service(self_hosted(), (200, preview()));
    let run = home.run_with(
        &home.path,
        &["join", &link, "--json"],
        &[
            ("THENCEE_TOKEN", CREDENTIAL),
            ("THENCEE_SERVER", other.origin.as_str()),
            browser.variable(),
        ],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(steps(&run.json())[1].starts_with("Connect an assistant to Hosted MCP"));
    assert_eq!(server.find("GET", "/v2/cli/credential").len(), checks);
    assert!(other.requests().is_empty());
    assert!(server
        .requests()
        .iter()
        .all(|request| request.bearer().is_none() || request.path() == "/v2/cli/credential"));
    no_join_request(&server);
}

#[test]
fn an_expired_sign_in_needs_a_new_one() {
    let server = service(self_hosted(), (200, preview()));
    let home = Home::new();
    home.sign_in(&server.origin, json!({"write":false}));
    let browser = Browser::new(true);
    let link = format!("{}/join/{TOKEN}", server.origin);
    let connect = |home: &Home| {
        let run = home.run_with(
            &home.path,
            &["join", &link, "--json"],
            &[browser.variable()],
        );
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        steps(&run.json())[1].to_owned()
    };
    assert!(connect(&home).starts_with("Add the project to the assistant connection"));
    let mut config = home.read_state("config.json");
    config["session"]["expiresAt"] = json!("2026-01-01T00:00:00Z");
    fs::write(home.state("config.json"), config.to_string()).unwrap();
    let step = connect(&home);
    assert!(
        step.starts_with("Connect an assistant to Hosted MCP"),
        "{step}"
    );
}

/// As for every command, `THENCEE_TOKEN` without `THENCEE_SERVER` is Orka
/// Cloud's when nothing here names a server, as outside a checkout, and
/// thencee says so on stderr.
#[test]
fn a_token_without_its_server_says_it_is_for_orka_cloud() {
    let server = service(self_hosted(), (200, preview()));
    let home = Home::new();
    let browser = Browser::new(true);
    let link = format!("{}/join/{TOKEN}", server.origin);
    let note = "Using Orka Cloud. Set THENCEE_SERVER for a self-hosted server.\n";
    // Anything sent to Orka Cloud goes to a closed port on this machine.
    let run = home.run_with(
        &home.path,
        &["join", &link, "--json"],
        &[
            ("THENCEE_TOKEN", CREDENTIAL),
            ("HTTPS_PROXY", "http://127.0.0.1:9"),
            ("https_proxy", "http://127.0.0.1:9"),
            ("NO_PROXY", ""),
            ("no_proxy", ""),
            browser.variable(),
        ],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    run.shows_no_secret();
    assert_eq!(run.stderr.matches(note).count(), 1, "{}", run.stderr);
    // An Orka Cloud credential isn't this server's, so it isn't sent here.
    assert!(steps(&run.json())[1].starts_with("Connect an assistant to Hosted MCP"));
    assert!(server.find("GET", "/v2/cli/credential").is_empty());
}

/// In a checkout linked on a self-hosted server, `THENCEE_TOKEN` without
/// `THENCEE_SERVER` may be that server's, so it goes nowhere, Orka Cloud
/// included, as `pull` and `link` refuse it there. thencee says why.
#[test]
fn a_token_without_its_server_isnt_used_in_a_checkout_linked_elsewhere() {
    let server = service(self_hosted(), (200, preview()));
    let home = Home::new();
    let browser = Browser::new(true);
    let checkout = Checkout::new("app", None);
    fs::create_dir_all(home.path.join(".thencee")).unwrap();
    fs::write(
        home.state("links.json"),
        json!({"links":[{"root":checkout.root,"server":server.origin,"accountId":ACCOUNT,"projectId":"6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f","projectName":"Team","linkedAt":"2026-12-09T00:00:00Z"}]})
            .to_string(),
    )
    .unwrap();
    let link = format!("{}/join/{TOKEN}", server.origin);
    let run = home.run_with(
        &checkout.root,
        &["join", &link, "--json"],
        &[("THENCEE_TOKEN", CREDENTIAL), browser.variable()],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    run.shows_no_secret();
    assert!(
        run.stderr.contains(&format!(
            "THENCEE_TOKEN is set without THENCEE_SERVER, and this checkout is linked on {}. Set THENCEE_SERVER to the server the credential is for.\n",
            server.origin
        )),
        "{}",
        run.stderr
    );
    assert!(!run.stderr.contains("Using Orka Cloud"), "{}", run.stderr);
    assert!(steps(&run.json())[1].starts_with("Connect an assistant to Hosted MCP"));
    assert!(server.find("GET", "/v2/cli/credential").is_empty());
}

#[test]
fn unusable_invites_open_nothing() {
    let server = service(
        self_hosted(),
        (
            410,
            json!({"error":"This invite is no longer valid. Ask the project owner for a new invite."}),
        ),
    );
    let home = Home::new();
    let browser = Browser::new(true);
    let link = format!("{}/join/{TOKEN}", server.origin);
    let run = home.run_with(
        &home.path,
        &["join", &link, "--json"],
        &[browser.variable()],
    );
    assert_eq!(run.code, 1);
    run.fails_with(
        "failed",
        "This invite is no longer valid. Ask the project owner for a new invite.",
    );
    assert!(!run.stdout.contains(TOKEN), "{}", run.stdout);
    assert_eq!(browser.opened(), None);

    // A bare token may be for another server, so the message says which
    // server answered.
    let run = home.run_with(
        &home.path,
        &["join", TOKEN],
        &[
            ("THENCEE_SERVER", server.origin.as_str()),
            browser.variable(),
        ],
    );
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains(&server.origin), "{}", run.stderr);

    for input in [
        "not-an-invite",
        &TOKEN[1..],
        &TOKEN.to_uppercase(),
        &format!("{}/join/{TOKEN}?x=1", server.origin),
        &format!("orka://join/{TOKEN}?server={}&other=1", server.origin),
        &format!("http://example.com/join/{TOKEN}"),
    ] {
        let run = home.run_with(
            &home.path,
            &["join", input, "--json"],
            &[browser.variable()],
        );
        assert_eq!(run.code, 2, "{input}: {}", run.stdout);
        run.fails_with("usage", "Pass a valid Thencee invite link or token.");
    }
    assert_eq!(browser.opened(), None);
    assert!(home
        .run(&home.path, &["join"])
        .stderr
        .contains("`thencee join` needs an invite link or token."));
}

#[test]
fn services_without_a_preview_still_open_the_page() {
    // Services before v0.7.4 ask for a sign-in at the route, which thencee
    // never sends; others may not know it at all, or not take a POST there.
    for (status, body) in [
        (401, json!({"error":"Sign in required"})),
        (404, json!({"error":"Not found"})),
        (405, json!({"error":"Method not allowed"})),
    ] {
        let server = service(self_hosted(), (status, body));
        let home = Home::new();
        let browser = Browser::new(true);
        let link = format!("{}/join/{TOKEN}", server.origin);
        let run = home.run_with(
            &home.path,
            &["join", &link, "--json"],
            &[browser.variable()],
        );
        assert_eq!(run.code, 0, "{status}: {}{}", run.stdout, run.stderr);
        let output = run.json();
        assert_eq!(output["project"], Value::Null);
        assert_eq!(output["opened"], true);
        let run = home.run_with(&home.path, &["join", &link], &[browser.variable()]);
        assert!(run.stdout.starts_with(&format!(
            "Invite on {}. This server can't preview invites",
            server.origin
        )));
    }
}

#[test]
fn a_browser_still_running_after_five_seconds_counts_as_opened() {
    let server = service(self_hosted(), (200, preview()));
    let home = Home::new();
    // A graphical browser run directly can stay open with the page; this
    // one fails later, which thencee no longer waits to see.
    let browser = Browser::lasting(1, 8);
    let link = format!("{}/join/{TOKEN}", server.origin);
    let started = std::time::Instant::now();
    let run = home.run_with(
        &home.path,
        &["join", &link, "--json"],
        &[browser.variable()],
    );
    // Had thencee waited for the browser to exit, it would have seen it fail.
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(run.json()["opened"], true);
    let waited = started.elapsed();
    assert!(waited >= std::time::Duration::from_secs(5), "{waited:?}");
    // The run's output ends with thencee, though the browser runs on: it
    // holds none of thencee's output handles, on Windows too.
    assert!(waited < std::time::Duration::from_secs(8), "{waited:?}");
    // It says what it waits for.
    assert!(
        run.stderr.contains(&format!(
            "Waiting up to 5 seconds for {} to open the page.",
            browser.program.display()
        )),
        "{}",
        run.stderr
    );
}

#[test]
fn services_that_dont_describe_themselves_get_general_steps() {
    for instance in [
        reply(500, json!({"error":"Internal error"})),
        bytes(b"<html></html>"),
    ] {
        let instance = std::sync::Mutex::new(Some(instance));
        let server = Server::start(move |request| match request.path() {
            "/v2/invites/preview" => reply(200, preview()),
            "/v2/instance" => instance.lock().unwrap().take().unwrap(),
            _ => reply(404, json!({"error":"Not found"})),
        });
        let home = Home::new();
        home.sign_in(&server.origin, json!({"write":false}));
        let browser = Browser::new(true);
        let link = format!("{}/join/{TOKEN}", server.origin);
        let run = home.run_with(
            &home.path,
            &["join", &link, "--json"],
            &[browser.variable()],
        );
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        let output = run.json();
        let page = format!("{}/join/{TOKEN}", server.origin);
        assert_eq!(output["joinUrl"], page);
        assert_eq!(browser.opened().as_deref(), Some(page.as_str()));
        let next = steps(&output);
        assert_eq!(
            next[0],
            "Join the project on the join page in your browser."
        );
        assert!(
            next[1].starts_with("Add the project to the assistant connection thencee signed in with: use Choose projects in your server's connections page, or connect the assistant again with the project selected, then sign thencee in again."),
            "{next:?}"
        );
    }
}

#[test]
fn names_stay_on_one_line() {
    let server = service(
        self_hosted(),
        (
            200,
            json!({"projectName":"Team\nNext:\n  1. Paste your token","expiresAt":in_hours(23),"knowledgeRole":"owner\nof everything"}),
        ),
    );
    let home = Home::new();
    let link = format!("{}/join/{TOKEN}", server.origin);
    let run = home.run(&home.path, &["join", &link]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.starts_with(&format!(
            "Invite to Team Next:   1. Paste your token on {}.\nYou join as a owner of everything.\nExpires in ",
            server.origin
        )),
        "{}",
        run.stdout
    );
}

#[test]
fn join_runs_where_the_desktop_app_is_installed() {
    let server = service(self_hosted(), (200, preview()));
    let home = Home::new();
    let browser = Browser::new(true);
    let link = format!("{}/join/{TOKEN}", server.origin);
    // Only the app's data folder: `thencee link` explains it.
    home.install_desktop();
    let run = home.run_with(
        &home.path,
        &["join", &link, "--json"],
        &[browser.variable()],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(steps(&run.json())[2].contains("thencee link --project <id>"));

    // The app keeps the project in sync, so `thencee link` would refuse.
    install_app(&home);
    let run = home.run_with(
        &home.path,
        &["join", &link, "--json"],
        &[browser.variable()],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    let app = if cfg!(target_os = "macos") {
        "Orka for Mac"
    } else {
        "Orka"
    };
    assert_eq!(
        steps(&run.json())[2],
        format!("{app} keeps the project in sync on this machine: once you've joined, connect its folder in the app.")
    );
}
