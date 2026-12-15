//! Sign-in, status and sign-out against a fake service.

// Release builds ignore THENCEE_TEST_HOME, so these tests would use your
// real ~/.thencee and keychain. They build only without --release.
#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::{json, Value};

/// The API's own sign-in answers.
fn contract() -> Value {
    fixture("cli-login.json")
}

fn grant() -> Value {
    contract()["loginResponse"]["grant"].clone()
}

/// A service that signs `ticket`s in as `account` with `credential`,
/// answering as the API's fixture does.
fn service(account: &'static str, credential: &'static str) -> Server {
    let contract = contract();
    let mut login = contract["loginResponse"].clone();
    login["credential"] = json!(credential);
    login["accountId"] = json!(account);
    let mut status = contract["credentialStatus"].clone();
    status["accountId"] = json!(account);
    Server::start(
        move |request| match (request.method.as_str(), request.path()) {
            ("POST", "/v2/cli/login") => reply(201, login.clone()),
            ("GET", "/v2/profile") => reply(200, json!({"displayName":"Ada"})),
            ("GET", "/v2/cli/credential") => reply(200, status.clone()),
            ("DELETE", "/v2/cli/credential") => reply(200, json!({"ok":true})),
            _ => reply(404, json!({"error":"Not found"})),
        },
    )
}

#[test]
fn login_status_and_logout() {
    let home = Home::new();
    let server = service(ACCOUNT, CREDENTIAL);
    let run = home.run(
        &home.path,
        &[
            "login",
            "--ticket",
            TICKET,
            "--server",
            &server.origin,
            "--label",
            "laptop",
        ],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    run.shows_no_secret();
    assert!(run.stdout.contains(&format!(
        "Signed in to {} as Ada ({ACCOUNT})",
        server.origin
    )));
    assert!(
        run.stdout.contains(
            "Access: read-only; 2 projects; memory, instructions, plans and skills; Only me items included."
        ),
        "{}",
        run.stdout
    );

    let login = &server.find("POST", "/v2/cli/login")[0];
    assert!(!login.headers.contains_key("authorization"));
    let body = login.json();
    assert_eq!(body["ticket"], TICKET);
    assert_eq!(body["label"], "laptop");
    assert_eq!(body["platform"], std::env::consts::OS);
    assert_eq!(body["clientVersion"], env!("CARGO_PKG_VERSION"));
    assert_eq!(login.headers["x-orka-governance"], "1");

    // Tests never touch the real keychain, so the credential is in the file.
    let config = home.read_state("config.json");
    assert_eq!(config["session"]["store"], "file");
    assert_eq!(config["session"]["accountId"], ACCOUNT);
    assert!(!config.to_string().contains(CREDENTIAL));
    assert_eq!(
        home.read_state("credentials.json")["credential"],
        CREDENTIAL
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&home.state("credentials.json")), 0o600);
        assert_eq!(mode(&home.path.join(".thencee")), 0o700);
    }

    let run = home.run(&home.path, &["status", "--json"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    run.shows_no_secret();
    let status = run.json();
    assert_eq!(status["state"], "live");
    assert_eq!(status["accountId"], ACCOUNT);
    assert_eq!(status["credential"], "file");
    // The live grant can be narrower than the one at sign-in.
    assert_eq!(status["grant"], contract()["credentialStatus"]["grant"]);
    let run = home.run(&home.path, &["status"]);
    assert!(
        run.stdout.contains(
            "Access: read-only; 1 project; memory, instructions and plans; no Only me items"
        ),
        "{}",
        run.stdout
    );
    assert_eq!(
        server.find("GET", "/v2/cli/credential")[0].bearer(),
        Some(CREDENTIAL)
    );

    let run = home.run(&home.path, &["logout"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("The credential was revoked."));
    assert_eq!(
        server.find("DELETE", "/v2/cli/credential")[0].bearer(),
        Some(CREDENTIAL)
    );
    assert!(!home.state("credentials.json").exists());
    assert!(home.read_state("config.json")["session"].is_null());
    assert_eq!(home.run(&home.path, &["status"]).code, 3);
    let run = home.run(&home.path, &["status", "--json"]);
    assert_eq!(run.code, 3);
    run.fails_with("sign_in_required", "Not signed in. Ask your assistant");
}

#[test]
fn login_errors_are_explained() {
    let home = Home::new();
    let errors = &contract()["errors"];
    let api = |name: &str| {
        (
            errors[name]["status"].as_u64().unwrap() as u16,
            errors[name]["body"].clone(),
        )
    };
    let said = |name: &str| errors[name]["body"]["error"].as_str().unwrap().to_owned();
    let answers: Vec<((u16, Value), i32, String)> = vec![
        (api("invalidTicket"), 3, said("invalidTicket")),
        // A replayed ticket signed its sign-in out, and the service says so.
        (api("replayedTicket"), 3, said("replayedTicket")),
        (
            (400, json!({"code":"invalid_ticket"})),
            3,
            "That ticket is used, expired or unknown. Ask your assistant for a new one.".into(),
        ),
        // The cap on one connection's or one account's sign-ins.
        (api("signInLimit"), 1, said("signInLimit")),
        // Servers before the code say it in words.
        (
            (
                429,
                json!({"error":"This connection has 10 thencee sign-ins. Sign one out before adding another."}),
            ),
            1,
            "This connection has 10 thencee sign-ins. Sign one out before adding another. The ticket stays valid until it expires.".into(),
        ),
        (
            (429, json!({"error":"Too many"})),
            1,
            "Too many sign-ins; try again later.".into(),
        ),
        (api("cliLoginUnavailable"), 1, said("cliLoginUnavailable")),
        (
            (404, json!({"error":"Not found"})),
            1,
            "This server doesn't offer thencee sign-in: it is turned off there, or the server is too old for it.".into(),
        ),
        (api("invalidRequest"), 1, "Invalid request (HTTP 400)".into()),
    ];
    for ((status, body), code, message) in answers {
        let answer = body.clone();
        let server = Server::start(move |_| reply(status, answer.clone()));
        let run = home.run(
            &home.path,
            &["login", "--ticket", TICKET, "--server", &server.origin],
        );
        assert_eq!(run.code, code, "{body}");
        assert!(run.stderr.contains(&message), "{}", run.stderr);
        let run = home.run(
            &home.path,
            &[
                "login",
                "--ticket",
                TICKET,
                "--server",
                &server.origin,
                "--json",
            ],
        );
        assert_eq!(run.json()["error"]["message"], message);
    }
    // A malformed ticket never reaches the server.
    let run = home.run(&home.path, &["login", "--ticket", "thencee_ticket_short"]);
    assert_eq!(run.code, 2);
    // Plain http is only for localhost.
    let run = home.run(
        &home.path,
        &[
            "login",
            "--ticket",
            TICKET,
            "--server",
            "http://example.com",
        ],
    );
    assert_eq!(run.code, 2);
    assert!(!home.state("config.json").exists());
}

#[test]
fn another_account_needs_replace() {
    let home = Home::new();
    let first = service(ACCOUNT, CREDENTIAL);
    let run = home.run(
        &home.path,
        &["login", "--ticket", TICKET, "--server", &first.origin],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);

    let other = "0f1e2d3c-4b5a-4968-8776-655443322110";
    let second = service(other, OTHER_CREDENTIAL);
    let run = home.run(
        &home.path,
        &["login", "--ticket", TICKET, "--server", &second.origin],
    );
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains(&first.origin), "{}", run.stderr);
    assert!(run.stderr.contains(&second.origin), "{}", run.stderr);
    assert!(run.stderr.contains("--replace"));
    assert_eq!(
        home.read_state("config.json")["session"]["server"],
        first.origin
    );

    // Same server, different account: refused, and the new credential is revoked.
    let switched = Server::start(
        move |request| match (request.method.as_str(), request.path()) {
            ("POST", "/v2/cli/login") => reply(
                201,
                json!({"credential":OTHER_CREDENTIAL,"credentialId":"cred-2","expiresAt":"2099-01-08T18:10:00Z","accountId":other,"server":"x","grant":{"write":false}}),
            ),
            _ => reply(200, json!({})),
        },
    );
    home.move_sign_in(&switched.origin);
    let run = home.run(
        &home.path,
        &["login", "--ticket", TICKET, "--server", &switched.origin],
    );
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains(ACCOUNT) && run.stderr.contains(other));
    // The exchange spent the ticket, so the same one can't be used with --replace.
    // The command names the server, so the next ticket can't go to another.
    assert!(
        run.stderr.contains("the ticket is used up")
            && run.stderr.contains("ask your assistant for a new ticket")
            && run.stderr.contains(&format!(
                "`thencee login --ticket <ticket> --server {} --replace`",
                switched.origin
            )),
        "{}",
        run.stderr
    );
    let revoked = switched.find("DELETE", "/v2/cli/credential");
    assert_eq!(revoked[0].bearer(), Some(OTHER_CREDENTIAL));
    assert_eq!(
        home.read_state("credentials.json")["credential"],
        CREDENTIAL
    );

    // With --replace the new sign-in wins and the old credential is revoked.
    let run = home.run(
        &home.path,
        &[
            "login",
            "--ticket",
            TICKET,
            "--server",
            &switched.origin,
            "--replace",
        ],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    run.shows_no_secret();
    assert_eq!(
        home.read_state("config.json")["session"]["accountId"],
        other
    );
    assert_eq!(
        home.read_state("credentials.json")["credential"],
        OTHER_CREDENTIAL
    );
    let revoked: Vec<_> = switched
        .find("DELETE", "/v2/cli/credential")
        .into_iter()
        .filter_map(|request| request.bearer().map(str::to_owned))
        .collect();
    assert!(revoked.contains(&CREDENTIAL.to_owned()));
}

/// `login --replace` says on stderr that it is signing out the previous
/// sign-in. With stderr closed, as in a closed pipe, it still finishes.
#[test]
fn a_replace_with_stderr_closed_still_finishes() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let home = Home::new();
    let old = service(ACCOUNT, CREDENTIAL);
    let run = home.run(
        &home.path,
        &["login", "--ticket", TICKET, "--server", &old.origin],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    let new = service(ACCOUNT, OTHER_CREDENTIAL);
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut child = without_proxy(&mut Command::new(env!("CARGO_BIN_EXE_thencee")))
        .args([
            "login",
            "--ticket",
            TICKET,
            "--server",
            &new.origin,
            "--replace",
        ])
        .current_dir(&home.path)
        .env("THENCEE_TEST_HOME", &home.path)
        .env("HOME", &home.path)
        .env("XDG_CONFIG_HOME", home.path.join(".config"))
        .env_remove("THENCEE_TOKEN")
        .env_remove("THENCEE_SERVER")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(writer))
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("login --replace didn't finish within 30 seconds");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(0));
    assert_eq!(
        home.read_state("config.json")["session"]["server"],
        new.origin
    );
    let revoked: Vec<_> = old
        .find("DELETE", "/v2/cli/credential")
        .into_iter()
        .filter_map(|request| request.bearer().map(str::to_owned))
        .collect();
    assert_eq!(revoked, [CREDENTIAL]);
}

/// Ctrl-C while the old server is slow to revoke leaves the new sign-in
/// whole, so its credential never goes to the old server.
#[cfg(unix)]
#[test]
fn an_interrupted_replace_keeps_the_new_server() {
    use std::process::{Command, Stdio};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use std::time::{Duration, Instant};
    let home = Home::new();
    let contract = contract();
    let status = contract["credentialStatus"].clone();
    let asked = Arc::new(AtomicBool::new(false));
    let revoking = asked.clone();
    let old = Server::start(
        move |request| match (request.method.as_str(), request.path()) {
            ("POST", "/v2/cli/login") => {
                let mut login = contract["loginResponse"].clone();
                login["credential"] = json!(CREDENTIAL);
                login["accountId"] = json!(ACCOUNT);
                reply(201, login)
            }
            ("DELETE", "/v2/cli/credential") => {
                // An old server that is slow to answer.
                revoking.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_secs(20));
                reply(200, json!({"ok":true}))
            }
            ("GET", "/v2/cli/credential") => reply(200, status.clone()),
            _ => reply(200, json!({})),
        },
    );
    let run = home.run(
        &home.path,
        &["login", "--ticket", TICKET, "--server", &old.origin],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    let new = service(ACCOUNT, OTHER_CREDENTIAL);
    let mut child = without_proxy(&mut Command::new(env!("CARGO_BIN_EXE_thencee")))
        .args([
            "login",
            "--ticket",
            TICKET,
            "--server",
            &new.origin,
            "--replace",
        ])
        .current_dir(&home.path)
        .env("THENCEE_TEST_HOME", &home.path)
        .env("HOME", &home.path)
        .env("XDG_CONFIG_HOME", home.path.join(".config"))
        .env_remove("THENCEE_TOKEN")
        .env_remove("THENCEE_SERVER")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !asked.load(Ordering::SeqCst) {
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("login --replace never asked the old server to revoke");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(100));
    Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    child.wait().unwrap();
    // It said what it was doing when it was stopped.
    let mut said = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut said).unwrap();
    assert_eq!(
        said,
        format!("Signing out the previous sign-in on {}…\n", old.origin)
    );
    assert_eq!(
        home.read_state("config.json")["session"]["server"],
        new.origin
    );

    let run = home.run(&home.path, &["status"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains(&format!("Server: {}\n", new.origin)),
        "{}",
        run.stdout
    );
    assert!(old
        .requests()
        .iter()
        .all(|request| request.bearer() != Some(OTHER_CREDENTIAL)));
}

/// A previous sign-in whose credential can't be read can't be revoked, and
/// login says so.
#[test]
fn an_unreadable_previous_credential_is_mentioned() {
    let home = Home::new();
    let server = service(ACCOUNT, CREDENTIAL);
    let run = home.run(
        &home.path,
        &["login", "--ticket", TICKET, "--server", &server.origin],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    std::fs::write(home.state("credentials.json"), "{not json").unwrap();
    let run = home.run(
        &home.path,
        &[
            "login",
            "--ticket",
            TICKET,
            "--server",
            &server.origin,
            "--json",
        ],
    );
    assert_eq!(run.code, 0, "{}", run.stderr);
    let warnings = run.json()["warnings"].clone();
    assert!(
        warnings[0].as_str().unwrap().starts_with(&format!(
            "Couldn't read the previous sign-in's credential, so thencee couldn't revoke it on {}. It stays valid until ",
            server.origin
        )),
        "{warnings}"
    );
    assert!(server.find("DELETE", "/v2/cli/credential").is_empty());
}

/// `THENCEE_TOKEN` has nothing cached, so an unreachable server fails.
#[test]
fn a_token_and_an_unreachable_server_fail() {
    let home = Home::new();
    // Nothing listens on port 9.
    let variables = [
        ("THENCEE_TOKEN", CREDENTIAL),
        ("THENCEE_SERVER", "http://127.0.0.1:9"),
    ];
    let run = home.run_with(&home.path, &["status", "--json"], &variables);
    assert_eq!(run.code, 1, "{}", run.stdout);
    run.shows_no_secret();
    run.fails_with("failed", "Couldn't reach http://127.0.0.1:9");
    assert_eq!(run.json()["state"], "unreachable");
    assert_eq!(run.json()["signedIn"], false);
    let run = home.run_with(&home.path, &["status"], &variables);
    assert_eq!(run.code, 1);
    assert!(
        run.stdout.contains(
            "Couldn't reach http://127.0.0.1:9, so thencee couldn't check the credential in THENCEE_TOKEN.\n"
        ),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("cached"), "{}", run.stdout);
}

/// A server that answers with an error was reached: status says what it
/// answered, for `THENCEE_TOKEN` and for a stored sign-in alike.
#[test]
fn status_says_what_the_server_answered() {
    let home = Home::new();
    for (status, body, said) in [
        (500, json!({}), "answered with HTTP 500"),
        (
            404,
            json!({"error":"Not found"}),
            "answered with HTTP 404 (Not found)",
        ),
    ] {
        let server = Server::start(move |_| reply(status, body.clone()));
        let variables = [
            ("THENCEE_TOKEN", CREDENTIAL),
            ("THENCEE_SERVER", server.origin.as_str()),
        ];
        let run = home.run_with(&home.path, &["status"], &variables);
        assert_eq!(run.code, 1);
        assert!(
            run.stdout.contains(&format!(
                "{} {said}, so thencee couldn't check the credential in THENCEE_TOKEN.\n",
                server.origin
            )),
            "{}",
            run.stdout
        );
        // It answered, so it isn't called unreachable.
        let run = home.run_with(&home.path, &["status", "--json"], &variables);
        assert_eq!(run.code, 1);
        let output = run.json();
        assert_eq!(output["state"], "unchecked", "{output}");
        assert!(
            output["error"]["message"].as_str().unwrap().contains(said),
            "{output}"
        );
        home.sign_in(&server.origin, grant());
        let run = home.run(&home.path, &["status"]);
        assert_eq!(run.code, 0);
        assert!(
            run.stdout.contains(&format!(
                "{} {said}; this is the cached state from sign-in.\n",
                server.origin
            )),
            "{}",
            run.stdout
        );
    }
}

/// A sign-in answer without its account or expiry leaves no live credential
/// that nobody holds.
#[test]
fn incomplete_sign_ins_are_revoked() {
    for missing in ["accountId", "expiresAt"] {
        let home = Home::new();
        let mut answer = contract()["loginResponse"].clone();
        answer["credential"] = json!(CREDENTIAL);
        answer.as_object_mut().unwrap().remove(missing);
        let server =
            Server::start(
                move |request| match (request.method.as_str(), request.path()) {
                    ("POST", "/v2/cli/login") => reply(201, answer.clone()),
                    _ => reply(200, json!({"ok":true})),
                },
            );
        let run = home.run(
            &home.path,
            &["login", "--ticket", TICKET, "--server", &server.origin],
        );
        assert_eq!(run.code, 1, "{missing}");
        assert!(
            run.stderr.contains("left out the account or the expiry"),
            "{}",
            run.stderr
        );
        let revoked = server.find("DELETE", "/v2/cli/credential");
        assert_eq!(revoked.len(), 1, "{missing}");
        assert_eq!(revoked[0].bearer(), Some(CREDENTIAL));
        assert!(!home.state("config.json").exists());
        assert!(!home.state("credentials.json").exists());
    }
}

/// Keeps a file readable but impossible to replace, until dropped.
#[cfg(target_os = "macos")]
struct Locked(std::path::PathBuf);

#[cfg(target_os = "macos")]
impl Locked {
    fn new(path: std::path::PathBuf) -> Self {
        let status = std::process::Command::new("chflags")
            .arg("uchg")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Self(path)
    }
}

#[cfg(target_os = "macos")]
impl Drop for Locked {
    fn drop(&mut self) {
        let _ = std::process::Command::new("chflags")
            .arg("nouchg")
            .arg(&self.0)
            .status();
    }
}

/// When the new credential can't be stored, it is revoked and the old
/// sign-in keeps working. macOS can make a file impossible to replace without
/// root; other systems can't in a test.
#[cfg(target_os = "macos")]
#[test]
fn a_credential_that_cant_be_stored_is_revoked() {
    let home = Home::new();
    let server = Server::start(
        move |request| match (request.method.as_str(), request.path()) {
            ("POST", "/v2/cli/login") => {
                let mut answer = contract()["loginResponse"].clone();
                answer["credential"] = json!(OTHER_CREDENTIAL);
                answer["accountId"] = json!(ACCOUNT);
                reply(201, answer)
            }
            ("GET", "/v2/cli/credential") => {
                let mut status = contract()["credentialStatus"].clone();
                status["accountId"] = json!(ACCOUNT);
                reply(200, status)
            }
            _ => reply(200, json!({"ok":true})),
        },
    );
    home.sign_in(&server.origin, grant());
    let locked = Locked::new(home.state("credentials.json"));
    let run = home.run(
        &home.path,
        &[
            "login",
            "--ticket",
            TICKET,
            "--server",
            &server.origin,
            "--replace",
        ],
    );
    assert_eq!(run.code, 1);
    // Only the new credential was revoked.
    let revoked: Vec<_> = server
        .find("DELETE", "/v2/cli/credential")
        .iter()
        .map(|request| request.bearer().unwrap().to_owned())
        .collect();
    assert_eq!(revoked, [OTHER_CREDENTIAL]);
    assert!(
        run.stderr
            .contains("Couldn't store the new credential, so thencee signed it out again; the previous sign-in still works."),
        "{}",
        run.stderr
    );
    drop(locked);
    assert_eq!(
        home.read_state("credentials.json")["credential"],
        CREDENTIAL
    );
    let run = home.run(&home.path, &["status", "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.json()["state"], "live");
}

/// A sign-in that worked stays when only saving the name fails.
#[cfg(target_os = "macos")]
#[test]
fn a_name_that_cant_be_saved_is_a_warning() {
    use std::sync::{Arc, Mutex};
    let home = Home::new();
    let config = home.state("config.json");
    let locked: Arc<Mutex<Option<Locked>>> = Arc::default();
    let lock = locked.clone();
    let mut login = contract()["loginResponse"].clone();
    login["credential"] = json!(CREDENTIAL);
    login["accountId"] = json!(ACCOUNT);
    let server = Server::start(
        move |request| match (request.method.as_str(), request.path()) {
            ("POST", "/v2/cli/login") => reply(201, login.clone()),
            // The sign-in's settings are saved by now; saving the name fails.
            ("GET", "/v2/profile") => {
                *lock.lock().unwrap() = Some(Locked::new(config.clone()));
                reply(200, json!({"displayName":"Ada"}))
            }
            _ => reply(404, json!({"error":"Not found"})),
        },
    );
    let run = home.run(
        &home.path,
        &["login", "--ticket", TICKET, "--server", &server.origin],
    );
    drop(locked.lock().unwrap().take());
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains(
            "Note: Couldn't save your name to thencee's settings, so `thencee status` shows only your account ID: "
        ),
        "{}",
        run.stdout
    );
    assert_eq!(
        home.read_state("config.json")["session"]["accountId"],
        ACCOUNT
    );
    assert!(server.find("DELETE", "/v2/cli/credential").is_empty());
}

/// When the settings can't be saved, the new credential is revoked and the
/// previous one is put back, so the previous sign-in keeps working.
#[cfg(target_os = "macos")]
#[test]
fn a_sign_in_whose_settings_cant_be_saved_is_undone() {
    let home = Home::new();
    let server = service(ACCOUNT, OTHER_CREDENTIAL);
    home.sign_in(&server.origin, grant());
    let locked = Locked::new(home.state("config.json"));
    let run = home.run(
        &home.path,
        &[
            "login",
            "--ticket",
            TICKET,
            "--server",
            &server.origin,
            "--replace",
        ],
    );
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains(
            "Couldn't save thencee's settings, so thencee signed the new sign-in out again; the previous sign-in still works."
        ),
        "{}",
        run.stderr
    );
    drop(locked);
    assert_eq!(
        home.read_state("credentials.json")["credential"],
        CREDENTIAL
    );
    let run = home.run(&home.path, &["status", "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.json()["state"], "live");
}

/// A credential stored for another server than the settings name, as a
/// sign-in interrupted before it saved them leaves it, never goes to the
/// server the settings name.
#[test]
fn a_credential_for_another_server_is_never_sent() {
    let home = Home::new();
    let server = service(ACCOUNT, CREDENTIAL);
    home.sign_in(&server.origin, grant());
    std::fs::write(
        home.state("credentials.json"),
        json!({"credential":OTHER_CREDENTIAL,"server":"https://elsewhere.example"}).to_string(),
    )
    .unwrap();
    for command in ["status", "logout"] {
        let run = home.run(&home.path, &[command]);
        run.shows_no_secret();
        assert!(
            format!("{}{}", run.stdout, run.stderr).contains(&format!(
                "The stored thencee credential is for https://elsewhere.example, but thencee's settings name {}, so thencee didn't send it.",
                server.origin
            )),
            "{command}: {}{}",
            run.stdout,
            run.stderr
        );
        if command == "status" {
            assert_eq!(run.code, 3);
        }
    }
    assert!(server.requests().is_empty());
}

/// A credential an earlier thencee stored, without the server it is for, is
/// never sent. `status` says to sign in again; `logout` removes it and says
/// it couldn't be revoked.
#[test]
fn a_credential_from_an_earlier_thencee_is_never_sent() {
    for stored in [
        json!({"credential":OTHER_CREDENTIAL,"server":""}),
        json!({"credential":OTHER_CREDENTIAL}),
    ] {
        let home = Home::new();
        let server = service(ACCOUNT, CREDENTIAL);
        home.sign_in(&server.origin, grant());
        std::fs::write(home.state("credentials.json"), stored.to_string()).unwrap();
        let earlier = "The stored thencee credential is from an earlier thencee, which didn't store the server it is for, so thencee";
        let run = home.run(&home.path, &["status"]);
        run.shows_no_secret();
        assert_eq!(run.code, 3, "{}{}", run.stdout, run.stderr);
        assert!(
            format!("{}{}", run.stdout, run.stderr).contains(&format!(
                "{earlier} didn't send it. Sign in again. Ask your assistant for a thencee sign-in ticket"
            )),
            "{}{}",
            run.stdout,
            run.stderr
        );
        let run = home.run(&home.path, &["logout", "--json"]);
        run.shows_no_secret();
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        let warning = run.json()["warnings"][0]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(
            warning.starts_with(&format!(
                "{earlier} couldn't revoke it and removed it from this machine only. It stays valid until 1 Jan 2099 at 00:00 UTC (in "
            )) && warning.ends_with(" days) unless you sign it out in your server's connections page."),
            "{warning}"
        );
        assert!(!home.state("credentials.json").exists());
        assert!(server.requests().is_empty());
    }
}

/// Signing out with a credential stored for another server explains what
/// happened to both sign-ins, without asking you to sign in.
#[test]
fn signing_out_a_credential_for_another_server_explains_both() {
    let home = Home::new();
    let server = service(ACCOUNT, CREDENTIAL);
    home.sign_in(&server.origin, grant());
    std::fs::write(
        home.state("credentials.json"),
        json!({"credential":OTHER_CREDENTIAL,"server":"https://elsewhere.example"}).to_string(),
    )
    .unwrap();
    let run = home.run(&home.path, &["logout", "--json"]);
    run.shows_no_secret();
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let warnings = run.json()["warnings"].clone();
    let warning = warnings[0].as_str().unwrap();
    assert!(
        warning.starts_with(&format!(
            "The stored thencee credential is for https://elsewhere.example, but thencee's settings name {}, so thencee didn't send it. It was removed from this machine without being revoked; sign it out on https://elsewhere.example if you no longer use it. The sign-in on {} stays valid until ",
            server.origin, server.origin
        )),
        "{warning}"
    );
    assert!(!warning.contains("thencee login"), "{warning}");
    assert!(!home.state("credentials.json").exists());
    assert!(server.requests().is_empty());
}

#[test]
fn status_is_cached_offline_and_expired_needs_sign_in() {
    let home = Home::new();
    // Nothing listens on port 9, so the service is unreachable.
    home.sign_in("http://127.0.0.1:9", grant());
    let run = home.run(&home.path, &["status"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("cached state"), "{}", run.stdout);
    assert!(
        run.stdout.contains("read-only; 2 projects"),
        "{}",
        run.stdout
    );

    let answer = contract()["errors"]["credentialInvalid"].clone();
    let revoked = Server::start(move |_| {
        reply(
            answer["status"].as_u64().unwrap() as u16,
            answer["body"].clone(),
        )
    });
    home.sign_in(&revoked.origin, grant());
    let run = home.run(&home.path, &["status", "--json"]);
    assert_eq!(run.code, 3);
    run.fails_with(
        "sign_in_required",
        "This thencee sign-in expired or was revoked.",
    );
    let ended = run.json();
    assert_eq!(ended["state"], "revoked");
    for key in ["grant", "expiresAt", "expiresInDays"] {
        assert_eq!(ended[key], Value::Null, "{key}");
    }
    // An ended sign-in has no access or expiry to show, and the service's
    // words come with what to do.
    let run = home.run(&home.path, &["status"]);
    assert_eq!(run.code, 3);
    assert!(
        !run.stdout.contains("Access:") && !run.stdout.contains("Expires:"),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("This thencee sign-in expired or was revoked. Sign in again with a new ticket. If its Hosted MCP connection was revoked, reconnect Hosted MCP first."),
        "{}",
        run.stdout
    );

    // The server refuses a sign-in whose expiry has passed, which is expired
    // rather than revoked.
    let mut config = home.read_state("config.json");
    config["session"]["expiresAt"] = json!("2020-01-01T00:00:00Z");
    std::fs::write(home.state("config.json"), config.to_string()).unwrap();
    let run = home.run(&home.path, &["status", "--json"]);
    assert_eq!(run.code, 3);
    assert_eq!(run.json()["state"], "expired");
    run.fails_with(
        "sign_in_required",
        "This sign-in expired on 1 Jan 2020 at 00:00 UTC.",
    );

    home.move_sign_in("http://127.0.0.1:9");
    let mut config = home.read_state("config.json");
    config["session"]["expiresAt"] = json!("2020-01-01T00:00:00Z");
    std::fs::write(home.state("config.json"), config.to_string()).unwrap();
    let run = home.run(&home.path, &["status"]);
    assert_eq!(run.code, 3);
    assert!(
        run.stdout
            .contains("This sign-in expired on 1 Jan 2020 at 00:00 UTC."),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("Expires:") && !run.stdout.contains("Access:"));
    let run = home.run(&home.path, &["status", "--json"]);
    assert_eq!(run.code, 3);
    run.fails_with(
        "sign_in_required",
        "This sign-in expired on 1 Jan 2020 at 00:00 UTC.",
    );
    let ended = run.json();
    assert_eq!(ended["state"], "expired");
    for key in ["grant", "expiresAt", "expiresInDays"] {
        assert_eq!(ended[key], Value::Null, "{key}");
    }
    let run = home.run(&home.path, &["pull"]);
    assert_eq!(run.code, 3);
    assert!(
        run.stderr
            .contains("Your thencee sign-in expired on 1 Jan 2020 at 00:00 UTC. "),
        "{}",
        run.stderr
    );
    assert!(!run.stderr.contains("(expired)"));
}

/// A server can turn thencee sign-in off. The sign-in isn't over, so nothing
/// treats it as signed out, and `logout` still clears this machine.
#[test]
fn a_server_that_turned_sign_in_off_is_not_a_sign_out() {
    let home = Home::new();
    let answer = contract()["errors"]["cliLoginUnavailable"].clone();
    let server = Server::start(move |_| {
        reply(
            answer["status"].as_u64().unwrap() as u16,
            answer["body"].clone(),
        )
    });
    home.sign_in(&server.origin, grant());
    let run = home.run(&home.path, &["status", "--json"]);
    assert_eq!(run.code, 1);
    run.fails_with("failed", "This server has turned off thencee sign-in.");
    let status = run.json();
    assert_eq!(status["state"], "unavailable");
    assert_eq!(status["signedIn"], true);
    let run = home.run(&home.path, &["status"]);
    assert!(
        run.stdout
            .contains("This server has turned off thencee sign-in."),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("cached state"));
    assert!(home.state("credentials.json").exists());

    let run = home.run(&home.path, &["logout"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout.contains("This server has turned off thencee sign-in. The credential was removed from this machine only.")
            && run.stdout.contains("unless you sign it out in your server's connections page."),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("Cloud connections"));
    assert!(!home.state("credentials.json").exists());
    assert!(home.read_state("config.json")["session"].is_null());
}

#[test]
fn signing_out_an_ended_sign_in_says_so() {
    let home = Home::new();
    let server = Server::start(|_| {
        reply(
            401,
            json!({"error":"This thencee sign-in expired or was revoked. Sign in again with a new ticket.","code":"cli_credential_invalid"}),
        )
    });
    home.sign_in(&server.origin, grant());
    let run = home.run(&home.path, &["logout", "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(run.json()["alreadySignedOut"], true);
    home.sign_in(&server.origin, grant());
    let run = home.run(&home.path, &["logout"]);
    assert!(
        run.stdout
            .contains("The sign-in had already expired or been signed out."),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("was revoked"));
}

#[test]
fn status_warns_before_expiry() {
    let home = Home::new();
    // Days round up: a day and a half is 2 days.
    let expires = (chrono::Utc::now() + chrono::Duration::hours(36))
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let server = Server::start(move |_| {
        reply(
            200,
            json!({"expiresAt":expires,"accountId":ACCOUNT,"grant":{"write":false}}),
        )
    });
    home.sign_in(&server.origin, json!({"write":false}));
    let run = home.run(&home.path, &["status"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .contains("Warning: this sign-in expires in 2 days."),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains("(in 2 days)"), "{}", run.stdout);
    assert!(run.stdout.contains("read-only"));
}

#[test]
fn token_variable_overrides_the_stored_sign_in() {
    let home = Home::new();
    let server = service(ACCOUNT, CREDENTIAL);
    home.sign_in("http://127.0.0.1:9", grant());
    let run = home.run_with(
        &home.path,
        &["status", "--json"],
        &[
            ("THENCEE_TOKEN", OTHER_CREDENTIAL),
            ("THENCEE_SERVER", &server.origin),
        ],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    run.shows_no_secret();
    let status = run.json();
    assert_eq!(status["credential"], "environment");
    assert_eq!(status["server"], server.origin);
    assert_eq!(
        server.find("GET", "/v2/cli/credential")[0].bearer(),
        Some(OTHER_CREDENTIAL)
    );

    let run = home.run_with(&home.path, &["status"], &[("THENCEE_TOKEN", "nonsense")]);
    assert_eq!(run.code, 3);
    run.shows_no_secret();

    // Signed in to a self-hosted server, a token without THENCEE_SERVER is
    // never sent to Orka Cloud.
    let run = home.run_with(
        &home.path,
        &["status", "--json"],
        &[("THENCEE_TOKEN", OTHER_CREDENTIAL)],
    );
    assert_eq!(run.code, 2, "{}", run.stdout);
    run.shows_no_secret();
    let message = run.json()["error"]["message"].as_str().unwrap().to_owned();
    assert!(
        message.contains("Set THENCEE_SERVER to the server the credential is for."),
        "{message}"
    );
}

/// A failure written into a closed pipe, as in `thencee status | head -0`,
/// keeps its exit code instead of panicking.
#[test]
fn a_failure_into_a_closed_pipe_keeps_its_exit_code() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let home = Home::new();
    for json in [true, false] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let (stdout, stderr) = if json {
            (Stdio::from(writer), Stdio::null())
        } else {
            (Stdio::null(), Stdio::from(writer))
        };
        let mut child = without_proxy(&mut Command::new(env!("CARGO_BIN_EXE_thencee")))
            .args(if json {
                &["status", "--json"][..]
            } else {
                &["status"]
            })
            .current_dir(&home.path)
            .env("THENCEE_TEST_HOME", &home.path)
            .env("HOME", &home.path)
            .env("XDG_CONFIG_HOME", home.path.join(".config"))
            .env("THENCEE_TOKEN", "nonsense")
            .env_remove("THENCEE_SERVER")
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() > deadline {
                child.kill().unwrap();
                panic!("thencee status didn't finish within 30 seconds");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(status.code(), Some(3), "--json: {json}");
    }
}

/// With nothing here naming a server, `THENCEE_TOKEN` without
/// `THENCEE_SERVER` goes to Orka Cloud, and thencee says so on stderr.
#[test]
fn a_token_without_its_server_says_it_goes_to_orka_cloud() {
    let home = Home::new();
    let note = "Using Orka Cloud. Set THENCEE_SERVER for a self-hosted server.\n";
    // Requests go to a closed port on this machine, never to Orka Cloud.
    let run = |variables: &[(&str, &str)]| {
        let mut all = vec![
            ("HTTPS_PROXY", "http://127.0.0.1:9"),
            ("https_proxy", "http://127.0.0.1:9"),
            ("NO_PROXY", ""),
            ("no_proxy", ""),
        ];
        all.extend_from_slice(variables);
        let run = home.run_with(&home.path, &["status", "--json"], &all);
        run.shows_no_secret();
        run
    };
    let token = ("THENCEE_TOKEN", OTHER_CREDENTIAL);
    let found = run(&[token]);
    assert_eq!(found.stderr.matches(note).count(), 1, "{}", found.stderr);
    assert_eq!(found.json()["server"], "https://api.thencee.com");
    let server = service(ACCOUNT, CREDENTIAL);
    let found = run(&[token, ("THENCEE_SERVER", &server.origin)]);
    assert!(!found.stderr.contains(note), "{}", found.stderr);
    // Signed in to Orka Cloud, the sign-in names it already.
    home.sign_in("https://api.tryorka.ai", grant());
    let found = run(&[token]);
    assert!(!found.stderr.contains(note), "{}", found.stderr);
    assert_eq!(found.json()["server"], "https://api.tryorka.ai");
}

/// Orka Cloud's former address is still Orka Cloud: signing in again keeps
/// the address the sign-in uses, also when the command names the current
/// one, as the assistant's does. Only `--replace` with `--server` or
/// `THENCEE_SERVER` moves it.
#[test]
fn signing_in_again_keeps_the_orka_cloud_address() {
    let (former, current) = ("https://api.tryorka.ai", "https://api.thencee.com");
    let home = Home::new();
    home.sign_in(former, grant());
    let named = [("THENCEE_SERVER", current)];
    for (options, variables, reached) in [
        (&[][..], &[][..], former),
        (&["--server", current][..], &[][..], former),
        (&[][..], &named[..], former),
        (&["--replace"][..], &[][..], former),
        (&["--server", current, "--replace"][..], &[][..], current),
        (&["--replace"][..], &named[..], current),
    ] {
        let mut args = vec!["login", "--ticket", TICKET, "--json"];
        args.extend_from_slice(options);
        // The error names the address the ticket went to.
        let mut all = CLOSED_PROXY.to_vec();
        all.extend_from_slice(variables);
        let run = home.run_with(&home.path, &args, &all);
        run.fails_with("failed", &format!("Can't reach {reached}."));
    }
}
