#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::json;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

const PROJECT: &str = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
const REMOVED: &str = "d9aa01ef-ebca-4647-b1ae-23fb46214df8";
const DEVICE: &str = "6fd621bd-5551-40d4-87a8-f8cedfb8d2cf";
const CONNECTION: &str = "088d6608-5042-4336-9ed1-d2857748b4f0";

fn setup(home: &Home, server: &str) {
    setup_for(
        home,
        server,
        std::path::Path::new(env!("CARGO_BIN_EXE_thencee")),
    );
}

/// What `thencee daemon enable` saves, for a scheduler that runs `binary`.
fn setup_for(home: &Home, server: &str, binary: &std::path::Path) {
    let file = home.state("daemon/setup.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(
        file,
        json!({
            "server":server,"account":ACCOUNT,"device":DEVICE,
            "binary":canonical(binary),
        })
        .to_string(),
    )
    .unwrap();
}

#[test]
fn scheduled_sync_retries_failures_inside_the_live_grant_and_uses_the_saved_sign_in() {
    let attempts = Arc::new(AtomicUsize::new(0));
    let server = Server::start(move |request| {
        assert_eq!(request.bearer(), Some(CREDENTIAL));
        match request.path() {
            "/v2/projects" => reply(
                200,
                json!([
                    {"id":PROJECT,"name":"Work","role":"owner","sources":[]},
                    {"id":REMOVED,"name":"Removed","role":"owner","sources":[]}
                ]),
            ),
            "/v2/cli/credential" => reply(
                200,
                json!({"accountId":ACCOUNT,"grant":{"projectIds":[PROJECT]}}),
            ),
            "/v2/sync/pull" => {
                assert_eq!(request.query("projectId").as_deref(), Some(PROJECT));
                if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                    reply(503, json!({"error":"Try again"}))
                } else {
                    reply(200, json!({"events":[]}))
                }
            }
            "/v2/instance" => reply(200, json!({})),
            _ => reply(404, json!({"error":"Unexpected request"})),
        }
    });
    let home = Home::new();
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT,REMOVED]}));
    let checkout = Checkout::new("work", None);
    let outside_grant = Checkout::new("removed", None);
    for (root, project) in [(&checkout.root, PROJECT), (&outside_grant.root, REMOVED)] {
        let link = home.run(root, &["link", "--project", project]);
        assert_eq!(link.code, 0, "{}{}", link.stdout, link.stderr);
    }
    setup(&home, &server.origin);

    let failed = home.run_with(
        &home.path,
        &["daemon", "run", "--json"],
        &[
            ("THENCEE_TOKEN", OTHER_CREDENTIAL),
            ("THENCEE_SERVER", "not-a-url"),
        ],
    );
    assert_eq!(failed.code, 1, "{}{}", failed.stdout, failed.stderr);
    assert_eq!(failed.json()["projects"][0]["outcome"], "failed");
    assert!(!checkout.root.join(".thencee/memory/index.md").exists());

    let retried = home.run(&home.path, &["daemon", "run", "--json"]);
    assert_eq!(retried.code, 0, "{}{}", retried.stdout, retried.stderr);
    assert_eq!(retried.json()["projects"].as_array().unwrap().len(), 1);
    assert!(checkout.root.join(".thencee/memory/index.md").is_file());
    assert!(!outside_grant.root.join(".thencee/memory/index.md").exists());
    assert_eq!(
        home.read_state("daemon/last-run.json")["outcome"],
        "finished"
    );

    home.install_desktop();
    let requests = server.requests().len();
    let paused = home.run(&home.path, &["daemon", "run", "--json"]);
    assert_eq!(paused.code, 4);
    assert_eq!(paused.json()["error"]["code"], "desktop_owns_sync");
    assert_eq!(server.requests().len(), requests);
}

#[test]
fn a_pass_stops_when_a_newer_thencee_is_pinned_so_the_scheduler_starts_that_one() {
    let home = Home::new();
    let pinned_once = Arc::new(AtomicUsize::new(0));
    let server = Server::start({
        let home = home.path.clone();
        let pinned_once = pinned_once.clone();
        move |request| match request.path() {
            "/v2/projects" => reply(
                200,
                json!([
                    {"id":PROJECT,"name":"Work","role":"owner","sources":[]},
                    {"id":REMOVED,"name":"Other","role":"owner","sources":[]}
                ]),
            ),
            "/v2/cli/credential" => reply(
                200,
                json!({"accountId":ACCOUNT,"grant":{"projectIds":[PROJECT,REMOVED]}}),
            ),
            "/v2/sync/pull" => {
                // npm runs a newer thencee while the first checkout syncs.
                if pinned_once.fetch_add(1, Ordering::Relaxed) == 0 {
                    let newer = std::process::Command::new(env!("CARGO_BIN_EXE_thencee"))
                        .args(["install", "--force"])
                        .env("THENCEE_TEST_HOME", &home)
                        .env("HOME", &home)
                        .env("THENCEE_TEST_VERSION", "9.0.0")
                        .env_remove("THENCEE_LAUNCHER")
                        .output()
                        .unwrap();
                    assert!(newer.status.success(), "{newer:?}");
                }
                reply(200, json!({"events":[]}))
            }
            "/v2/instance" => reply(200, json!({})),
            _ => reply(404, json!({"error":"Unexpected request"})),
        }
    });
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT,REMOVED]}));
    let first = Checkout::new("first", None);
    let second = Checkout::new("second", None);
    for (root, project) in [(&first.root, PROJECT), (&second.root, REMOVED)] {
        let link = home.run(root, &["link", "--project", project]);
        assert_eq!(link.code, 0, "{}{}", link.stdout, link.stderr);
    }
    let pinned = home.run(&home.path, &["install"]);
    assert_eq!(pinned.code, 0, "{}{}", pinned.stdout, pinned.stderr);
    setup_for(&home, &server.origin, &home.pinned());

    // The scheduler runs the pinned copy. It stops before the next checkout
    // with code 7, which systemd counts as a success; each scheduler starts
    // it again at its next interval, on the new copy.
    let stopped = home.run_program(&home.pinned(), &["daemon", "run", "--json"], &[]);
    assert_eq!(stopped.code, 7, "{}{}", stopped.stdout, stopped.stderr);
    let json = stopped.json();
    assert_eq!(json["outcome"], "updated");
    assert_eq!(json["error"]["code"], "updated");
    assert_eq!(json["projects"].as_array().unwrap().len(), 1);
    assert_eq!(json["projects"][0]["outcome"], "synced");
    assert_eq!(
        home.read_state("daemon/last-run.json")["outcome"],
        "updated"
    );
    assert_eq!(
        home.read_state("bin/version.json")["thencee"]["version"],
        "9.0.0"
    );
    let synced = |checkout: &Checkout| checkout.root.join(".thencee/memory/index.md").is_file();
    assert!(synced(&first) != synced(&second));

    // The next start runs the new copy, which syncs every checkout.
    let next = home.run_program(&home.pinned(), &["daemon", "run", "--json"], &[]);
    assert_eq!(next.code, 0, "{}{}", next.stdout, next.stderr);
    assert_eq!(next.json()["projects"].as_array().unwrap().len(), 2);
    assert!(synced(&first) && synced(&second));
}

/// A pinned engine that waits for another sync stops waiting once another
/// copy lands, as the desktop app's engine does for an update, and the pass
/// stops with it, so the scheduler starts the new copy.
#[cfg(unix)]
#[test]
fn a_pass_stops_when_the_pinned_engine_makes_way_for_a_newer_copy() {
    use std::os::unix::fs::PermissionsExt;
    let server = Server::start(|request| match request.path() {
        "/v2/projects" => reply(
            200,
            json!([{"id":PROJECT,"name":"Work","role":"owner","sources":[]}]),
        ),
        // What a full sync needs.
        "/v2/cli/credential" => reply(
            200,
            json!({"accountId":ACCOUNT,"grant":{"projectIds":[PROJECT],"connectionId":CONNECTION,
                "write":true,"personal":true,"kinds":["memory","skill","session","plan"]}}),
        ),
        "/v2/instance" => reply(200, json!({})),
        _ => reply(404, json!({"error":"Unexpected request"})),
    });
    let home = Home::new();
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT]}));
    let checkout = Checkout::new("full", None);
    link_checkout(&home, &checkout.root);
    let pinned = home.run(&home.path, &["install"]);
    assert_eq!(pinned.code, 0, "{}{}", pinned.stdout, pinned.stderr);
    // The engine beside the pinned copy: another copy lands while it waits.
    let engine = home.state("bin/thencee-engine");
    std::fs::write(
        &engine,
        r#"#!/bin/sh
case "$1" in
--thencee-engine-version) echo '{"standaloneSync":1,"checkoutLease":1}' ;;
--thencee-engine)
  cat >/dev/null
  echo '{"thencee":{"version":"9.0.0","sha256":"","size":0}}' >"$THENCEE_TEST_HOME/.thencee/bin/version.json"
  echo '{"ok":false,"error":"thencee was updated while this sync waited for another one. Run it again."}'
  ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
    setup_for(&home, &server.origin, &home.pinned());
    let mut settings = home.read_state("daemon/setup.json");
    settings["engine"] = json!(true);
    settings["engineConnection"] = json!(CONNECTION);
    std::fs::write(home.state("daemon/setup.json"), settings.to_string()).unwrap();
    // The engine owns the checkout, for this sign-in and its credential.
    let mut config = home.read_state("config.json");
    config["session"]["credentialId"] = json!(DEVICE);
    std::fs::write(home.state("config.json"), config.to_string()).unwrap();
    let binding = home.read_state("links.json")["links"][0]["checkoutBinding"].clone();
    let owner = checkout.root.join(".git/thencee/engine.json");
    std::fs::create_dir_all(owner.parent().unwrap()).unwrap();
    std::fs::write(
        &owner,
        json!({"account":ACCOUNT,"origin":server.origin,"project":PROJECT,"source":null,
            "binding":binding["fingerprint"],"primaryRemote":binding["primaryRemote"],"pending":false})
        .to_string(),
    )
    .unwrap();

    let stopped = home.run_program(&home.pinned(), &["daemon", "run", "--json"], &[]);
    assert_eq!(stopped.code, 7, "{}{}", stopped.stdout, stopped.stderr);
    assert_eq!(stopped.json()["outcome"], "updated");
    assert_eq!(stopped.json()["projects"], json!([]));
    assert_eq!(
        home.read_state("bin/version.json")["thencee"]["version"],
        "9.0.0"
    );
}

/// Two linked checkouts in `home`, and a service that runs thencee with
/// `args` and `version` once, while the first of them syncs.
fn during_the_first_pull(
    home: &Home,
    args: &'static [&'static str],
    version: &'static str,
) -> (Server, [Checkout; 2]) {
    let once = Arc::new(AtomicUsize::new(0));
    let server = Server::start({
        let home = home.path.clone();
        move |request| match request.path() {
            "/v2/projects" => reply(
                200,
                json!([
                    {"id":PROJECT,"name":"Work","role":"owner","sources":[]},
                    {"id":REMOVED,"name":"Other","role":"owner","sources":[]}
                ]),
            ),
            "/v2/cli/credential" => reply(
                200,
                json!({"accountId":ACCOUNT,"grant":{"projectIds":[PROJECT,REMOVED]}}),
            ),
            "/v2/sync/pull" => {
                if once.fetch_add(1, Ordering::Relaxed) == 0 {
                    let run = std::process::Command::new(env!("CARGO_BIN_EXE_thencee"))
                        .args(args)
                        .env("THENCEE_TEST_HOME", &home)
                        .env("HOME", &home)
                        .env("THENCEE_TEST_VERSION", version)
                        .env_remove("THENCEE_LAUNCHER")
                        .output()
                        .unwrap();
                    assert!(run.status.success(), "{run:?}");
                }
                reply(200, json!({"events":[]}))
            }
            "/v2/instance" => reply(200, json!({})),
            _ => reply(404, json!({"error":"Unexpected request"})),
        }
    });
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT,REMOVED]}));
    let checkouts = [Checkout::new("first", None), Checkout::new("second", None)];
    for (checkout, project) in checkouts.iter().zip([PROJECT, REMOVED]) {
        let link = home.run(&checkout.root, &["link", "--project", project]);
        assert_eq!(link.code, 0, "{}{}", link.stdout, link.stderr);
    }
    (server, checkouts)
}

/// A pass that another thencee runs, such as npm's copy that an earlier
/// thencee scheduled, isn't the copy that was replaced, so it goes on.
#[test]
fn a_pass_of_another_thencee_goes_on_when_a_copy_is_pinned() {
    let home = Home::new();
    let (server, _checkouts) = during_the_first_pull(&home, &["install", "--force"], "9.0.0");
    let pinned = home.run(&home.path, &["install"]);
    assert_eq!(pinned.code, 0, "{}{}", pinned.stdout, pinned.stderr);
    setup(&home, &server.origin);
    let pass = home.run(&home.path, &["daemon", "run", "--json"]);
    assert_eq!(pass.code, 0, "{}{}", pass.stdout, pass.stderr);
    assert_eq!(pass.json()["outcome"], "finished");
    assert_eq!(pass.json()["projects"].as_array().unwrap().len(), 2);
    assert_eq!(
        home.read_state("bin/version.json")["thencee"]["version"],
        "9.0.0"
    );
}

/// `thencee uninstall` removes background sync and the pinned copy while a
/// pass runs. No newer copy landed, so the pass doesn't say one did.
#[test]
fn a_pass_during_uninstall_doesnt_claim_an_update() {
    let home = Home::new();
    let (server, _checkouts) = during_the_first_pull(&home, &["uninstall"], "0.0.1");
    let pinned = home.run(&home.path, &["install"]);
    assert_eq!(pinned.code, 0, "{}{}", pinned.stdout, pinned.stderr);
    setup_for(&home, &server.origin, &home.pinned());
    let pass = home.run_program(&home.pinned(), &["daemon", "run", "--json"], &[]);
    assert_ne!(pass.code, 7, "{}{}", pass.stdout, pass.stderr);
    assert_ne!(pass.json()["outcome"], "updated", "{}", pass.stdout);
    assert!(
        !pass.stdout.contains("thencee was updated"),
        "{}",
        pass.stdout
    );
    // Windows can't remove a program while it runs, only move it aside, so
    // the copy that ran this pass stays in the folder, as uninstall says.
    if cfg!(windows) {
        let left: Vec<_> = std::fs::read_dir(home.state("bin"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            matches!(&left[..], [aside] if aside.starts_with(".thencee.exe.") && aside.ends_with(".old")),
            "{left:?}"
        );
    } else {
        assert!(!home.state("bin").exists());
    }
    assert!(!home.state("daemon/setup.json").exists());
    assert!(!home.state("daemon/last-run.json").exists());
}

#[test]
fn full_engine_scheduler_leaves_lightweight_checkout_ownership_alone() {
    let server =
        checkout_service(|| json!([{"id":PROJECT,"name":"Work","role":"owner","sources":[]}]));
    let home = Home::new();
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT]}));
    let checkout = Checkout::new("lightweight", None);
    let linked = home.run(&checkout.root, &["link", "--project", PROJECT]);
    assert_eq!(linked.code, 0, "{}{}", linked.stdout, linked.stderr);
    setup(&home, &server.origin);
    let mut settings = home.read_state("daemon/setup.json");
    settings["engine"] = json!(true);
    settings["publish"] = json!(true);
    settings["engineConnection"] = json!(CONNECTION);
    std::fs::write(home.state("daemon/setup.json"), settings.to_string()).unwrap();

    let result = home.run(&home.path, &["daemon", "run", "--json"]);
    assert_eq!(result.code, 0, "{}{}", result.stdout, result.stderr);
    assert_eq!(
        result.json()["projects"][0]["code"],
        "engine_checkout_required"
    );
    assert!(server.find("GET", "/v2/sync/pull").is_empty());
    assert!(!checkout.root.join(".git/thencee/engine.json").exists());

    let pending = checkout.root.join(".git/thencee/engine.json");
    std::fs::create_dir_all(pending.parent().unwrap()).unwrap();
    std::fs::write(&pending, r#"{"pending":true}"#).unwrap();
    let interrupted = home.run(&home.path, &["daemon", "run", "--json"]);
    assert_eq!(
        interrupted.code, 0,
        "{}{}",
        interrupted.stdout, interrupted.stderr
    );
    assert_eq!(
        interrupted.json()["projects"][0]["code"],
        "engine_checkout_required"
    );
    assert!(server.find("GET", "/v2/sync/pull").is_empty());
    assert_eq!(
        std::fs::read_to_string(pending).unwrap(),
        r#"{"pending":true}"#
    );

    settings["engineConnection"] = json!(REMOVED);
    std::fs::write(home.state("daemon/setup.json"), settings.to_string()).unwrap();
    let paused = home.run(&home.path, &["daemon", "run", "--json"]);
    assert_eq!(paused.code, 1);
    assert_eq!(paused.json()["error"]["code"], "sign_in_mismatch");
    assert!(paused.json()["error"]["message"]
        .as_str()
        .unwrap()
        .contains("assistant connection changed"));
}

const SAME_REMOTE: &str = "https://github.com/example/work.git";
const SOURCE: &str = "ed76b785-25b3-49cf-8fe8-3044b72531b0";
const OTHER_SOURCE: &str = "1e5041b3-9f90-4c40-91a9-16bb8647ed0c";

fn checkout_service(projects: impl Fn() -> serde_json::Value + Send + Sync + 'static) -> Server {
    Server::start(move |request| match request.path() {
        "/v2/projects" => reply(200, projects()),
        "/v2/cli/credential" => reply(
            200,
            json!({"accountId":ACCOUNT,"grant":{"projectIds":[PROJECT],"connectionId":CONNECTION}}),
        ),
        "/v2/sync/pull" => reply(200, json!({"events":[]})),
        "/v2/instance" => reply(200, json!({})),
        _ => reply(404, json!({"error":"Unexpected request"})),
    })
}

fn link_checkout(home: &Home, root: &std::path::Path) {
    let link = home.run(root, &["link", "--project", PROJECT]);
    assert_eq!(link.code, 0, "{}{}", link.stdout, link.stderr);
}

fn run_daemon(home: &Home) -> Run {
    home.run(&home.path, &["daemon", "run", "--json"])
}

fn assert_relink(run: &Run) {
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let row = &run.json()["projects"][0];
    assert_eq!(row["outcome"], "skipped");
    assert_eq!(row["code"], "checkout_relink_required");
    assert!(row["next"].as_str().unwrap().contains("thencee link"));
}

#[test]
fn replacing_a_directory_at_the_same_path_does_not_reuse_its_link() {
    let server =
        checkout_service(|| json!([{"id":PROJECT,"name":"Work","role":"owner","sources":[]}]));
    let home = Home::new();
    let checkout = Checkout::new("work", Some(SAME_REMOTE));
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT]}));
    link_checkout(&home, &checkout.root);
    setup(&home, &server.origin);

    let saved = checkout.root.with_file_name("original");
    std::fs::rename(&checkout.root, &saved).unwrap();
    std::fs::create_dir(&checkout.root).unwrap();
    git(&checkout.root, &["init", "--quiet"]);
    git(&checkout.root, &["remote", "add", "origin", SAME_REMOTE]);
    assert_relink(&run_daemon(&home));
    assert!(server.find("GET", "/v2/sync/pull").is_empty());
    assert!(!checkout.root.join(".thencee").exists());

    std::fs::rename(&checkout.root, checkout.root.with_file_name("replacement")).unwrap();
    std::fs::rename(&saved, &checkout.root).unwrap();
    git(&checkout.root, &["checkout", "-b", "new-branch"]);
    checkout.write("local.txt", "local work\n");
    let restored = run_daemon(&home);
    assert_eq!(restored.code, 0, "{}{}", restored.stdout, restored.stderr);
    assert_eq!(restored.json()["projects"][0]["outcome"], "synced");
    assert_eq!(checkout.read("local.txt"), "local work\n");
    assert!(checkout.root.join(".thencee/memory/index.md").is_file());
}

#[test]
fn a_worktree_cannot_borrow_another_worktrees_git_directory() {
    let server =
        checkout_service(|| json!([{"id":PROJECT,"name":"Work","role":"owner","sources":[]}]));
    let home = Home::new();
    let main = Checkout::new("main", Some(SAME_REMOTE));
    git(&main.root, &["commit", "--allow-empty", "-m", "Start"]);
    let linked = main.root.with_file_name("linked");
    let sibling = main.root.with_file_name("sibling");
    for (folder, branch) in [(&linked, "linked"), (&sibling, "sibling")] {
        git(
            &main.root,
            &["worktree", "add", "-b", branch, folder.to_str().unwrap()],
        );
    }
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT]}));
    link_checkout(&home, &linked);
    setup(&home, &server.origin);

    let original = std::fs::read(linked.join(".git")).unwrap();
    let borrowed = std::fs::read(sibling.join(".git")).unwrap();
    std::fs::write(linked.join(".git"), borrowed).unwrap();
    assert_relink(&run_daemon(&home));
    assert!(server.find("GET", "/v2/sync/pull").is_empty());
    assert!(!linked.join(".thencee").exists());
    assert!(!sibling.join(".thencee").exists());
    assert!(!main.root.join(".git/worktrees/sibling/thencee").exists());

    std::fs::write(linked.join(".git"), original).unwrap();
    let restored = run_daemon(&home);
    assert_eq!(restored.code, 0, "{}{}", restored.stdout, restored.stderr);
    assert!(linked.join(".thencee/memory/index.md").is_file());
    assert!(!sibling.join(".thencee").exists());
}

#[test]
fn a_legacy_link_requires_explicit_confirmation_and_the_live_source_must_agree() {
    let selected = Arc::new(AtomicUsize::new(0));
    let server = checkout_service({
        let selected = selected.clone();
        move || {
            let id = [SOURCE, OTHER_SOURCE][selected.load(Ordering::Relaxed)];
            json!([{"id":PROJECT,"name":"Work","role":"owner","sources":[{
                "id":id, "name":"Work", "remoteKey":digest(b"orka-remote-v1:github.com/example/work")
            }]}])
        }
    });
    let home = Home::new();
    let checkout = Checkout::new("work", Some(SAME_REMOTE));
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT]}));
    link_checkout(&home, &checkout.root);
    setup(&home, &server.origin);
    let mut state = home.read_state("links.json");
    state["links"][0]
        .as_object_mut()
        .unwrap()
        .remove("checkoutBinding");
    std::fs::write(home.state("links.json"), state.to_string()).unwrap();
    assert_relink(&run_daemon(&home));
    assert!(server.find("GET", "/v2/sync/pull").is_empty());

    link_checkout(&home, &checkout.root);
    selected.store(1, Ordering::Relaxed);
    assert_relink(&run_daemon(&home));
    assert!(server.find("GET", "/v2/sync/pull").is_empty());

    selected.store(0, Ordering::Relaxed);
    git(
        &checkout.root,
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:example/work.git",
        ],
    );
    let run = run_daemon(&home);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(checkout.root.join(".thencee/memory/index.md").is_file());
}

#[test]
fn replacing_the_checkout_during_pull_stops_before_writing_the_replacement() {
    let home = Home::new();
    // A linked worktree keeps its open pull lock in the primary repository,
    // so Windows can rename the working directory during the HTTP request.
    let repository = Checkout::new("main", Some(SAME_REMOTE));
    git(
        &repository.root,
        &["commit", "--allow-empty", "-m", "Start"],
    );
    let checkout = repository.root.with_file_name("work");
    git(
        &repository.root,
        &["worktree", "add", "-b", "work", checkout.to_str().unwrap()],
    );
    let root = checkout.clone();
    let saved = root.with_file_name("original");
    let lock = repository
        .root
        .join(".git/worktrees/work/thencee/pull.lock");
    let server = Server::start(move |request| match request.path() {
        "/v2/projects" => reply(
            200,
            json!([{"id":PROJECT,"name":"Work","role":"owner","sources":[]} ]),
        ),
        "/v2/cli/credential" => reply(
            200,
            json!({"accountId":ACCOUNT,"grant":{"projectIds":[PROJECT]}}),
        ),
        "/v2/sync/pull" => {
            assert!(lock.is_file());
            std::fs::rename(&root, &saved).unwrap();
            std::fs::create_dir(&root).unwrap();
            git(&root, &["init", "--quiet"]);
            git(&root, &["remote", "add", "origin", SAME_REMOTE]);
            reply(200, json!({"events":[]}))
        }
        _ => reply(404, json!({"error":"Unexpected request"})),
    });
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT]}));
    link_checkout(&home, &checkout);
    setup(&home, &server.origin);

    assert_relink(&run_daemon(&home));
    assert_eq!(server.find("GET", "/v2/sync/pull").len(), 1);
    assert!(!checkout.join(".thencee").exists());
    assert!(!checkout.join(".git/thencee").exists());
}
