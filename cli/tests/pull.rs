//! Pulling a project into a checkout. The layout is compared with
//! `fixtures/pull-layout.json`, which copies of the desktop app's own layout
//! functions produced for the items in `fixtures/pull-scenario.json`.

// Release builds ignore THENCEE_TEST_HOME, so these tests would use your
// real ~/.thencee and keychain. They build only without --release.
#![cfg(debug_assertions)]

mod common;

use common::*;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    process::Stdio,
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

const PROJECT: &str = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
const SOURCE: &str = "a3b2c1d0-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const MEMORY: &str = "1a000000-0000-4000-8000-000000000001";
const NOTES: &str = "2b000000-0000-4000-8000-000000000001";
const TOPIC: &str = "2b000000-0000-4000-8000-000000000002";
const AGENTS: &str = "3c000000-0000-4000-8000-000000000001";
const DOCS: &str = "3c000000-0000-4000-8000-000000000002";
const SKILL: &str = "4d000000-0000-4000-8000-000000000001";
const SHIP: &str = "5e000000-0000-4000-8000-000000000001";
const DESIGN: &str = "5e000000-0000-4000-8000-000000000002";
const NEW_SKILL: &str = "4d000000-0000-4000-8000-000000000002";
/// Another project, with no items, that the sign-in may share to as well.
const OTHER: &str = "8e000000-0000-4000-8000-000000000001";
/// A skill of `OTHER`'s, once a test gives it one.
const OTHER_SKILL: &str = "4d000000-0000-4000-8000-000000000003";

/// A fake service for one project, serving the scenario's items in two pages.
struct Project {
    server: Server,
    resources: Arc<Mutex<Vec<Value>>>,
    blobs: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    /// Whether `OTHER` is governed, once the sign-in can share to it.
    other: Arc<Mutex<Option<bool>>>,
    /// `OTHER`'s items.
    other_items: Arc<Mutex<Vec<Value>>>,
}

fn unexpected(request: &Request) -> Response {
    reply(
        400,
        json!({"error":format!("Unexpected request {}", request.target)}),
    )
}

impl Project {
    fn start(governed: bool) -> Self {
        Self::with_signed_links(governed, false)
    }

    fn with_signed_links(governed: bool, signed_links: bool) -> Self {
        let scenario = fixture("pull-scenario.json");
        let resources = Arc::new(Mutex::new(
            scenario["resources"].as_array().unwrap().clone(),
        ));
        let blobs = Arc::new(Mutex::new(
            scenario["blobs"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(hash, text)| (hash.clone(), text.as_str().unwrap().as_bytes().to_vec()))
                .collect::<BTreeMap<_, _>>(),
        ));
        let other = Arc::new(Mutex::new(None));
        let other_items = Arc::new(Mutex::new(Vec::new()));
        let (feed, stored, other_feed) = (resources.clone(), blobs.clone(), other.clone());
        let other_resources = other_items.clone();
        let server = Server::start(move |request| {
            let path = request.path();
            let other: Option<bool> = *other_feed.lock().unwrap();
            if path == "/v2/projects" {
                let mut projects = vec![
                    json!({"id":PROJECT,"name":"Team","governed":governed,"role":"owner","sources":[
                        {"id":SOURCE,"name":"app","remoteKey":remote_key("github.com/org/app")},
                        {"id":"b4c3d2e1-6f70-4b8c-9dae-1f2a3b4c5d6e","name":"api","remoteKey":remote_key("github.com/org/api")}
                    ]}),
                ];
                projects.extend(other.map(|governed| {
                    json!({"id":OTHER,"name":"Other team","governed":governed,"role":"owner","sources":[]})
                }));
                return reply(200, json!(projects));
            }
            if let (Some(governed), "/v2/sync/pull") = (other, path) {
                if request.query("projectId").as_deref() == Some(OTHER) {
                    let events: Vec<Value> = other_resources
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|resource| json!({"resource":resource}))
                        .collect();
                    return reply(
                        200,
                        json!({"reset":true,"events":events,"hasMore":false,"cursor":1,"policyRevision":1,"governed":governed}),
                    );
                }
            }
            if path == "/v2/sync/pull" {
                if request.query("projectId").as_deref() != Some(PROJECT)
                    || request.query("governance").as_deref() != Some("1")
                {
                    return unexpected(request);
                }
                let resources = feed.lock().unwrap().clone();
                let events: Vec<Value> = resources
                    .iter()
                    .map(|resource| json!({"resource":resource}))
                    .collect();
                let (first, rest) = events.split_at(events.len() / 2);
                return match (
                    request.query("cursor").as_deref(),
                    request.query("policyRevision").as_deref(),
                ) {
                    (Some("0"), Some("-1")) => reply(
                        200,
                        json!({"reset":true,"events":first,"hasMore":true,"cursor":7,"policyRevision":3}),
                    ),
                    (Some("7"), Some("3")) => {
                        // An older revision that arrives late changes nothing.
                        let mut stale = resources[0].clone();
                        stale["revision"] = json!(0);
                        stale["title"] = json!("Stale");
                        let mut rest = rest.to_vec();
                        rest.push(json!({"resource":stale}));
                        reply(
                            200,
                            json!({"events":rest,"hasMore":false,"cursor":9,"policyRevision":3,"governed":governed}),
                        )
                    }
                    _ => unexpected(request),
                };
            }
            if signed_links && path == "/v2/instance" {
                return reply(200, json!({"blobLinks":1,"syncHeartbeat":1}));
            }
            if signed_links && path == "/v2/blobs/links" {
                assert_eq!(request.method, "POST");
                assert_eq!(request.bearer(), Some(CREDENTIAL));
                let host = request.headers.get("host").unwrap();
                let body = request.json();
                let project = body["projectId"].as_str().unwrap();
                let links = body["hashes"].as_array().unwrap().iter().map(|hash| {
                    let hash = hash.as_str().unwrap();
                    json!({"hash":hash,"url":format!("http://{host}/v2/blobs/signed/{project}/{hash}?sig=test")})
                }).collect::<Vec<_>>();
                return reply(200, json!({"links":links,"missing":[]}));
            }
            if let Some(hash) = path.strip_prefix(&format!("/v2/blobs/signed/{PROJECT}/")) {
                assert!(
                    request.bearer().is_none(),
                    "signed downloads never send the CLI credential"
                );
                return stored
                    .lock()
                    .unwrap()
                    .get(hash)
                    .map_or_else(|| reply(404, json!({})), |content| bytes(content));
            }
            if path == "/v2/sync/report" {
                return reply(200, json!({}));
            }
            // Enough of the service for `share`.
            match (request.method.as_str(), path) {
                ("GET", "/v2/cli/credential") => {
                    return reply(
                        200,
                        json!({"accountId":ACCOUNT,"grant":{"write":true,"projectIds":[PROJECT,OTHER]}}),
                    )
                }
                ("GET", "/v2/projects/capabilities") => {
                    return reply(200, json!({"selectedSharing":1,"memoryHold":1}))
                }
                ("POST", "/v2/devices") | ("PUT", _) => return reply(200, json!({})),
                ("POST", "/v2/sharing/selected") => {
                    return reply(200, json!({"status":"published"}))
                }
                _ => {}
            }
            let blob = [PROJECT, OTHER]
                .iter()
                .find_map(|project| path.strip_prefix(&format!("/v2/blobs/{project}/")));
            if let Some(hash) = blob {
                return match stored.lock().unwrap().get(hash) {
                    Some(content) => bytes(content),
                    None => reply(404, json!({"error":"Not found"})),
                };
            }
            unexpected(request)
        });
        Self {
            server,
            resources,
            blobs,
            other,
            other_items,
        }
    }

    /// Lets the sign-in share to `OTHER` as well.
    fn with_other(&self, governed: bool) {
        *self.other.lock().unwrap() = Some(governed);
    }

    /// Leaves an item out of the feed, as the service does once the sign-in
    /// can't read it.
    fn hide(&self, id: &str) {
        self.resources
            .lock()
            .unwrap()
            .retain(|resource| resource["resourceId"] != id);
    }

    /// The path and text of each of an item's files.
    fn texts(&self, id: &str) -> Vec<(String, String)> {
        let resources = self.resources.lock().unwrap();
        let resource = resources
            .iter()
            .find(|resource| resource["resourceId"] == id)
            .unwrap();
        let blobs = self.blobs.lock().unwrap();
        resource["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| {
                let text = &blobs[file["hash"].as_str().unwrap()];
                (
                    file["path"].as_str().unwrap().to_owned(),
                    String::from_utf8(text.clone()).unwrap(),
                )
            })
            .collect()
    }

    /// The text of a one-file item.
    fn text(&self, id: &str) -> String {
        self.texts(id).remove(0).1
    }

    /// Publishes a new revision of an item with new or changed files.
    fn update(&self, id: &str, files: &[(&str, &str)]) {
        let mut resources = self.resources.lock().unwrap();
        let resource = resources
            .iter_mut()
            .find(|resource| resource["resourceId"] == id)
            .unwrap();
        let mut entries = resource["files"].as_array().unwrap().clone();
        for (path, text) in files {
            let hash = digest(text.as_bytes());
            self.blobs
                .lock()
                .unwrap()
                .insert(hash.clone(), text.as_bytes().to_vec());
            let entry = json!({"path":path,"hash":hash,"size":text.len(),"executable":false});
            match entries.iter_mut().find(|entry| entry["path"] == *path) {
                Some(existing) => *existing = entry,
                None => entries.push(entry),
            }
        }
        resource["files"] = json!(entries);
        resource["revision"] = json!(resource["revision"].as_u64().unwrap() + 1);
    }

    /// Publishes a new revision of an item with only these files.
    fn replace(&self, id: &str, files: &[(&str, &str)]) {
        self.edit(id, |resource| resource["files"] = json!([]));
        self.update(id, files);
    }

    fn edit(&self, id: &str, change: impl FnOnce(&mut Value)) {
        let mut resources = self.resources.lock().unwrap();
        change(
            resources
                .iter_mut()
                .find(|resource| resource["resourceId"] == id)
                .unwrap(),
        );
    }

    /// Adds a new item like `like`, with its own ID, place and files.
    fn add(&self, like: &str, id: &str, logical_path: &str, files: &[(&str, &str)]) {
        let mut resource = self.like(like, id, files);
        resource["logicalPath"] = json!(logical_path);
        resource["title"] = json!(logical_path);
        self.resources.lock().unwrap().push(resource);
    }

    /// Gives `OTHER` an item like this project's `like`, at the same place,
    /// with its own ID and files, and no source, as `OTHER` has none.
    fn add_other(&self, like: &str, id: &str, files: &[(&str, &str)]) {
        let mut resource = self.like(like, id, files);
        resource["projectId"] = json!(OTHER);
        resource["sourceId"] = Value::Null;
        self.other_items.lock().unwrap().push(resource);
    }

    fn add_other_review_skill(&self, identical: bool) -> Vec<(String, String)> {
        let original = self.texts(SKILL);
        let files: Vec<_> = original
            .iter()
            .map(|(path, text)| {
                let text = if !identical && path == "SKILL.md" {
                    "Their review.\n"
                } else {
                    text.as_str()
                };
                (path.as_str(), text)
            })
            .collect();
        self.add_other(SKILL, OTHER_SKILL, &files);
        original
    }

    /// A first revision of an item like `like`, with its own ID and files.
    fn like(&self, like: &str, id: &str, files: &[(&str, &str)]) -> Value {
        let mut resource = self
            .resources
            .lock()
            .unwrap()
            .iter()
            .find(|resource| resource["resourceId"] == like)
            .unwrap()
            .clone();
        let mut entries = Vec::new();
        for (path, text) in files {
            let hash = digest(text.as_bytes());
            self.blobs
                .lock()
                .unwrap()
                .insert(hash.clone(), text.as_bytes().to_vec());
            entries.push(json!({"path":path,"hash":hash,"size":text.len(),"executable":false}));
        }
        resource["resourceId"] = json!(id);
        resource["files"] = json!(entries);
        resource["revision"] = json!(1);
        resource["deleted"] = json!(false);
        resource
    }

    fn delete(&self, id: &str) {
        let mut resources = self.resources.lock().unwrap();
        let resource = resources
            .iter_mut()
            .find(|resource| resource["resourceId"] == id)
            .unwrap();
        resource["deleted"] = json!(true);
        resource["revision"] = json!(resource["revision"].as_u64().unwrap() + 1);
    }
}

fn linked(project: &Project) -> (Home, Checkout) {
    let result = linked_without_approval(project);
    approve_fixture(&result.0, project, PROJECT, SKILL);
    result
}

fn linked_without_approval(project: &Project) -> (Home, Checkout) {
    let home = Home::new();
    home.sign_in(&project.server.origin, json!({"write":true}));
    let checkout = Checkout::new("app", Some("https://github.com/org/app.git"));
    let run = home.run(&checkout.root, &["link"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    (home, checkout)
}

fn approve_fixture(home: &Home, project: &Project, project_id: &str, id: &str) {
    let resources = if project_id == PROJECT {
        &project.resources
    } else {
        &project.other_items
    };
    let resources = resources.lock().unwrap();
    if let Some(item) = resources.iter().find(|item| item["resourceId"] == id) {
        if let Some(script) = item["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|file| file["path"] == "scripts/check.sh")
        {
            home.approve_fixture_script(
                &project.server.origin,
                project_id,
                id,
                "scripts/check.sh",
                script["hash"].as_str().unwrap(),
                script["executable"] == true,
            );
        }
    }
}

#[test]
fn pull_and_sync_hold_unapproved_scripts_and_keep_the_prior_approved_version() {
    let project = Project::start(false);
    let (home, checkout) = linked_without_approval(&project);
    let held = pull(&home, &checkout);
    assert_eq!(held["held"][0]["resourceId"], SKILL);
    assert!(held["held"][0]["next"]
        .as_str()
        .unwrap()
        .contains(&format!("thencee approve {SKILL}")));
    let script = ".agents/skills/review/scripts/check.sh";
    assert!(!checkout.root.join(script).exists());
    let no_terminal = home.run(&checkout.root, &["approve", SKILL, "--json"]);
    assert_eq!(no_terminal.code, 2);
    assert_eq!(pull(&home, &checkout)["held"].as_array().unwrap().len(), 1);

    approve_fixture(&home, &project, PROJECT, SKILL);
    assert_eq!(pull(&home, &checkout)["held"], json!([]));
    let prior = checkout.read(script);
    project.update(SKILL, &[("scripts/check.sh", "exit 2\n")]);
    let synced = home.run(&checkout.root, &["sync", "--json", "--project", PROJECT]);
    assert_eq!(synced.code, 0, "{}{}", synced.stdout, synced.stderr);
    assert_eq!(synced.json()["held"][0]["resourceId"], SKILL);
    assert_eq!(checkout.read(script), prior);
    approve_fixture(&home, &project, PROJECT, SKILL);
    assert_eq!(pull(&home, &checkout)["held"], json!([]));
    assert_eq!(checkout.read(script), "exit 2\n");
}

#[test]
fn sync_and_pull_share_verified_signed_downloads_and_full_fetches_again() {
    let project = Project::with_signed_links(false, true);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    let downloaded = || {
        project
            .server
            .requests()
            .iter()
            .filter(|request| {
                request.method == "GET" && request.path().starts_with("/v2/blobs/signed/")
            })
            .count()
    };
    let first = downloaded();
    assert!(first > 0);

    let other = Checkout::new("another-app", Some("https://github.com/org/app.git"));
    let link = home.run(&other.root, &["link"]);
    assert_eq!(link.code, 0, "{}{}", link.stdout, link.stderr);
    let synced = home.run(&other.root, &["sync", "--json", "--project", PROJECT]);
    assert_eq!(synced.code, 0, "{}{}", synced.stdout, synced.stderr);
    assert_eq!(synced.json()["mode"], "checkout");
    assert_eq!(downloaded(), first);
    assert_eq!(other.read("AGENTS.md"), checkout.read("AGENTS.md"));
    let reports = project.server.find("POST", "/v2/sync/report");
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].json()["outcome"], "synced");
    assert_eq!(reports[0].json()["projects"][0]["projectId"], PROJECT);
    let full = home.run(&other.root, &["sync", "--json", "--full"]);
    assert_eq!(full.code, 0, "{}{}", full.stdout, full.stderr);
    assert!(downloaded() > first);
}

fn pull(home: &Home, checkout: &Checkout) -> Value {
    pull_at(home, &checkout.root)
}

fn pull_at(home: &Home, root: &Path) -> Value {
    let run = home.run(root, &["pull", "--json"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    run.json()
}

/// Where a main checkout keeps the record of its last pull.
fn record(checkout: &Checkout) -> std::path::PathBuf {
    checkout
        .root
        .join(".git")
        .join("thencee")
        .join("state.json")
}

/// What the last pull recorded for the checkout, from its Git folder.
fn pull_state(checkout: &Checkout) -> Value {
    serde_json::from_slice(&fs::read(record(checkout)).unwrap()).unwrap()
}

/// The file that holds a checkout's ID, which is random.
const CHECKOUT_ID: &str = ".thencee/checkout-id";

/// Every file in the checkout outside `.git`, with its hash, but for the
/// checkout's random ID.
fn files(root: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, folder: &Path, found: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path != root.join(".git") {
                    walk(root, &path, found);
                }
                continue;
            }
            let relative = path.strip_prefix(root).unwrap();
            let relative: Vec<_> = relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect();
            found.insert(relative.join("/"), digest(&fs::read(&path).unwrap()));
        }
    }
    let mut found = BTreeMap::new();
    walk(root, root, &mut found);
    found.remove(CHECKOUT_ID);
    found
}

/// Copies the folder `from` to `to`, as `cp -R` does.
fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_folder(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// The app's layout for the same items as thencee writes it: `.orka/` is
/// `.thencee/`, the index names thencee, its file lines are relative, and a
/// `.gitignore` keeps the folder out of Git.
fn expected(governed: bool) -> (BTreeMap<String, String>, String) {
    let layout = &fixture("pull-layout.json")[if governed { "governed" } else { "ungoverned" }];
    let mut files: BTreeMap<String, String> = layout["files"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(path, hash)| {
            (
                path.replacen(".orka/", ".thencee/", 1),
                hash.as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let index = layout["index"]
        .as_str()
        .unwrap()
        .replace(
            "Submit changes through Orka;",
            "Submit changes through thencee;",
        )
        .replace("File: /checkout/.orka/", "File: .thencee/");
    files.insert(".thencee/memory/index.md".into(), digest(index.as_bytes()));
    files.insert(".thencee/.gitignore".into(), digest(b"*\n"));
    (files, index)
}

fn counts(added: u64, updated: u64, unchanged: u64, staged: u64) -> Value {
    json!({"added":added,"updated":updated,"unchanged":unchanged,"staged":staged,"failed":0})
}

/// The files `git status` lists as untracked.
fn untracked(checkout: &Checkout) -> Vec<String> {
    git(
        &checkout.root,
        &["status", "--porcelain", "--untracked-files=all"],
    )
    .lines()
    .filter_map(|line| line.strip_prefix("?? "))
    .map(str::to_owned)
    .collect()
}

fn exclude_block(checkout: &Checkout) -> Vec<String> {
    let text = checkout.read(".git/info/exclude");
    let start = text
        .find("# thencee: files written by `thencee pull`")
        .unwrap();
    let end = text.find("# thencee: end").unwrap();
    text[start..end]
        .lines()
        .skip(1)
        .map(str::to_owned)
        .collect()
}

#[test]
fn pull_writes_what_the_app_writes() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let output = pull(&home, &checkout);

    let (want, index) = expected(false);
    let layout = &fixture("pull-layout.json")["ungoverned"];
    // The app also copies Claude memories into Claude Code's own folder;
    // thencee writes only into the checkout.
    assert_eq!(layout["outsideCheckout"].as_object().unwrap().len(), 2);
    assert!(!home.path.join(".claude").exists());
    assert_eq!(files(&checkout.root), want);
    assert_eq!(checkout.read(".thencee/memory/index.md"), index);
    // With the checkout's own ID, which its record names.
    let id = checkout.read(CHECKOUT_ID);
    assert!(uuid::Uuid::parse_str(id.trim()).is_ok(), "{id}");
    assert_eq!(pull_state(&checkout)["checkout"], id.trim());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |relative: &str| {
            fs::metadata(checkout.root.join(relative))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode(".agents/skills/review/scripts/check.sh"), 0o755);
        assert_eq!(mode(".claude/skills/review/SKILL.md"), 0o644);
    }

    assert_eq!(output["governed"], false);
    assert_eq!(output["sourceId"], SOURCE);
    assert_eq!(
        output["kinds"],
        json!({"memory":counts(6,0,0,0),"instructions":counts(2,0,0,0),"skills":counts(1,0,0,0),"plans":counts(4,0,0,0)})
    );
    assert_eq!(output["staged"], json!([]));
    assert_eq!(output["skipped"], json!([]));
    assert_eq!(
        exclude_block(&checkout),
        [
            "/.agents/skills/review/",
            "/.claude/plans/design/web.md",
            "/.claude/skills/review/",
            "/.codex/plans/ship.md",
            "/.thencee/",
            "/AGENTS.md",
            "/docs/CLAUDE.md",
        ]
    );
    assert_eq!(untracked(&checkout), Vec::<String>::new());
    let requests = project.server.find("GET", "/v2/sync/pull");
    assert_eq!(requests.len(), 2);
    assert!(requests
        .iter()
        .all(|request| request.bearer() == Some(CREDENTIAL)));

    // A second pull with nothing new leaves everything as it is.
    let output = pull(&home, &checkout);
    assert_eq!(
        output["kinds"],
        json!({"memory":counts(0,0,6,0),"instructions":counts(0,0,2,0),"skills":counts(0,0,1,0),"plans":counts(0,0,4,0)})
    );
    assert_eq!(files(&checkout.root), want);

    // Local work is kept and new versions are staged beside it.
    checkout.write("AGENTS.md", "# Agents\n\nMy own rules.\n");
    checkout.write(".agents/skills/review/SKILL.md", "My skill.\n");
    checkout.write(".claude/plans/design/web.md", "# API design\n\nMy notes.\n");
    git(&checkout.root, &["add", "--force", "docs/CLAUDE.md"]);
    git(&checkout.root, &["commit", "--quiet", "-m", "Track docs"]);
    let agents = "# Agents\n\nRun `cargo test --locked` before you push.\n";
    let docs = "Docs use sentence case and short lines.\n";
    let skill = "---\nname: review\ndescription: Review a change\n---\nRead the tests first.\n";
    project.update(AGENTS, &[("content.md", agents)]);
    project.update(DOCS, &[("content.md", docs)]);
    project.update(SKILL, &[("SKILL.md", skill)]);
    project.delete(SHIP);
    project.delete(DESIGN);
    let output = pull(&home, &checkout);

    assert_eq!(
        output["staged"],
        json!([
            {"title":"AGENTS.md","path":"AGENTS.md","incoming":"AGENTS.md.incoming","reason":"changed","detail":"changed since the last pull","localCopy":true,"stagedBefore":false},
            {"title":"docs/CLAUDE.md","path":"docs/CLAUDE.md","incoming":"docs/CLAUDE.md.incoming","reason":"tracked","detail":"tracked by Git","localCopy":true,"stagedBefore":false},
            {"title":"review","path":".agents/skills/review","incoming":".thencee/incoming/skills/review","reason":"changed","detail":"changed since the last pull","localCopy":true,"stagedBefore":false}
        ])
    );
    assert_eq!(output["removed"], json!([".codex/plans/ship.md"]));
    assert_eq!(
        output["kept"],
        json!([{"paths":[".claude/plans/design/web.md"],"file":".claude/plans/design/web.md","reason":"changed"}])
    );
    assert_eq!(output["notInPull"], json!([]));
    assert_eq!(
        output["kinds"],
        json!({"memory":counts(0,2,4,0),"instructions":counts(0,0,0,2),"skills":counts(0,0,0,1),"plans":counts(0,0,2,0)})
    );
    assert_eq!(checkout.read("AGENTS.md"), "# Agents\n\nMy own rules.\n");
    assert_eq!(checkout.read("AGENTS.md.incoming"), agents);
    assert_eq!(checkout.read("docs/CLAUDE.md.incoming"), docs);
    assert_eq!(
        checkout.read(".agents/skills/review/SKILL.md"),
        "My skill.\n"
    );
    assert_eq!(checkout.read(".claude/skills/review/SKILL.md"), skill);
    assert_eq!(
        checkout.read(".thencee/incoming/skills/review/SKILL.md"),
        skill
    );
    assert_eq!(
        checkout.read(".thencee/memory/instructions/AGENTS.md"),
        agents
    );
    assert!(!checkout.root.join(".codex/plans/ship.md").exists());
    assert!(!checkout.root.join(".codex/plans").exists());
    // What you changed, the kept plan included, shows in Git, as does the
    // tracked file; the rest stays excluded.
    assert_eq!(
        exclude_block(&checkout),
        [
            "/.claude/skills/review/",
            "/.thencee/",
            "/AGENTS.md.incoming",
            "/docs/CLAUDE.md.incoming",
        ]
    );
    let root = checkout.root.display().to_string();
    assert_eq!(
        output["leftVisible"],
        json!([
            {"path":".agents/skills/review/","worktree":root},
            {"path":".claude/plans/design/web.md","worktree":root},
            {"path":"AGENTS.md","worktree":root},
        ])
    );
    assert_eq!(
        untracked(&checkout),
        [
            ".agents/skills/review/SKILL.md",
            ".agents/skills/review/scripts/check.sh",
            ".claude/plans/design/web.md",
            "AGENTS.md",
        ]
    );

    // Taking the incoming version settles it; the staged copy goes away.
    fs::rename(
        checkout.root.join("AGENTS.md.incoming"),
        checkout.root.join("AGENTS.md"),
    )
    .unwrap();
    let output = pull(&home, &checkout);
    assert_eq!(output["staged"].as_array().unwrap().len(), 2);
    assert_eq!(output["kinds"]["instructions"], counts(0, 0, 1, 1));
    let block = exclude_block(&checkout);
    assert!(block.contains(&"/AGENTS.md".to_owned()));
    assert!(!block.contains(&"/AGENTS.md.incoming".to_owned()));
}

/// An older app shared the skill with Finder's and an archive's files. No
/// pull writes them or holds the skill for them, whatever their bits, as the
/// app installs none of them.
#[test]
fn operating_system_metadata_is_no_part_of_a_pulled_skill() {
    let project = Project::start(false);
    project.update(
        SKILL,
        &[
            (".DS_Store", "Finder's view settings\n"),
            ("__MACOSX/._SKILL.md", "AppleDouble\n"),
            ("scripts/._check.sh", "AppleDouble\n"),
        ],
    );
    project.edit(SKILL, |resource| {
        let files = resource["files"].as_array_mut().unwrap();
        for file in files.iter_mut() {
            if file["path"] == "scripts/._check.sh" {
                file["executable"] = json!(true);
            }
        }
        files.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    });
    let (home, checkout) = linked(&project);
    let output = pull(&home, &checkout);
    assert_eq!(output["kinds"]["skills"], counts(1, 0, 0, 0));
    let written = files(&checkout.root);
    for folder in [".agents/skills/review/", ".claude/skills/review/"] {
        let skill: Vec<&str> = written
            .keys()
            .filter_map(|path| path.strip_prefix(folder))
            .collect();
        assert_eq!(skill, ["SKILL.md", "scripts/check.sh"]);
    }
    // Finder's and Explorer's own files change nothing: the next pull finds
    // the skill unchanged, and Git still doesn't show it.
    checkout.write(".agents/skills/review/.DS_Store", "Finder\n");
    checkout.write(".claude/skills/review/scripts/Thumbs.db", "Explorer\n");
    let output = pull(&home, &checkout);
    assert_eq!(output["kinds"]["skills"], counts(0, 0, 1, 0));
    assert_eq!(untracked(&checkout), Vec::<String>::new());
    // A new version replaces the skill's files and leaves theirs.
    let skill = "---\nname: review\ndescription: Review a change\n---\nRead the tests first.\n";
    project.update(SKILL, &[("SKILL.md", skill)]);
    let output = pull(&home, &checkout);
    assert_eq!(output["kinds"]["skills"], counts(0, 1, 0, 0));
    for folder in [".agents/skills/review", ".claude/skills/review"] {
        assert_eq!(checkout.read(&format!("{folder}/SKILL.md")), skill);
    }
    assert_eq!(checkout.read(".agents/skills/review/.DS_Store"), "Finder\n");
    assert_eq!(untracked(&checkout), Vec::<String>::new());
}

/// An earlier thencee wrote and recorded the metadata that an older app
/// shared with a skill, and Finder may have changed it since. It keeps no
/// skill: a new version updates the skill, and the next pull finds it
/// unchanged, or a deletion removes it but for the metadata. Either way the
/// record holds the metadata no more.
#[test]
fn metadata_an_earlier_thencee_recorded_keeps_no_skill() {
    for deleted in [false, true] {
        let project = Project::start(false);
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        let finder = "Finder's view settings\n";
        let mut state = pull_state(&checkout);
        for folder in [".agents/skills/review", ".claude/skills/review"] {
            let path = format!("{folder}/.DS_Store");
            checkout.write(&path, finder);
            state["files"][path.as_str()] = json!(digest(finder.as_bytes()));
        }
        fs::write(record(&checkout), state.to_string()).unwrap();
        checkout.write(
            ".agents/skills/review/.DS_Store",
            "Finder's newer settings\n",
        );
        if deleted {
            project.delete(SKILL);
            let output = pull(&home, &checkout);
            assert_eq!(output["kept"], json!([]));
            for folder in [".agents/skills/review", ".claude/skills/review"] {
                assert!(!checkout.root.join(folder).join("SKILL.md").exists());
                assert!(checkout.root.join(folder).join(".DS_Store").exists());
            }
        } else {
            let skill =
                "---\nname: review\ndescription: Review a change\n---\nRead the tests first.\n";
            project.update(SKILL, &[("SKILL.md", skill)]);
            let output = pull(&home, &checkout);
            assert_eq!(output["kinds"]["skills"], counts(0, 1, 0, 0));
            for folder in [".agents/skills/review", ".claude/skills/review"] {
                assert_eq!(checkout.read(&format!("{folder}/SKILL.md")), skill);
            }
            let output = pull(&home, &checkout);
            assert_eq!(output["kinds"]["skills"], counts(0, 0, 1, 0));
            assert_eq!(output["staged"], json!([]));
        }
        let files = pull_state(&checkout)["files"].clone();
        assert!(
            files
                .as_object()
                .unwrap()
                .keys()
                .all(|path| !path.ends_with("/.DS_Store")),
            "{files}"
        );
    }
}

/// Git still sees what thencee didn't write: a committed copy of a shared
/// skill, and a file of yours that already has the text of an item, at the
/// first pull and once thencee holds files in the checkout.
#[test]
fn git_still_sees_what_thencee_did_not_write() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    // A committed copy of the shared skill, and an AGENTS.md of yours that
    // already has the shared text.
    for (path, text) in project.texts(SKILL) {
        checkout.write(&format!(".agents/skills/review/{path}"), &text);
    }
    git(&checkout.root, &["add", ".agents"]);
    git(&checkout.root, &["commit", "--quiet", "-m", "Skill"]);
    checkout.write("AGENTS.md", &project.text(AGENTS));
    let output = pull(&home, &checkout);
    // One copy is yours and unchanged; thencee adds the other.
    assert_eq!(output["kinds"]["skills"], counts(1, 0, 0, 0));
    assert_eq!(output["kinds"]["instructions"], counts(1, 0, 1, 0));
    assert_eq!(output["yours"], json!(["AGENTS.md"]));

    let rules = "Rules for the library.\n";
    checkout.write("lib/AGENTS.md", rules);
    project.add(
        AGENTS,
        "3c000000-0000-4000-8000-000000000003",
        "instructions/lib/AGENTS.md",
        &[("content.md", rules)],
    );
    let output = pull(&home, &checkout);
    assert_eq!(output["kinds"]["instructions"], counts(0, 0, 3, 0));
    assert_eq!(output["yours"], json!(["AGENTS.md", "lib/AGENTS.md"]));

    let block = exclude_block(&checkout);
    assert!(block.contains(&"/.claude/skills/review/".to_owned()));
    assert!(!block.contains(&"/.agents/skills/review/".to_owned()));
    assert!(!block.contains(&"/AGENTS.md".to_owned()));
    assert!(!block.contains(&"/lib/AGENTS.md".to_owned()));
    // A new file of yours in the committed skill folder still shows.
    checkout.write(".agents/skills/review/notes.md", "Mine.\n");
    assert_eq!(
        untracked(&checkout),
        [
            ".agents/skills/review/notes.md",
            "AGENTS.md",
            "lib/AGENTS.md"
        ]
    );
}

/// Files you wrote and shared, then pulled for the first time, stay yours
/// whatever they hold: the summary names them, Git shows them, a team edit
/// waits beside them, and a deletion upstream leaves them.
#[test]
fn files_you_shared_stay_yours_at_the_first_pull() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let deploy = "4d000000-0000-4000-8000-000000000003";
    let skill = "---\nname: deploy\n---\nShip it.\n";
    project.add(SKILL, deploy, "deploy", &[("SKILL.md", skill)]);
    let rules = project.text(AGENTS);
    checkout.write("AGENTS.md", &rules);
    checkout.write(".claude/skills/deploy/SKILL.md", skill);

    let output = pull(&home, &checkout);
    assert_eq!(
        output["yours"],
        json!([".claude/skills/deploy/", "AGENTS.md"])
    );
    let shown = untracked(&checkout);
    for path in ["AGENTS.md", ".claude/skills/deploy/SKILL.md"] {
        assert!(shown.contains(&path.to_owned()), "{path}: {shown:?}");
    }

    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    let output = pull(&home, &checkout);
    assert_eq!(output["staged"][0]["reason"], "unrecorded");
    assert_eq!(checkout.read("AGENTS.md"), rules);
    assert_eq!(checkout.read("AGENTS.md.incoming"), "Newer team rules.\n");

    project.delete(AGENTS);
    project.delete(deploy);
    let output = pull(&home, &checkout);
    let removed = output["removed"].as_array().unwrap();
    for path in ["AGENTS.md", ".claude/skills/deploy/SKILL.md"] {
        assert!(!removed.contains(&json!(path)), "{path}: {removed:?}");
        assert!(checkout.root.join(path).exists(), "{path}");
    }
}

/// The summary names a file that already has the team's text but that
/// thencee has no record of writing, and says what to do if an earlier pull
/// wrote it.
#[test]
fn the_summary_names_files_thencee_has_no_record_of_writing() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    checkout.write("AGENTS.md", &project.text(AGENTS));
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains(
            "Already the team version, but thencee has no record of writing these. If an \
             earlier pull wrote them, delete them and pull again:\n  AGENTS.md\n"
        ),
        "{}",
        run.stdout
    );
}

/// Such files are named once, by the pull that finds them, and never in
/// thencee's own folder, which Git never sees. `--json` lists them at every
/// pull.
#[test]
fn files_thencee_has_no_record_of_writing_are_named_once() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    // Without its record, nothing shows what the pull wrote.
    fs::remove_file(record(&checkout)).unwrap();
    let first = home.run(&checkout.root, &["pull"]);
    assert_eq!(first.code, 0, "{}{}", first.stdout, first.stderr);
    let named: Vec<&str> = first
        .stdout
        .split_once("delete them and pull again:\n")
        .unwrap()
        .1
        .lines()
        .take_while(|line| line.starts_with("  "))
        .map(str::trim)
        .collect();
    assert!(named.contains(&"AGENTS.md"), "{}", first.stdout);
    assert!(
        named.iter().all(|path| !path.starts_with(".thencee/")),
        "{}",
        first.stdout
    );
    let second = home.run(&checkout.root, &["pull"]);
    assert!(
        !second.stdout.contains("no record of writing"),
        "{}",
        second.stdout
    );
    assert_eq!(pull(&home, &checkout)["yours"], json!(named));
}

/// A pull that finds no record, as after you moved a damaged one aside as a
/// pull asks, or deleted it, has no record of writing any file here, so
/// every one is yours, whatever Git's exclude file lists: the pull names
/// those with the team's text, Git shows them, a team edit waits beside
/// them, and a deletion upstream leaves them. Here a pull wrote AGENTS.md,
/// and you edited and shared it, and you added a line for your own
/// docs/CLAUDE.md, which has the team's text, to the checkout's block.
#[test]
fn a_pull_without_its_record_leaves_every_file_yours() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    checkout.write("docs/CLAUDE.md", &project.text(DOCS));
    pull(&home, &checkout);
    assert!(exclude_block(&checkout).contains(&"/AGENTS.md".to_owned()));
    checkout.write("AGENTS.md", "My rules.\n");
    project.update(AGENTS, &[("content.md", "My rules.\n")]);
    let record = record(&checkout);
    fs::write(&record, "{").unwrap();
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stderr
            .contains("is damaged. Move it aside and try again."),
        "{}",
        run.stderr
    );
    fs::rename(&record, record.with_extension("old")).unwrap();
    let exclude = checkout.root.join(".git").join("info").join("exclude");
    let text = fs::read_to_string(&exclude).unwrap();
    let start = text
        .lines()
        .find(|line| line.starts_with(&block(&checkout.root)))
        .unwrap()
        .to_owned();
    fs::write(
        &exclude,
        text.replace(&start, &format!("{start}\n/docs/CLAUDE.md")),
    )
    .unwrap();

    let output = pull(&home, &checkout);
    let yours = output["yours"].as_array().unwrap();
    let files = pull_state(&checkout)["files"].clone();
    let shown = shown(&checkout.root);
    for path in ["AGENTS.md", "docs/CLAUDE.md"] {
        assert!(yours.contains(&json!(path)), "{path}: {yours:?}");
        assert!(files.get(path).is_none(), "{path}: {files}");
        assert!(shown.contains(&format!("?? {path}\n")), "{path}: {shown}");
    }

    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    let output = pull(&home, &checkout);
    let staged = output["staged"].as_array().unwrap();
    let agents = staged.iter().find(|item| item["path"] == "AGENTS.md");
    assert_eq!(agents.unwrap()["reason"], "unrecorded", "{staged:?}");
    assert_eq!(checkout.read("AGENTS.md"), "My rules.\n");
    assert_eq!(checkout.read("AGENTS.md.incoming"), "Newer team rules.\n");

    project.delete(AGENTS);
    project.delete(DOCS);
    let output = pull(&home, &checkout);
    assert_eq!(output["removed"], json!([]));
    assert_eq!(checkout.read("AGENTS.md"), "My rules.\n");
    assert_eq!(checkout.read("docs/CLAUDE.md"), project.text(DOCS));
}

/// A worktree added again at the place of one you removed, or moved away,
/// has no record of its own, though Git's exclude file still has the old
/// worktree's block there. So a file of yours with the team's text stays
/// yours, and a deletion upstream leaves it.
#[test]
fn a_worktree_added_again_at_an_old_place_has_no_record() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let removed = add_worktree(&home, &checkout, "app-removed");
    let moved = add_worktree(&home, &checkout, "app-moved");
    let away = checkout.root.with_file_name("app-away");
    for (place, how) in [
        (&removed, vec!["worktree", "remove", "--force"]),
        (&moved, vec!["worktree", "move"]),
    ] {
        pull_at(&home, place);
        let path = place.to_str().unwrap();
        let mut how = how.clone();
        how.push(path);
        if how[1] == "move" {
            how.push(away.to_str().unwrap());
        }
        git(&checkout.root, &how);
        git(
            &checkout.root,
            &["worktree", "add", "--quiet", "--detach", path],
        );
        assert!(checkout.read(".git/info/exclude").contains(&block(place)));
        fs::write(place.join("AGENTS.md"), project.text(AGENTS)).unwrap();
        let output = pull_at(&home, place);
        assert_eq!(output["yours"], json!(["AGENTS.md"]), "{how:?}");
    }
    project.delete(AGENTS);
    for place in [&removed, &moved] {
        pull_at(&home, place);
        assert_eq!(
            fs::read_to_string(place.join("AGENTS.md")).unwrap(),
            project.text(AGENTS)
        );
    }
}

/// A file of yours in another worktree that already has an item's text
/// stays yours at that worktree's first pull, and in every worktree.
#[test]
fn an_identical_file_in_another_worktree_stays_yours() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    let other = add_worktree(&home, &checkout, "app-other");
    fs::write(other.join("AGENTS.md"), project.text(AGENTS)).unwrap();

    let output = pull_at(&home, &other);
    assert_eq!(output["yours"], json!(["AGENTS.md"]));
    assert_eq!(
        output["leftVisible"],
        json!([{"path":"AGENTS.md","worktree":other.display().to_string()}])
    );
    assert_eq!(shown(&other), "?? AGENTS.md\n");

    project.delete(AGENTS);
    pull_at(&home, &other);
    assert_eq!(
        fs::read_to_string(other.join("AGENTS.md")).unwrap(),
        project.text(AGENTS)
    );
}

#[test]
fn pull_removes_only_what_it_wrote_and_what_was_deleted() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    // A committed AGENTS.md that already has the shared text.
    let agents = project.text(AGENTS);
    checkout.write("AGENTS.md", &agents);
    git(&checkout.root, &["add", "AGENTS.md"]);
    git(&checkout.root, &["commit", "--quiet", "-m", "Agents"]);
    let output = pull(&home, &checkout);
    assert_eq!(output["kinds"]["instructions"], counts(1, 0, 1, 0));

    // You commit a plan thencee wrote.
    git(
        &checkout.root,
        &["add", "--force", ".claude/plans/design/web.md"],
    );
    git(&checkout.root, &["commit", "--quiet", "-m", "Design"]);
    // Deleted upstream: thencee never wrote AGENTS.md, and Git tracks the plan.
    project.delete(AGENTS);
    project.delete(DESIGN);
    // Left out, as when the grant narrows or access is hidden.
    project.hide(SHIP);
    // Skipped: a later revision adds a file thencee won't write. Its title
    // tries to recolour the terminal.
    project.update(SKILL, &[("config/.env", "TOKEN=1\n")]);
    project.edit(SKILL, |skill| {
        skill["title"] = json!("\u{1b}[31mreview\u{1b}[0m\u{1b}]8;;https://x.test\u{7}");
    });
    let output = pull(&home, &checkout);

    assert_eq!(checkout.read("AGENTS.md"), agents);
    assert!(checkout.root.join(".claude/plans/design/web.md").exists());
    assert!(checkout.root.join(".codex/plans/ship.md").exists());
    assert!(checkout
        .root
        .join(".agents/skills/review/SKILL.md")
        .exists());
    assert!(checkout
        .root
        .join(".claude/skills/review/scripts/check.sh")
        .exists());
    // Only the memory copy thencee wrote for the deleted AGENTS.md goes.
    assert_eq!(
        output["removed"],
        json!([".thencee/memory/instructions/AGENTS.md"])
    );
    assert_eq!(
        output["kept"],
        json!([{"paths":[".claude/plans/design/web.md"],"file":".claude/plans/design/web.md","reason":"tracked"}])
    );
    assert_eq!(
        output["notInPull"],
        json!([
            ".agents/skills/review/",
            ".claude/skills/review/",
            ".codex/plans/ship.md"
        ])
    );
    assert_eq!(output["skipped"][0]["resourceId"], SKILL);
    let run = home.run(&checkout.root, &["pull"]);
    assert!(
        run.stdout.contains("Skipped:\n  review: ") && !run.stdout.contains('\u{1b}'),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout
            .contains("No longer in this pull; kept:\n  .agents/skills/review/\n"),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("Removed"), "{}", run.stdout);
}

#[test]
fn governed_projects_review_instruction_files() {
    let project = Project::start(true);
    let (home, checkout) = linked(&project);
    let output = pull(&home, &checkout);

    let (mut want, index) = expected(true);
    let scenario = fixture("pull-scenario.json");
    let blob = |id: &str| {
        let resource = scenario["resources"]
            .as_array()
            .unwrap()
            .iter()
            .find(|resource| resource["resourceId"] == id)
            .unwrap();
        resource["files"][0]["hash"].as_str().unwrap().to_owned()
    };
    // The app waits for a review before it installs instruction files,
    // whatever your role; thencee stages them for the same review. Here you
    // are the project's Owner.
    want.insert("AGENTS.md.incoming".into(), blob(AGENTS));
    want.insert("docs/CLAUDE.md.incoming".into(), blob(DOCS));
    assert_eq!(files(&checkout.root), want);
    assert_eq!(checkout.read(".thencee/memory/index.md"), index);
    assert_eq!(output["governed"], true);
    let reasons: Vec<_> = output["staged"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| (item["path"].clone(), item["reason"].clone()))
        .collect();
    assert_eq!(
        reasons,
        [
            (json!("AGENTS.md"), json!("review")),
            (json!("docs/CLAUDE.md"), json!("review"))
        ]
    );
    assert_eq!(output["kinds"]["memory"], counts(4, 0, 0, 0));

    // Nothing is there yet, so the summary says the team version waits for
    // review rather than that your version was kept.
    // The staged file's modification time stays when it isn't rewritten.
    let incoming = checkout.root.join("AGENTS.md.incoming");
    let written = fs::metadata(&incoming).unwrap().modified().unwrap();
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&incoming).unwrap());
    fs::remove_file(checkout.root.join("docs/CLAUDE.md.incoming")).unwrap();
    let run = home.run(&checkout.root, &["pull"]);
    assert!(
        run.stdout.contains(
            "Staged for review:\n  docs/CLAUDE.md: the team version is at docs/CLAUDE.md.incoming\n"
        ),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("Kept your version"), "{}", run.stdout);
    // An unchanged staged copy is neither rewritten nor listed again.
    assert!(!run.stdout.contains("  AGENTS.md"), "{}", run.stdout);
    assert!(run
        .stdout
        .contains("1 incoming version from earlier pulls still waits next to your files.\n"));
    assert_eq!(
        fs::metadata(&incoming).unwrap().modified().unwrap(),
        written
    );
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::MetadataExt::ino(&fs::metadata(&incoming).unwrap()),
        inode
    );
    let output = pull(&home, &checkout);
    let again: Vec<_> = output["staged"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| (item["localCopy"].clone(), item["stagedBefore"].clone()))
        .collect();
    assert_eq!(
        again,
        [(json!(false), json!(true)), (json!(false), json!(true))]
    );
}

#[test]
fn pull_needs_a_matching_link() {
    let project = Project::start(false);
    let home = Home::new();
    home.sign_in(&project.server.origin, json!({"write":true}));
    let checkout = Checkout::new("app", Some("https://github.com/org/app.git"));
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("Run `thencee link` first."));

    assert_eq!(home.run(&checkout.root, &["link"]).code, 0);
    home.sign_in("http://127.0.0.1:9", json!({"write":true}));
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains("Run `thencee link` again."),
        "{}",
        run.stderr
    );
}

#[test]
fn a_bad_download_fails_only_its_item() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let damaged = digest(project.text(SHIP).as_bytes());
    project
        .blobs
        .lock()
        .unwrap()
        .get_mut(&damaged)
        .unwrap()
        .push(b'!');
    project.edit(DOCS, |resource| {
        resource["files"][0].as_object_mut().unwrap().remove("size");
    });
    let mut huge = String::new();
    project.edit(SKILL, |resource| {
        let script = &mut resource["files"][1];
        assert_eq!(script["path"], "scripts/check.sh");
        script["size"] = json!(128 * 1024 * 1024 + 1);
        huge = script["hash"].as_str().unwrap().to_owned();
    });
    let run = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let failed: BTreeMap<String, String> = run.json()["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["path"].as_str().unwrap().to_owned(),
                item["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let no_size = |path: &str| {
        (
            path.to_owned(),
            format!("Couldn't download {path}: The service gave no size for it"),
        )
    };
    let too_large = |folder: &str| {
        (
            folder.to_owned(),
            format!(
                "Couldn't download {folder}/scripts/check.sh: It is larger than the service allows"
            ),
        )
    };
    assert_eq!(
        failed,
        BTreeMap::from([
            too_large(".agents/skills/review"),
            too_large(".claude/skills/review"),
            (
                ".codex/plans/ship.md".to_owned(),
                "Couldn't download .codex/plans/ship.md: Downloaded blob failed verification"
                    .to_owned()
            ),
            no_size(".thencee/memory/instructions/docs/CLAUDE.md"),
            no_size("docs/CLAUDE.md"),
        ])
    );
    // Everything else is written, and the oversized file is never asked for.
    assert!(checkout.root.join("AGENTS.md").exists());
    assert!(checkout.root.join(".claude/plans/design/web.md").exists());
    assert!(!checkout.root.join(".codex/plans/ship.md").exists());
    assert!(!checkout.root.join(".agents/skills/review").exists());
    assert!(project
        .server
        .find("GET", &format!("/v2/blobs/{PROJECT}/{huge}"))
        .is_empty());
}

#[cfg(unix)]
/// A pulled instruction file is yours to edit and share back, though Git
/// ignores it through thencee's exclude block.
#[test]
fn pulled_instruction_files_can_be_shared_back() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    assert!(exclude_block(&checkout).contains(&"/AGENTS.md".to_owned()));
    checkout.write("AGENTS.md", "Run the tests first.\n");
    let run = home.run(&checkout.root, &["share", "AGENTS.md"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let sent = project.server.find("POST", "/v2/sharing/selected");
    let change = sent.last().unwrap().json();
    assert_eq!(change["resource"]["resourceId"], AGENTS);
    let current = project.resources.lock().unwrap().clone();
    let shared = current.iter().find(|r| r["resourceId"] == AGENTS).unwrap();
    assert_eq!(change["baseRevision"], shared["revision"]);

    // Your own rules still decide.
    checkout.write(".gitignore", "AGENTS.md\n");
    let run = home.run(&checkout.root, &["share", "AGENTS.md"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stderr.contains("Git ignores AGENTS.md"),
        "{}",
        run.stderr
    );
}

/// Git quotes a path with characters outside ASCII when it prints one on a
/// line, as it prints the exclude file's in a linked worktree. A pulled
/// instruction file in a worktree of a checkout whose path has one is still
/// ignored only through thencee's block, so it can be shared back.
#[cfg(unix)]
#[test]
fn a_pulled_file_in_a_worktree_named_outside_ascii_can_be_shared_back() {
    let project = Project::start(false);
    let home = Home::new();
    home.sign_in(&project.server.origin, json!({"write":true}));
    let checkout = Checkout::new("équipe", Some("https://github.com/org/app.git"));
    let run = home.run(&checkout.root, &["link"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let other = add_worktree(&home, &checkout, "équipe-other");
    let run = home.run(&other, &["pull"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    fs::write(other.join("AGENTS.md"), "Run the tests first.\n").unwrap();
    let run = home.run(&other, &["share", "AGENTS.md"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
}

/// A share names the shared items pulled here that an assistant in the
/// current folder could read, as the app names the ones it showed one.
#[test]
fn shares_name_the_pulled_items_they_may_draw_on() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    let case = fixture("share-payload.json")["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["exposedSources"] != json!([]))
        .unwrap()
        .clone();
    checkout.write(
        ".claude/plans/next.md",
        case["contents"]["content.md"].as_str().unwrap(),
    );
    let share = |folder: &str, path: &str| {
        let run = home.run(&checkout.root.join(folder), &["share", path]);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        let sent = project.server.find("POST", "/v2/sharing/selected");
        sent.last().unwrap().json()["resource"].clone()
    };
    let sources = |ids: &[&str]| {
        let mut ids = ids.to_vec();
        ids.sort();
        json!(ids)
    };

    // At the root: what the app records there. The superseded memory, the
    // plans and docs/CLAUDE.md don't count.
    assert_eq!(share("", ".claude/plans/next.md"), case["resource"]);
    assert_eq!(
        case["resource"]["contextSources"],
        sources(&[MEMORY, NOTES, TOPIC, AGENTS, SKILL])
    );
    // In docs/, its instruction file counts too.
    assert_eq!(
        share("docs", "../.claude/plans/next.md")["contextSources"],
        sources(&[MEMORY, NOTES, TOPIC, AGENTS, DOCS, SKILL])
    );
    // An item deleted since the pull, or no longer readable, doesn't count.
    project.delete(SKILL);
    project.hide(TOPIC);
    assert_eq!(
        share("", ".claude/plans/next.md")["contextSources"],
        sources(&[MEMORY, NOTES, AGENTS])
    );
    // Nor is an item its own source.
    checkout.write("AGENTS.md", "Run the tests first.\n");
    assert_eq!(
        share("", "AGENTS.md")["contextSources"],
        sources(&[MEMORY, NOTES])
    );
}

/// A share names the pulled items it may draw on from the record of what
/// thencee pulled here. Where it can't name one, because the project no
/// longer shows you that item or the checkout has no record, it says so. In
/// a governed project leaving a source out could let more people read the
/// share, so it stops and sends nothing; elsewhere every member can read
/// every item, so it shares. An item the team deleted is left out, as the
/// app leaves it out, and the share says so.
#[test]
fn a_share_says_which_sources_it_cant_name() {
    for governed in [false, true] {
        let project = Project::start(governed);
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        let topic = pull_state(&checkout)["items"]
            .as_object()
            .unwrap()
            .iter()
            .find(|(_, id)| **id == TOPIC)
            .map(|(path, _)| path.clone())
            .unwrap();
        let shares = || project.server.find("POST", "/v2/sharing/selected").len();
        let share = |plan: &str| {
            checkout.write(".claude/plans/next.md", plan);
            home.run(
                &checkout.root,
                &["share", ".claude/plans/next.md", "--json"],
            )
        };
        let shared = |run: &Run, warnings: &[&str]| {
            assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
            assert_eq!(run.json()["warnings"], json!(warnings));
            let noted: String = warnings
                .iter()
                .map(|text| format!("Note: {text}\n"))
                .collect();
            assert_eq!(run.stderr, noted);
        };

        project.delete(SKILL);
        let deleted = "The team deleted the shared items thencee pulled to .agents/skills/review, \
                       .claude/skills/review, so, as in Orka for Mac, the share doesn't name them as \
                       sources.";
        shared(&share("Next steps.\n"), &[deleted]);
        let sources = &project.server.find("POST", "/v2/sharing/selected")[0].json()["resource"]
            ["contextSources"];
        assert!(
            !sources.as_array().unwrap().contains(&json!(SKILL)),
            "{sources}"
        );

        project.hide(TOPIC);
        let sent = shares();
        let run = share("More steps.\n");
        if governed {
            assert_eq!(run.code, 1, "{}", run.stdout);
            run.fails_with(
                "failed",
                &format!(
                    "Can't share “next”: you can no longer read the shared item \
                     thencee pulled to {topic}, so thencee can't name it as a source, and leaving \
                     it out could let more people read “next”. thencee sent \
                     nothing. If “next” doesn't draw on it, delete what thencee \
                     pulled there, pull, then share again."
                ),
            );
            assert_eq!(shares(), sent);
        } else {
            let unreadable = format!(
                "The project no longer shows you the shared item thencee pulled to {topic}, so \
                 the share doesn't name it as a source. Outside a governed project every member \
                 can read every item, so that changes no one's access."
            );
            shared(&run, &[&unreadable, deleted]);
        }

        fs::remove_file(record(&checkout)).unwrap();
        let sent = shares();
        let run = share("Last steps.\n");
        if governed {
            assert_eq!(run.code, 1, "{}", run.stdout);
            run.fails_with(
                "failed",
                "Can't share “next”: this checkout has no record of what \
                 thencee pulled here, so it can't name the shared items an assistant here may \
                 draw on, and leaving them out could let more people read \
                 “next”. thencee sent nothing. To fix it, pull: it names the \
                 files it has no record of writing. Move those and .thencee/ aside, pull again, \
                 then share.",
            );
            assert_eq!(shares(), sent);
        } else {
            shared(
                &run,
                &[
                    "This checkout has no record of what thencee pulled here, so the share names \
                   none of the shared items an assistant here may draw on. Outside a governed \
                   project every member can read every item, so that changes no one's access.",
                ],
            );
        }
    }
}

/// What thencee pulled here is the linked project's. Like the app, which
/// keeps the items it showed an assistant for each project, a share to
/// another project names none of them and says nothing about them, governed
/// or not, also when the checkout has no record of what thencee pulled.
#[test]
fn a_share_to_another_project_draws_on_nothing_pulled_here() {
    for governed in [false, true] {
        let project = Project::start(false);
        project.with_other(governed);
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        let share = |plan: &str, to: &str| {
            checkout.write(".claude/plans/next.md", plan);
            let run = home.run(
                &checkout.root,
                &["share", ".claude/plans/next.md", "--project", to, "--json"],
            );
            assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
            assert_eq!(run.stderr, "");
            assert_eq!(run.json()["warnings"], json!([]));
            let sent = project.server.find("POST", "/v2/sharing/selected");
            sent.last().unwrap().json()["resource"]["contextSources"].clone()
        };
        assert_eq!(share("Next steps.\n", OTHER), json!([]));
        // A share to the linked project still names them.
        assert_ne!(share("Next steps.\n", PROJECT), json!([]));
        fs::remove_file(record(&checkout)).unwrap();
        assert_eq!(share("More steps.\n", OTHER), json!([]));
    }
}

/// An instruction file you took from a staged copy counts as a source of a
/// share, as one a pull wrote does.
#[test]
fn a_taken_instruction_file_counts_as_a_source() {
    let project = Project::start(true);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    fs::rename(
        checkout.root.join("AGENTS.md.incoming"),
        checkout.root.join("AGENTS.md"),
    )
    .unwrap();
    let sources = |plan: &str| {
        checkout.write(".claude/plans/next.md", plan);
        let run = home.run(&checkout.root, &["share", ".claude/plans/next.md"]);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        let sent = project.server.find("POST", "/v2/sharing/selected");
        sent.last().unwrap().json()["resource"]["contextSources"].clone()
    };
    assert!(sources("Next steps.\n")
        .as_array()
        .unwrap()
        .contains(&json!(AGENTS)));
    pull(&home, &checkout);
    assert!(sources("More steps.\n")
        .as_array()
        .unwrap()
        .contains(&json!(AGENTS)));

    // It still counts while a newer version waits for review.
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    pull(&home, &checkout);
    assert!(sources("Last steps.\n")
        .as_array()
        .unwrap()
        .contains(&json!(AGENTS)));

    // And after a pull that fails the item, here as its newest version
    // arrives damaged.
    let newest = "Newest team rules.\n";
    project.update(AGENTS, &[("content.md", newest)]);
    project
        .blobs
        .lock()
        .unwrap()
        .get_mut(&digest(newest.as_bytes()))
        .unwrap()
        .push(b'!');
    let run = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert_eq!(
        run.json()["failed"][0]["path"],
        "AGENTS.md",
        "{}",
        run.stdout
    );
    assert!(sources("Final steps.\n")
        .as_array()
        .unwrap()
        .contains(&json!(AGENTS)));
}

/// A staged copy you took is the item until a pull finds it gone, also once
/// the project no longer shows you that item, so in a governed project a
/// share that may draw on it stops: whether or not a pull ran since you took
/// it, and for a skill you took from `.thencee/incoming/skills/` too. Once
/// you delete it and pull, as the share says, it no longer counts.
#[test]
fn a_taken_copy_of_an_item_you_can_no_longer_read_stops_a_share() {
    let skill = [".agents/skills/review", ".claude/skills/review"];
    for (item, pulled) in [
        (AGENTS, true),
        (AGENTS, false),
        (SKILL, true),
        (SKILL, false),
    ] {
        let project = Project::start(true);
        let (home, checkout) = linked(&project);
        let places: &[&str] = if item == SKILL {
            // Skill folders of yours, so the pull stages the team's.
            for place in skill {
                checkout.write(&format!("{place}/SKILL.md"), "My review skill.\n");
            }
            &skill
        } else {
            &["AGENTS.md"]
        };
        pull(&home, &checkout);
        for place in places {
            let place = checkout.root.join(place);
            if item == SKILL {
                fs::remove_dir_all(&place).unwrap();
                copy_folder(
                    &checkout.root.join(".thencee/incoming/skills/review"),
                    &place,
                );
            } else {
                fs::rename(checkout.root.join("AGENTS.md.incoming"), &place).unwrap();
            }
        }
        // A pull after you take it, and one after the item is hidden, or none.
        if pulled {
            pull(&home, &checkout);
        }
        project.hide(item);
        if pulled {
            pull(&home, &checkout);
        }
        let share = || {
            checkout.write(".claude/plans/next.md", "Next steps.\n");
            home.run(
                &checkout.root,
                &["share", ".claude/plans/next.md", "--json"],
            )
        };
        let run = share();
        assert_eq!(run.code, 1, "{}", run.stdout);
        let (what, it, source) = match places {
            [place] => (
                format!("the shared item thencee pulled to {place}"),
                "it",
                "a source",
            ),
            _ => (
                format!("the shared items thencee pulled to {}", places.join(", ")),
                "them",
                "sources",
            ),
        };
        run.fails_with(
            "failed",
            &format!(
                "Can't share “next”: you can no longer read {what}, so thencee can't name {it} as \
                 {source}, and leaving {it} out could let more people read “next”. thencee sent \
                 nothing. If “next” doesn't draw on {it}, delete what thencee pulled there, pull, \
                 then share again."
            ),
        );
        assert!(!project.server.requests().iter().any(sends));

        for place in places {
            let place = checkout.root.join(place);
            if item == SKILL {
                fs::remove_dir_all(place).unwrap();
            } else {
                fs::remove_file(place).unwrap();
            }
        }
        pull(&home, &checkout);
        let run = share();
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    }
}

/// Whether a request sent anything to share: a file or a share.
fn sends(request: &Request) -> bool {
    request.method == "PUT" || request.path() == "/v2/sharing/selected"
}

/// What a share says of the review skill once the team deleted it.
const DELETED_SKILL: &str = "The team deleted the shared items thencee pulled to .agents/skills/review, .claude/skills/review, so, as in Orka for Mac, the share doesn't name them as sources.";

/// The places of `item`, the instruction file or the review skill.
fn places(item: &str) -> &'static [&'static str] {
    if item == SKILL {
        &[".agents/skills/review", ".claude/skills/review"]
    } else {
        &["AGENTS.md"]
    }
}

/// Takes the staged copy of `item` as you would: renames `AGENTS.md.incoming`
/// to `AGENTS.md`, or moves the skill's copy to `.claude/skills/review` and
/// copies it to `.agents/skills/review`, in place of what was there.
fn take_staged(checkout: &Checkout, item: &str) {
    let root = &checkout.root;
    if item == SKILL {
        let incoming = root.join(".thencee/incoming/skills/review");
        for place in places(SKILL) {
            let _ = fs::remove_dir_all(root.join(place));
        }
        copy_folder(&incoming, &root.join(".agents/skills/review"));
        fs::rename(&incoming, root.join(".claude/skills/review")).unwrap();
    } else {
        fs::rename(root.join("AGENTS.md.incoming"), root.join("AGENTS.md")).unwrap();
    }
}

/// Shares a plan from the checkout's root to `project`, or to the linked
/// one, and returns the run.
fn share_plan(home: &Home, checkout: &Checkout, project: Option<&str>) -> Run {
    checkout.write(".claude/plans/next.md", "Next steps.\n");
    let mut args = vec!["share", ".claude/plans/next.md", "--json"];
    args.extend(project.map(|id| ["--project", id]).into_iter().flatten());
    home.run(&checkout.root, &args)
}

/// The sources the last share sent named.
fn last_sources(project: &Project) -> Value {
    let sent = project.server.find("POST", "/v2/sharing/selected");
    sent.last().unwrap().json()["resource"]["contextSources"].clone()
}

/// A staged copy you took is the item also once the team has a newer
/// version, which the next pull stages beside it, also a pull that stops
/// before it saves its record again: a share names it, and in a governed
/// project, one stops once the project no longer shows it.
#[test]
fn a_taken_copy_stays_the_item_when_the_team_updates_it() {
    for (item, stopped) in [
        (AGENTS, false),
        (AGENTS, true),
        (SKILL, false),
        (SKILL, true),
    ] {
        let project = Project::start(true);
        let (home, checkout) = linked(&project);
        if item == SKILL {
            // Skill folders of yours, so the pull stages the team's.
            for place in places(SKILL) {
                checkout.write(&format!("{place}/SKILL.md"), "My review skill.\n");
            }
        }
        pull(&home, &checkout);
        take_staged(&checkout, item);
        let file = if item == SKILL {
            "SKILL.md"
        } else {
            "content.md"
        };
        project.update(item, &[(file, "Newer team version.\n")]);
        match stopped {
            true => stopped_pull(&home, &checkout),
            false => drop(pull(&home, &checkout)),
        }
        let run = share_plan(&home, &checkout, None);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        let sources = last_sources(&project);
        assert!(
            sources.as_array().unwrap().contains(&json!(item)),
            "{sources}"
        );

        project.hide(item);
        pull(&home, &checkout);
        let run = share_plan(&home, &checkout, None);
        assert_eq!(run.code, 1, "{}", run.stdout);
        let (what, named) = match places(item) {
            [place] => ("item", place.to_string()),
            all => ("items", all.join(", ")),
        };
        run.fails_with(
            "failed",
            &format!("Can't share “next”: you can no longer read the shared {what} thencee pulled to {named},"),
        );
    }
}

/// A staged copy you took of an item the team then deleted stays the item
/// while it is there, also once a pull finds the item deleted: a share
/// leaves it out and says so, as it does for a file a pull wrote.
#[test]
fn a_taken_copy_of_a_deleted_item_is_noted() {
    for item in [AGENTS, SKILL] {
        let project = Project::start(true);
        let (home, checkout) = linked(&project);
        if item == SKILL {
            for place in places(SKILL) {
                checkout.write(&format!("{place}/SKILL.md"), "My review skill.\n");
            }
        }
        pull(&home, &checkout);
        project.delete(item);
        take_staged(&checkout, item);
        pull(&home, &checkout);
        let run = share_plan(&home, &checkout, None);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        let (what, it, source) = match places(item) {
            [place] => (
                format!("the shared item thencee pulled to {place}"),
                "it",
                "a source",
            ),
            all => (
                format!("the shared items thencee pulled to {}", all.join(", ")),
                "them",
                "sources",
            ),
        };
        assert_eq!(
            run.json()["warnings"],
            json!([format!(
                "The team deleted {what}, so, as in Orka for Mac, the share doesn't name {it} as {source}."
            )])
        );
    }
}

/// A skill that a pull wrote and that you change all of before the next
/// pull is still the item once that pull stopped before it saved its record
/// again: in a governed project a share stops once the project no longer
/// shows it, as it does for a skill a whole pull wrote.
#[test]
fn a_skill_a_stopped_pull_wrote_stays_the_item_once_you_change_it() {
    let project = Project::start(true);
    let (home, checkout) = linked(&project);
    stopped_pull(&home, &checkout);
    for place in places(SKILL) {
        checkout.write(&format!("{place}/SKILL.md"), "My review skill.\n");
        checkout.write(&format!("{place}/scripts/check.sh"), "exit 1\n");
    }
    project.hide(SKILL);
    let run = share_plan(&home, &checkout, None);
    assert_eq!(run.code, 1, "{}", run.stdout);
    run.fails_with(
        "failed",
        "Can't share “next”: you can no longer read the shared items thencee pulled to \
         .agents/skills/review, .claude/skills/review,",
    );
    assert!(!project.server.requests().iter().any(sends));
}

/// A skill that a pull which stopped on the way wrote, and whose SKILL.md
/// you then changed, is still the item once the team deletes it: the pull
/// that finds it deleted keeps the folders, as they have a file the record
/// doesn't name, and a share says the team deleted the skill.
#[test]
fn a_skill_a_stopped_pull_wrote_and_you_changed_is_noted_once_deleted() {
    for governed in [false, true] {
        let project = Project::start(governed);
        let (home, checkout) = linked(&project);
        stopped_pull(&home, &checkout);
        for place in places(SKILL) {
            checkout.write(&format!("{place}/SKILL.md"), "My review skill.\n");
        }
        project.delete(SKILL);
        pull(&home, &checkout);
        for place in places(SKILL) {
            assert_eq!(
                checkout.read(&format!("{place}/SKILL.md")),
                "My review skill.\n"
            );
        }
        let run = share_plan(&home, &checkout, None);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert_eq!(run.json()["warnings"], json!([DELETED_SKILL]));
    }
}

/// In a governed project, a staged copy you took and then changed may hold
/// the item's text, so until the item's next pull it counts: a share stops
/// once the project no longer shows the item, rather than send what you made
/// of it without a word. The next pull that has the item records the place
/// as yours, as it does a staged copy you change before then, and a share
/// after it doesn't count the place.
#[test]
fn a_taken_copy_you_change_counts_until_the_items_next_pull() {
    for (item, pulled) in [
        (AGENTS, false),
        (AGENTS, true),
        (SKILL, false),
        (SKILL, true),
    ] {
        let project = Project::start(true);
        let (home, checkout) = linked(&project);
        if item == SKILL {
            for place in places(SKILL) {
                checkout.write(&format!("{place}/SKILL.md"), "My review skill.\n");
            }
        }
        pull(&home, &checkout);
        take_staged(&checkout, item);
        for place in places(item) {
            let file = match item == SKILL {
                true => format!("{place}/SKILL.md"),
                false => place.to_string(),
            };
            checkout.write(&file, "My version of the team's text.\n");
        }
        if pulled {
            pull(&home, &checkout);
        }
        project.hide(item);
        let run = share_plan(&home, &checkout, None);
        if pulled {
            assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
            assert_eq!(run.json()["warnings"], json!([]));
        } else {
            assert_eq!(run.code, 1, "{}", run.stdout);
            assert!(!project.server.requests().iter().any(sends));
        }
    }
}

/// In a governed project, no pull replaces a staged copy you changed, so
/// the place beside it keeps counting as the item past the item's next
/// pull: a share stops once the project no longer shows the item. Once you
/// delete that copy, the next pull stages it again, and the place is yours.
#[test]
fn a_staged_copy_you_change_keeps_the_place_beside_it_counted() {
    for deleted in [false, true] {
        let project = Project::start(true);
        let (home, checkout) = linked(&project);
        checkout.write("AGENTS.md", "My instructions.\n");
        pull(&home, &checkout);
        checkout.write("AGENTS.md.incoming", "The team's text, as I merged it.\n");
        if deleted {
            fs::remove_file(checkout.root.join("AGENTS.md.incoming")).unwrap();
        }
        pull(&home, &checkout);
        project.hide(AGENTS);
        let run = share_plan(&home, &checkout, None);
        if deleted {
            assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
            assert_eq!(run.json()["warnings"], json!([]));
        } else {
            assert_eq!(
                checkout.read("AGENTS.md.incoming"),
                "The team's text, as I merged it.\n"
            );
            assert_eq!(run.code, 1, "{}", run.stdout);
            assert!(!project.server.requests().iter().any(sends));
        }
    }
}

/// A pull stopped after it staged a copy still counts that copy as staged
/// once you take it, so in a governed project a share stops once the
/// project no longer shows the item.
#[test]
fn a_copy_a_stopped_pull_staged_counts_once_you_take_it() {
    let project = Project::start(true);
    let (home, checkout) = linked(&project);
    stopped_pull(&home, &checkout);
    take_staged(&checkout, AGENTS);
    project.hide(AGENTS);
    let run = share_plan(&home, &checkout, None);
    assert_eq!(run.code, 1, "{}", run.stdout);
    run.fails_with(
        "failed",
        "Can't share “next”: you can no longer read the shared item thencee pulled to AGENTS.md,",
    );
}

/// What a pull put here stays its project's. Once you link the checkout to
/// another project and pull that one, a share to it names none of the first
/// project's items and says nothing of them, as the app keeps the items it
/// showed an assistant for each project, and a share back to the first names
/// that project's items still here, as before. In a governed project it
/// stops for one the project no longer shows you.
#[test]
fn items_stay_their_projects_when_you_link_another() {
    for governed in [false, true] {
        let project = Project::start(governed);
        project.with_other(governed);
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        let share = |to: &str| share_plan(&home, &checkout, Some(to));
        let run = share(PROJECT);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        let before = last_sources(&project);
        assert!(
            before.as_array().unwrap().contains(&json!(SKILL)),
            "{before}"
        );

        let relink = |to: &str| {
            let run = home.run(&checkout.root, &["link", "--project", to]);
            assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
            pull(&home, &checkout);
        };
        relink(OTHER);
        let run = share(OTHER);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert_eq!(run.stderr, "");
        assert_eq!(run.json()["warnings"], json!([]));
        assert_eq!(last_sources(&project), json!([]));
        let run = share(PROJECT);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert_eq!(last_sources(&project), before);

        // And when you link it back, and pull.
        relink(PROJECT);
        let run = share(PROJECT);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert_eq!(last_sources(&project), before);

        relink(OTHER);
        project.hide(SKILL);
        let run = share(PROJECT);
        if governed {
            assert_eq!(run.code, 1, "{}", run.stdout);
            run.fails_with(
                "failed",
                "Can't share “next”: you can no longer read the shared items thencee pulled to \
                 .agents/skills/review, .claude/skills/review,",
            );
        } else {
            assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
            assert!(run
                .stderr
                .contains(".agents/skills/review, .claude/skills/review"));
        }
    }
}

/// A pull for another project never takes a place that a pull for the first
/// one recorded for its item: where you changed the first project's skill,
/// the other project's skill of the same name goes beside it, and the
/// folder stays the first project's item. So a share to the other project
/// names nothing there, and one to the first counts the skill still.
#[test]
fn a_place_stays_its_projects_item_when_another_has_one_there() {
    for governed in [false, true] {
        let project = Project::start(governed);
        project.with_other(governed);
        project.add_other(SKILL, OTHER_SKILL, &[("SKILL.md", "Their review.\n")]);
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        for place in places(SKILL) {
            checkout.write(&format!("{place}/SKILL.md"), "My review skill.\n");
        }
        let run = home.run(&checkout.root, &["link", "--project", OTHER]);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        pull(&home, &checkout);
        assert_eq!(
            checkout.read(".thencee/incoming/skills/review/SKILL.md"),
            "Their review.\n"
        );
        let run = share_plan(&home, &checkout, Some(OTHER));
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert_eq!(last_sources(&project), json!([]));

        project.hide(SKILL);
        let run = share_plan(&home, &checkout, Some(PROJECT));
        let named = ".agents/skills/review, .claude/skills/review";
        if governed {
            assert_eq!(run.code, 1, "{}", run.stdout);
            run.fails_with(
                "failed",
                &format!("Can't share “next”: you can no longer read the shared items thencee pulled to {named},"),
            );
        } else {
            assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
            assert!(run.stderr.contains(named), "{}", run.stderr);
        }
    }
}

#[test]
fn an_unchanged_skill_keeps_its_project_after_relinking() {
    for identical in [false, true] {
        let project = Project::start(true);
        project.with_other(true);
        let original = project.add_other_review_skill(identical);
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        let run = home.run(&checkout.root, &["link", "--project", OTHER]);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        pull(&home, &checkout);

        let state = pull_state(&checkout);
        for place in places(SKILL) {
            for (file, text) in &original {
                assert_eq!(checkout.read(&format!("{place}/{file}")), *text);
            }
            assert_eq!(state["items"][place], SKILL);
        }
        assert_eq!(state["projects"][SKILL], PROJECT);
        let run = share_plan(&home, &checkout, Some(OTHER));
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert_eq!(last_sources(&project), json!([]));
        let run = share_plan(&home, &checkout, Some(PROJECT));
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert!(last_sources(&project)
            .as_array()
            .unwrap()
            .contains(&json!(SKILL)));

        project.update(SKILL, &[("SKILL.md", "Updated original review.\n")]);
        let run = home.run(&checkout.root, &["link", "--project", PROJECT]);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        pull(&home, &checkout);
        for place in places(SKILL) {
            assert_eq!(
                checkout.read(&format!("{place}/SKILL.md")),
                "Updated original review.\n"
            );
        }
    }
}

fn pull_with_reused_resource_id(deleted: bool) {
    let project = Project::start(false);
    project.with_other(false);
    project.add_other(SKILL, SKILL, &[("SKILL.md", "Other review skill.\n")]);
    {
        let mut items = project.other_items.lock().unwrap();
        items[0]["logicalPath"] = json!("other-review");
        if deleted {
            items[0]["deleted"] = json!(true);
            items[0]["files"] = json!([]);
        }
    }
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    let original_record = fs::read(record(&checkout)).unwrap();
    let original_files = files(&checkout.root);
    let run = home.run(&checkout.root, &["link", "--project", OTHER]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let run = home.run(&checkout.root, &["pull", "--json"]);
    run.fails_with(
        "failed",
        &format!("Resource {SKILL} is already recorded for another project"),
    );
    assert!(run.json()["error"]["message"]
        .as_str()
        .unwrap()
        .contains("separate checkout"));
    assert_eq!(fs::read(record(&checkout)).unwrap(), original_record);
    assert_eq!(files(&checkout.root), original_files);

    if !deleted {
        let id = uuid::Uuid::new_v5(
            &uuid::Uuid::NAMESPACE_URL,
            format!("orka:{OTHER}:skill:other-review").as_bytes(),
        )
        .to_string();
        project.other_items.lock().unwrap()[0]["resourceId"] = json!(id);
        pull(&home, &checkout);
        let state = pull_state(&checkout);
        assert_eq!(state["items"][".agents/skills/other-review"], id);
        assert_eq!(state["items"][".agents/skills/review"], SKILL);
        assert_eq!(state["projects"][SKILL], PROJECT);
    }
}

#[test]
fn a_pull_refuses_a_live_resource_id_reused_in_another_project() {
    pull_with_reused_resource_id(false);
}

#[test]
fn a_pull_refuses_a_deleted_resource_id_reused_in_another_project() {
    pull_with_reused_resource_id(true);
}

#[test]
fn a_staged_skill_keeps_its_project_after_relinking() {
    for identical in [false, true] {
        let project = Project::start(true);
        project.with_other(true);
        let original = project.add_other_review_skill(identical);
        let (home, checkout) = linked(&project);
        approve_fixture(&home, &project, OTHER, OTHER_SKILL);
        for place in places(SKILL) {
            checkout.write(&format!("{place}/SKILL.md"), "My local skill.\n");
        }
        pull(&home, &checkout);
        let run = home.run(&checkout.root, &["link", "--project", OTHER]);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        let run = home.run(&checkout.root, &["pull", "--json"]);
        assert_eq!(run.code, 1, "{}", run.stdout);
        assert!(run.json()["failed"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("Another project supplied"));

        let state = pull_state(&checkout);
        for (file, text) in &original {
            let path = format!(".thencee/incoming/skills/review/{file}");
            assert_eq!(checkout.read(&path), *text);
            assert_eq!(state["stagedItems"][path], SKILL);
        }
        assert_eq!(state["projects"][SKILL], PROJECT);

        // A pull can write to an empty place. The existing incoming copy
        // still belongs to its project, even when its bytes happen to match.
        for place in places(SKILL) {
            fs::remove_dir_all(checkout.root.join(place)).unwrap();
        }
        pull(&home, &checkout);
        for place in places(SKILL) {
            assert_eq!(pull_state(&checkout)["items"][place], OTHER_SKILL);
        }
        let run = share_plan(&home, &checkout, Some(PROJECT));
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert!(!last_sources(&project)
            .as_array()
            .unwrap()
            .contains(&json!(SKILL)));
    }
}

/// A share never names an item that names the shared item as a source,
/// directly or through other items: the service refuses that cycle. Here a
/// teammate's memory draws on your AGENTS.md, and the review skill on that
/// memory. Where the project isn't governed, every member can read every
/// item, so sharing AGENTS.md again leaves both out. In a governed project,
/// sources decide who can read an item, and leaving one out could let people
/// who can't read it read AGENTS.md, so the share stops and sends nothing.
#[test]
fn a_share_never_names_an_item_that_names_it() {
    for governed in [false, true] {
        let project = Project::start(governed);
        project.edit(NOTES, |notes| notes["contextSources"] = json!([AGENTS]));
        project.edit(SKILL, |skill| skill["contextSources"] = json!([NOTES]));
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        checkout.write("AGENTS.md", "Run the tests first.\n");
        let run = home.run(&checkout.root, &["share", "AGENTS.md"]);
        if governed {
            assert_eq!(run.code, 1, "{}", run.stdout);
            assert_eq!(
                run.stderr,
                "thencee: Can't share “AGENTS.md”: “notes.md”, which thencee pulled here, names \
                 it as a source, directly or through other items. The service refuses such a \
                 source, and leaving it out could let people who can't read “notes.md” read \
                 “AGENTS.md”, so thencee sent nothing.\n"
            );
            assert!(!project.server.requests().iter().any(sends));
        } else {
            assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
            let sent = project.server.find("POST", "/v2/sharing/selected");
            assert_eq!(
                sent.last().unwrap().json()["resource"]["contextSources"],
                json!([MEMORY, TOPIC])
            );
        }
    }
}

/// The service takes at most 100 sources for an item, counting those it
/// already names. Like the app, thencee never leaves one out to fit: a share
/// that would name more stops before it sends anything.
#[test]
fn a_share_names_at_most_100_sources() {
    let project = Project::start(false);
    // A share at the root draws on five items; 95 more memories make 100.
    for number in 0..95 {
        let id = format!("7a000000-0000-4000-8000-{number:012}");
        let text = format!("Fact {number}.\n");
        project.add(
            MEMORY,
            &id,
            &format!("knowledge/{id}.md"),
            &[("content.md", &text)],
        );
    }
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    checkout.write(".claude/plans/next.md", "Next steps.\n");
    let run = home.run(&checkout.root, &["share", ".claude/plans/next.md"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let sent = project.server.find("POST", "/v2/sharing/selected");
    let sources = sent.last().unwrap().json()["resource"]["contextSources"].clone();
    assert_eq!(sources.as_array().unwrap().len(), 100);

    // With one the plan already names, that's 101.
    project.edit(SHIP, |ship| {
        ship["contextSources"] = json!(["7b000000-0000-4000-8000-000000000001"])
    });
    checkout.write(".codex/plans/ship.md", "# Ship it\n\nOn Friday.\n");
    let before = project.server.requests().len();
    let run = home.run(&checkout.root, &["share", ".codex/plans/ship.md"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert_eq!(
        run.stderr,
        "thencee: Can't share “Ship it”: it would name 101 shared items as its sources, and the \
         service takes at most 100, so thencee sent nothing.\n"
    );
    assert!(!project.server.requests()[before..].iter().any(sends));
}

/// Taking the team version of a file you already had leaves the file yours:
/// Git still shows it and a deletion upstream doesn't remove it.
#[test]
fn taking_the_staged_version_of_your_file_keeps_it_yours() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    checkout.write("AGENTS.md", "My own rules, not committed yet.\n");
    let first = pull(&home, &checkout);
    assert_eq!(first["staged"][0]["reason"], "unrecorded");
    fs::rename(
        checkout.root.join("AGENTS.md.incoming"),
        checkout.root.join("AGENTS.md"),
    )
    .unwrap();
    pull(&home, &checkout);
    assert!(untracked(&checkout).contains(&"AGENTS.md".to_owned()));
    assert!(!exclude_block(&checkout).contains(&"/AGENTS.md".to_owned()));

    project.delete(AGENTS);
    let third = pull(&home, &checkout);
    assert!(
        !third["removed"]
            .as_array()
            .unwrap()
            .contains(&json!("AGENTS.md")),
        "{}",
        third["removed"]
    );
    assert_eq!(checkout.read("AGENTS.md"), project.text(AGENTS));
}

/// A file of yours at the staged copy's place that already has the team
/// version, one you made or one Git tracks, stays yours: a pull doesn't
/// record, hide or remove it, doesn't fail, and names it once, with the
/// files of yours that already have the team's text.
#[test]
fn an_incoming_file_of_yours_with_the_team_version_stays_yours() {
    for tracked in [false, true] {
        let project = Project::start(false);
        let (home, checkout) = linked(&project);
        checkout.write("AGENTS.md", "My own rules.\n");
        checkout.write("AGENTS.md.incoming", &project.text(AGENTS));
        if tracked {
            git(&checkout.root, &["add", "AGENTS.md", "AGENTS.md.incoming"]);
            git(&checkout.root, &["commit", "--quiet", "-m", "Mine"]);
        }
        let run = home.run(&checkout.root, &["pull"]);
        assert_eq!(run.code, 0, "{tracked}: {}{}", run.stdout, run.stderr);
        assert!(
            run.stdout.contains(
                "Already the team version, but thencee has no record of writing these. If an \
                 earlier pull wrote them, delete them and pull again:\n  AGENTS.md.incoming\n"
            ),
            "{tracked}: {}",
            run.stdout
        );
        let run = home.run(&checkout.root, &["pull"]);
        assert_eq!(run.code, 0, "{tracked}: {}{}", run.stdout, run.stderr);
        assert!(
            !run.stdout.contains("AGENTS.md"),
            "{tracked}: {}",
            run.stdout
        );
        let output = pull(&home, &checkout);
        assert_eq!(output["staged"][0]["path"], "AGENTS.md");
        assert_eq!(output["yours"], json!(["AGENTS.md.incoming"]));
        assert!(pull_state(&checkout)["staged"]
            .get("AGENTS.md.incoming")
            .is_none());
        if !tracked {
            assert!(untracked(&checkout).contains(&"AGENTS.md.incoming".to_owned()));
        }

        project.delete(AGENTS);
        pull(&home, &checkout);
        assert_eq!(checkout.read("AGENTS.md.incoming"), project.text(AGENTS));
    }
}

/// A committed file at the staged copy's place is never replaced.
#[test]
fn staging_never_replaces_a_tracked_incoming_file() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    checkout.write("AGENTS.md", "Committed rules.\n");
    checkout.write(
        "AGENTS.md.incoming",
        "A committed file that uses this name.\n",
    );
    git(&checkout.root, &["add", "AGENTS.md", "AGENTS.md.incoming"]);
    git(&checkout.root, &["commit", "--quiet", "-m", "Mine"]);
    let run = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let failed = run.json()["failed"].clone();
    assert_eq!(failed[0]["path"], "AGENTS.md");
    // Moving it aside would delete it in Git.
    assert_eq!(
        failed[0]["reason"],
        "Git tracks AGENTS.md.incoming, so thencee left it alone and didn't stage the new \
         team version. Rename it with `git mv`, or remove it with `git rm` if Git doesn't \
         need it, then pull again."
    );
    assert_eq!(
        checkout.read("AGENTS.md.incoming"),
        "A committed file that uses this name.\n"
    );
    assert_eq!(git(&checkout.root, &["status", "--porcelain"]), "");

    fs::remove_file(checkout.root.join("AGENTS.md.incoming")).unwrap();
    let run = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert_eq!(run.json()["failed"][0], failed[0]);
    assert!(!checkout.root.join("AGENTS.md.incoming").exists());
    assert_eq!(
        git(&checkout.root, &["status", "--porcelain"]),
        " D AGENTS.md.incoming\n"
    );
}

/// Your edits to a staged copy stay: a pull with nothing new leaves them, and
/// a newer team version isn't written over them.
#[test]
fn edits_to_a_staged_copy_are_kept() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    checkout.write("AGENTS.md", "My own rules.\n");
    pull(&home, &checkout);
    checkout.write(
        "AGENTS.md.incoming",
        "Half-merged: my rules plus the team's.\n",
    );
    let output = pull(&home, &checkout);
    assert_eq!(output["staged"][0]["stagedBefore"], true);
    assert_eq!(
        checkout.read("AGENTS.md.incoming"),
        "Half-merged: my rules plus the team's.\n"
    );

    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stdout.contains(
            "Couldn't write:\n  AGENTS.md: AGENTS.md.incoming changed since thencee staged it, so thencee left it alone"
        ),
        "{}",
        run.stdout
    );
    assert_eq!(
        checkout.read("AGENTS.md.incoming"),
        "Half-merged: my rules plus the team's.\n"
    );
    // Your edits make it yours, so Git shows it, and the next pull says the
    // same.
    assert!(
        untracked(&checkout).contains(&"AGENTS.md.incoming".to_owned()),
        "{:?}",
        untracked(&checkout)
    );
    let again = home.run(&checkout.root, &["pull"]);
    assert_eq!(again.code, 1);
    assert!(
        again
            .stdout
            .contains("AGENTS.md: AGENTS.md.incoming changed since thencee staged it"),
        "{}",
        again.stdout
    );

    // A staged copy nobody changed takes the newer version.
    fs::remove_file(checkout.root.join("AGENTS.md.incoming")).unwrap();
    pull(&home, &checkout);
    project.update(AGENTS, &[("content.md", "Newest team rules.\n")]);
    pull(&home, &checkout);
    assert_eq!(checkout.read("AGENTS.md.incoming"), "Newest team rules.\n");
}

/// A staged skill you changed stays whole while a newer version waits.
#[test]
fn edits_to_a_staged_skill_keep_it_whole() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    checkout.write(".agents/skills/review/SKILL.md", "My review.\n");
    project.update(SKILL, &[("SKILL.md", "Team review.\n")]);
    let output = pull(&home, &checkout);
    let incoming = ".thencee/incoming/skills/review";
    assert_eq!(output["staged"][0]["incoming"], incoming);
    let staged: BTreeMap<String, String> = files(&checkout.root)
        .into_iter()
        .filter(|(path, _)| path.starts_with(incoming))
        .collect();
    assert_eq!(staged.len(), 2);
    checkout.write(&format!("{incoming}/SKILL.md"), "Half-merged review.\n");

    project.update(SKILL, &[("SKILL.md", "Newer team review.\n")]);
    let run = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(run.code, 1);
    run.fails_with("failed", "Couldn't write 1 shared item.");
    assert_eq!(run.json()["failed"][0]["path"], ".agents/skills/review");
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 1);
    assert!(
        run.stdout
            .contains(&format!("{incoming} changed since thencee staged it")),
        "{}",
        run.stdout
    );
    let now = files(&checkout.root);
    for path in staged.keys() {
        assert!(now.contains_key(path), "{path}");
    }
    assert_eq!(
        checkout.read(&format!("{incoming}/SKILL.md")),
        "Half-merged review.\n"
    );
}

/// In a checkout linked on another server, `THENCEE_TOKEN` without
/// `THENCEE_SERVER` never goes to Orka Cloud.
#[test]
fn a_token_needs_its_server_in_a_checkout_linked_elsewhere() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    // Signed out; the link stays.
    fs::remove_file(home.state("config.json")).unwrap();
    checkout.write("AGENTS.md", "Rules.\n");
    // Requests for Orka Cloud go through this proxy, which refuses them.
    let cloud = Server::start(|_| reply(502, json!({})));
    for args in [
        &["status"][..],
        &["link"],
        &["pull"],
        &["share", "AGENTS.md"],
    ] {
        let run = home.run_with(
            &checkout.root,
            args,
            &[
                ("THENCEE_TOKEN", OTHER_CREDENTIAL),
                ("HTTPS_PROXY", &cloud.origin),
            ],
        );
        assert_eq!(run.code, 2, "{args:?}: {}{}", run.stdout, run.stderr);
        assert!(
            run.stderr.contains(&format!(
                "this checkout is linked on {}. Set THENCEE_SERVER",
                project.server.origin
            )),
            "{args:?}: {}",
            run.stderr
        );
        run.shows_no_secret();
    }
    assert!(cloud.requests().is_empty());

    // With its server named, the token works there.
    let run = home.run_with(
        &checkout.root,
        &["status"],
        &[
            ("THENCEE_TOKEN", OTHER_CREDENTIAL),
            ("THENCEE_SERVER", &project.server.origin),
        ],
    );
    assert!(
        run.stdout
            .contains(&format!("Server: {}\n", project.server.origin)),
        "{}",
        run.stdout
    );
}

#[test]
fn a_pull_waiting_for_sign_in_cannot_read_a_project_the_checkout_left() {
    let (entered, reached_credential) = mpsc::sync_channel(1);
    let (release, wait_for_relink) = mpsc::sync_channel(1);
    let wait_for_relink = Mutex::new(wait_for_relink);
    let server = Server::start(move |request| match request.path() {
        "/v2/projects" => reply(
            200,
            json!([
                {"id":PROJECT,"name":"Original project","role":"owner","sources":[]},
                {"id":OTHER,"name":"New project","role":"owner","sources":[]},
            ]),
        ),
        "/v2/cli/credential" => {
            assert_eq!(request.bearer(), Some(OTHER_CREDENTIAL));
            entered.send(()).unwrap();
            wait_for_relink
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(20))
                .unwrap();
            reply(
                200,
                json!({"accountId":ACCOUNT,"grant":{"projectIds":[PROJECT,OTHER]}}),
            )
        }
        "/v2/sync/pull" => reply(200, json!({"events":[]})),
        "/v2/projects/capabilities" | "/v2/instance" => reply(200, json!({})),
        _ => unexpected(request),
    });
    let home = Home::new();
    home.sign_in(&server.origin, json!({"projectIds":[PROJECT,OTHER]}));
    let checkout = Checkout::new("relinked", None);
    let initial = home.run(&checkout.root, &["link", "--project", PROJECT]);
    assert_eq!(initial.code, 0, "{}{}", initial.stdout, initial.stderr);
    let old_pull = home
        .command(
            &checkout.root,
            &["pull", "--json"],
            &[
                ("THENCEE_TOKEN", OTHER_CREDENTIAL),
                ("THENCEE_SERVER", &server.origin),
            ],
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    reached_credential
        .recv_timeout(Duration::from_secs(15))
        .unwrap();
    let relinked = home.run(&checkout.root, &["link", "--project", OTHER]);
    release.send(()).unwrap();
    assert_eq!(relinked.code, 0, "{}{}", relinked.stdout, relinked.stderr);
    let stopped = old_pull.wait_with_output().unwrap();
    let answer = String::from_utf8_lossy(&stopped.stdout);
    assert!(
        !stopped.status.success() && answer.contains("checkout link changed"),
        "{answer}"
    );
    assert!(server.find("GET", "/v2/sync/pull").is_empty());
    assert!(!record(&checkout).exists());

    let current = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(current.code, 0, "{}{}", current.stdout, current.stderr);
    let reads = server.find("GET", "/v2/sync/pull");
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].query("projectId").as_deref(), Some(OTHER));
}

/// A deleted skill stays whole when you added a file to its folder, as the
/// app compares the whole folder, and the folder is yours from then on,
/// though a share still says the team deleted the skill while it's there.
#[test]
fn a_file_you_added_keeps_a_deleted_skill_whole() {
    let project = Project::start(false);
    // Two checkouts of the project, one pulled with --json, one without.
    let (home, checkout) = linked(&project);
    let (other_home, other) = linked(&project);
    let added = ".claude/skills/review/local-config.json";
    for (home, checkout) in [(&home, &checkout), (&other_home, &other)] {
        pull(home, checkout);
        checkout.write(added, "{\"mine\":true}\n");
    }
    let skill: BTreeMap<String, String> = files(&checkout.root)
        .into_iter()
        .filter(|(path, _)| path.contains("skills/review/"))
        .collect();
    assert_eq!(skill.len(), 5);
    project.delete(SKILL);
    let output = pull(&home, &checkout);
    assert_eq!(output["removed"], json!([]));
    assert_eq!(
        output["kept"],
        json!([{
            "paths": [".agents/skills/review/", ".claude/skills/review/"],
            "file": added,
            "reason": "unrecorded",
        }])
    );
    let run = other_home.run(&other.root, &["pull"]);
    assert!(
        run.stdout.contains(&format!(
            "  .agents/skills/review/, .claude/skills/review/ (you added {added}, so they're yours now)\n"
        )),
        "{}",
        run.stdout
    );

    // The folders are yours from then on: thencee no longer records them, so
    // Git shows them and no later pull removes them.
    let now = files(&checkout.root);
    for (path, hash) in &skill {
        assert_eq!(now.get(path), Some(hash), "{path}");
    }
    let shown = untracked(&checkout);
    for path in skill.keys() {
        assert!(shown.contains(path), "{path}: {shown:?}");
    }
    let state = pull_state(&checkout);
    let recorded = |state: &Value| {
        state["files"]
            .as_object()
            .unwrap()
            .keys()
            .any(|path| path.contains("skills/review"))
    };
    assert!(!recorded(&state), "{state}");
    let output = pull(&home, &checkout);
    assert_eq!(output["kept"], json!([]));
    assert_eq!(output["removed"], json!([]));
    assert_eq!(files(&checkout.root), now);
    let run = share_plan(&home, &checkout, None);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(run.json()["warnings"], json!([DELETED_SKILL]));
}

/// A new skill can take a deleted skill's folder. The folder is the new
/// skill's from then on: nothing of the old one is kept or recorded, so the
/// next update is written, and `share` counts the new skill.
#[test]
fn a_new_skill_takes_a_deleted_skills_folder() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    assert!(checkout
        .root
        .join(".claude/skills/review/scripts/check.sh")
        .exists());
    project.delete(SKILL);
    project.add(
        SKILL,
        NEW_SKILL,
        "review",
        &[("SKILL.md", "A fresh review skill.\n")],
    );
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(!run.stdout.contains("Kept the old files"), "{}", run.stdout);
    new_skill_owns(&checkout, "review");

    project.update(NEW_SKILL, &[("SKILL.md", "A better review skill.\n")]);
    let output = pull(&home, &checkout);
    assert_eq!(output["staged"], json!([]));
    assert_eq!(output["kinds"]["skills"], counts(0, 1, 0, 0));
    assert_eq!(
        checkout.read(".agents/skills/review/SKILL.md"),
        "A better review skill.\n"
    );

    checkout.write(".claude/plans/next.md", "Review the release.\n");
    let run = home.run(&checkout.root, &["share", ".claude/plans/next.md"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let sent = project.server.find("POST", "/v2/sharing/selected");
    let sources = sent.last().unwrap().json()["resource"]["contextSources"].clone();
    let sources = sources.as_array().unwrap();
    assert!(sources.contains(&json!(NEW_SKILL)), "{sources:?}");
    assert!(!sources.contains(&json!(SKILL)), "{sources:?}");
}

/// The same when a skill is renamed and a new one takes its old name.
#[test]
fn a_renamed_skill_leaves_its_folder_to_a_new_one() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    let check = checkout.read(".claude/skills/review/scripts/check.sh");
    project.edit(SKILL, |resource| {
        resource["logicalPath"] = json!("renamed");
        resource["title"] = json!("renamed");
        resource["revision"] = json!(resource["revision"].as_u64().unwrap() + 1);
    });
    project.add(
        SKILL,
        NEW_SKILL,
        "review",
        &[("SKILL.md", "A fresh review skill.\n")],
    );
    let output = pull(&home, &checkout);
    assert_eq!(output["kept"], json!([]));
    new_skill_owns(&checkout, "review");
    assert_eq!(
        checkout.read(".claude/skills/renamed/scripts/check.sh"),
        check
    );
    let state = pull_state(&checkout);
    for copy in [".agents", ".claude"] {
        assert_eq!(state["items"][format!("{copy}/skills/renamed")], SKILL);
    }
}

/// A new skill doesn't take a deleted skill's folder you added a file to:
/// the folder is yours, as it would be without the new skill. The new skill
/// is staged beside it, and the pull says so.
#[test]
fn a_new_skill_is_staged_beside_a_deleted_skills_folder_you_added_to() {
    let project = Project::start(false);
    // Two checkouts of the project, one pulled with --json, one without.
    let (home, checkout) = linked(&project);
    let (other_home, other) = linked(&project);
    for (home, checkout) in [(&home, &checkout), (&other_home, &other)] {
        pull(home, checkout);
        checkout.write(ADDED, "{\"mine\":true}\n");
    }
    let before = files(&checkout.root);
    project.delete(SKILL);
    project.add(
        SKILL,
        NEW_SKILL,
        "review",
        &[("SKILL.md", "A fresh review skill.\n")],
    );
    let output = pull(&home, &checkout);
    stays_yours(&checkout, &before, &output);
    says_yours(&other_home, &other);
}

/// The same when the skill was renamed and a new one takes its old name.
#[test]
fn a_new_skill_is_staged_beside_a_renamed_skills_folder_you_added_to() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let (other_home, other) = linked(&project);
    for (home, checkout) in [(&home, &checkout), (&other_home, &other)] {
        pull(home, checkout);
        checkout.write(ADDED, "{\"mine\":true}\n");
    }
    let before = files(&checkout.root);
    let check = checkout.read(".claude/skills/review/scripts/check.sh");
    project.edit(SKILL, |resource| {
        resource["logicalPath"] = json!("renamed");
        resource["title"] = json!("renamed");
        resource["revision"] = json!(resource["revision"].as_u64().unwrap() + 1);
    });
    project.add(
        SKILL,
        NEW_SKILL,
        "review",
        &[("SKILL.md", "A fresh review skill.\n")],
    );
    let output = pull(&home, &checkout);
    stays_yours(&checkout, &before, &output);
    assert_eq!(
        checkout.read(".claude/skills/renamed/scripts/check.sh"),
        check
    );
    says_yours(&other_home, &other);
}

/// A file you add to the shared skill's folder.
const ADDED: &str = ".claude/skills/review/local-config.json";

/// The review folders you added `ADDED` to stay as they were, and yours:
/// thencee records none of their files and Git shows them, though they're
/// still the old skill, which a share counts while they're there. The new
/// skill waits in `.thencee/incoming/skills/review/`.
fn stays_yours(checkout: &Checkout, before: &BTreeMap<String, String>, output: &Value) {
    assert_eq!(
        output["kept"],
        json!([{"paths":[".agents/skills/review/",".claude/skills/review/"],"file":ADDED,"reason":"unrecorded"}])
    );
    let mut staged: Vec<(&str, &str)> = output["staged"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["path"].as_str().unwrap(),
                item["reason"].as_str().unwrap(),
            )
        })
        .collect();
    staged.sort();
    assert_eq!(
        staged,
        [
            (".agents/skills/review", "unrecorded"),
            (".claude/skills/review", "unrecorded")
        ]
    );
    assert_eq!(
        checkout.read(".thencee/incoming/skills/review/SKILL.md"),
        "A fresh review skill.\n"
    );
    let now = files(&checkout.root);
    for (path, hash) in before
        .iter()
        .filter(|(path, _)| path.contains("/skills/review/"))
    {
        assert_eq!(now.get(path), Some(hash), "{path}");
    }
    let state = pull_state(checkout);
    let recorded: Vec<&String> = state["files"]
        .as_object()
        .unwrap()
        .keys()
        .filter(|path| {
            path.starts_with(".agents/skills/review") || path.starts_with(".claude/skills/review")
        })
        .collect();
    assert!(recorded.is_empty(), "{recorded:?}");
    for place in places(SKILL) {
        assert_eq!(state["items"][place], SKILL, "{state}");
    }
    assert!(untracked(checkout).contains(&ADDED.to_owned()));
}

/// The pull without --json says the folders are yours, and where the new
/// skill waits.
fn says_yours(home: &Home, checkout: &Checkout) {
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    for line in [
        format!("  .agents/skills/review/, .claude/skills/review/ (you added {ADDED}, so they're yours now)\n"),
        "  .claude/skills/review → .thencee/incoming/skills/review (already there, and thencee has no record of writing it)\n".to_owned(),
    ] {
        assert!(run.stdout.contains(&line), "{}", run.stdout);
    }
}

/// The new skill's files are all that is in `name`'s folders, and the pull
/// recorded both folders as the new skill's.
fn new_skill_owns(checkout: &Checkout, name: &str) {
    let state = pull_state(checkout);
    for copy in [".agents", ".claude"] {
        let folder = format!("{copy}/skills/{name}");
        assert_eq!(
            checkout.read(&format!("{folder}/SKILL.md")),
            "A fresh review skill.\n"
        );
        assert!(!checkout.root.join(format!("{folder}/scripts")).exists());
        assert_eq!(state["items"][&folder], NEW_SKILL, "{state}");
        let recorded: Vec<&String> = state["files"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|path| path.starts_with(&format!("{folder}/")))
            .collect();
        assert_eq!(recorded, [&format!("{folder}/SKILL.md")], "{state}");
    }
}

/// A moved item's old copy stays until its new place is written.
#[test]
fn a_moved_item_keeps_its_old_copy_until_the_new_one_is_written() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    let text = checkout.read(".codex/plans/ship.md");
    project.edit(SHIP, |resource| {
        resource["logicalPath"] = json!("codex/files/shipped.md");
        resource["revision"] = json!(resource["revision"].as_u64().unwrap() + 1);
    });
    fs::create_dir_all(checkout.root.join(".codex/plans/shipped.md")).unwrap();
    let run = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let output = run.json();
    assert_eq!(output["failed"][0]["path"], ".codex/plans/shipped.md");
    assert_eq!(output["removed"], json!([]));
    assert_eq!(output["notInPull"], json!([]));
    assert_eq!(checkout.read(".codex/plans/ship.md"), text);

    // Once the new place is written, the old copy goes.
    fs::remove_dir(checkout.root.join(".codex/plans/shipped.md")).unwrap();
    let output = pull(&home, &checkout);
    assert_eq!(output["removed"], json!([".codex/plans/ship.md"]));
    assert_eq!(checkout.read(".codex/plans/shipped.md"), text);
}

/// Linked worktrees share one exclude file. Each keeps its own block, so a
/// pull in one never brings back another's pulled files as untracked. Git
/// applies every block in every worktree, so a file another worktree has of
/// its own takes its path out of every block, and Git shows it everywhere.
#[test]
fn worktrees_keep_their_own_exclude_blocks() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    git(
        &checkout.root,
        &["commit", "--quiet", "--allow-empty", "-m", "Start"],
    );
    let other = checkout.root.with_file_name("app-other");
    git(
        &checkout.root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "other",
            other.to_str().unwrap(),
        ],
    );
    let run = home.run(&other, &["link"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    pull(&home, &checkout);
    assert_eq!(untracked(&checkout), Vec::<String>::new());
    // The other worktree has its own AGENTS.md, so it pulls a different set.
    fs::write(other.join("AGENTS.md"), "Rules for this branch.\n").unwrap();
    let output = home.run(&other, &["pull", "--json"]).json();
    assert_eq!(output["staged"][0]["incoming"], "AGENTS.md.incoming");
    assert_eq!(
        output["leftVisible"],
        json!([{"path":"AGENTS.md","worktree":other.display().to_string()}])
    );
    assert_eq!(untracked(&checkout), ["AGENTS.md"]);

    let text = checkout.read(".git/info/exclude");
    assert_eq!(
        text.matches("# thencee: files written by `thencee pull` in ")
            .count(),
        2,
        "{text}"
    );
    // A pull here leaves the path out of its own block again, and says so.
    let output = pull(&home, &checkout);
    assert_eq!(
        output["leftVisible"],
        json!([{"path":"AGENTS.md","worktree":other.display().to_string()}])
    );
    let text = checkout.read(".git/info/exclude");
    assert!(text.contains("\n/AGENTS.md.incoming\n"), "{text}");
    assert!(!text.contains("\n/AGENTS.md\n"), "{text}");
    let shown = git(&other, &["status", "--porcelain", "--untracked-files=all"]);
    assert_eq!(shown, "?? AGENTS.md\n");
    assert_eq!(untracked(&checkout), ["AGENTS.md"]);
    let run = home.run(&checkout.root, &["pull"]);
    assert!(
        run.stdout.contains(&format!(
            "Left visible to Git, because a worktree has a file of yours there:\n  AGENTS.md (in {})\n",
            other.display()
        )),
        "{}",
        run.stdout
    );
}

/// A pull drops the blocks of worktrees that are gone, and the block of
/// earlier builds, which named no worktree.
#[test]
fn blocks_of_removed_worktrees_go() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    git(
        &checkout.root,
        &["commit", "--quiet", "--allow-empty", "-m", "Start"],
    );
    let other = checkout.root.with_file_name("app-other");
    let other_path = other.to_str().unwrap();
    git(
        &checkout.root,
        &["worktree", "add", "--quiet", "-b", "other", other_path],
    );
    assert_eq!(home.run(&other, &["link"]).code, 0);
    let run = home.run(&other, &["pull"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let exclude = checkout.root.join(".git/info/exclude");
    let mut text = fs::read_to_string(&exclude).unwrap();
    text.push_str("\n# thencee: files written by `thencee pull` (managed; edits inside are replaced)\n/OLD.md\n# thencee: end\n");
    fs::write(&exclude, text).unwrap();
    git(&checkout.root, &["worktree", "remove", other_path]);

    pull(&home, &checkout);
    let text = checkout.read(".git/info/exclude");
    assert_eq!(
        text.matches("# thencee: files written by").count(),
        1,
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "# thencee: files written by `thencee pull` in {} (managed",
            checkout.root.display()
        )),
        "{text}"
    );
    assert!(!text.contains("/OLD.md"), "{text}");
}

/// Adds a linked worktree beside the checkout, on a branch of its own, and
/// links it.
fn add_worktree(home: &Home, checkout: &Checkout, name: &str) -> std::path::PathBuf {
    git(
        &checkout.root,
        &["commit", "--quiet", "--allow-empty", "-m", name],
    );
    let path = checkout.root.with_file_name(name);
    git(
        &checkout.root,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            name,
            path.to_str().unwrap(),
        ],
    );
    let run = home.run(&path, &["link"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    path
}

/// The first line of the block a pull in `root` writes.
fn block(root: &Path) -> String {
    format!(
        "# thencee: files written by `thencee pull` in {} (managed",
        root.display()
    )
}

/// A worktree locked with `git worktree lock`, as one on a drive that isn't
/// mounted is, keeps its block while its folder is missing. Unlocked, it is
/// gone, and so is its block.
#[test]
fn a_missing_locked_worktree_keeps_its_block() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    let run = home.run(&other, &["pull"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(checkout.read(".git/info/exclude").contains(&block(&other)));

    // The drive is unmounted: the folder is missing, but Git keeps the
    // worktree, because it is locked.
    git(
        &checkout.root,
        &["worktree", "lock", other.to_str().unwrap()],
    );
    fs::rename(&other, checkout.root.with_file_name("unmounted")).unwrap();
    let output = pull(&home, &checkout);
    assert_eq!(output["warnings"], json!([]));
    let text = checkout.read(".git/info/exclude");
    assert!(text.contains(&block(&other)), "{text}");

    git(&checkout.root, &["worktree", "unlock", "app-other"]);
    pull(&home, &checkout);
    let text = checkout.read(".git/info/exclude");
    assert!(!text.contains(&block(&other)), "{text}");
    assert_eq!(
        text.matches("# thencee: files written by").count(),
        1,
        "{text}"
    );
}

/// For a checkout whose Git folder is elsewhere, as with `--separate-git-dir`
/// or a submodule, Git names that folder as the worktree. A pull in another
/// worktree still keeps the checkout's block.
#[test]
fn a_checkout_whose_git_folder_is_elsewhere_keeps_its_block() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let separate = checkout.root.with_file_name("app.git");
    git(
        &checkout.root,
        &[
            "init",
            "--quiet",
            "--separate-git-dir",
            separate.to_str().unwrap(),
        ],
    );
    pull(&home, &checkout);
    let other = add_worktree(&home, &checkout, "app-other");
    let run = home.run(&other, &["pull"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let text = fs::read_to_string(separate.join("info/exclude")).unwrap();
    assert!(text.contains(&block(&checkout.root)), "{text}");
    assert!(text.contains(&block(&other)), "{text}");
}

/// Git doesn't record where a main checkout whose Git folder is elsewhere
/// is; it names the Git folder instead. A pull in another worktree finds the
/// checkout among those thencee links, so a file of yours there shows,
/// though it never pulled.
#[test]
fn a_linked_main_checkout_whose_git_folder_is_elsewhere_is_read() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let separate = checkout.root.with_file_name("app.git");
    git(
        &checkout.root,
        &[
            "init",
            "--quiet",
            "--separate-git-dir",
            separate.to_str().unwrap(),
        ],
    );
    checkout.write("AGENTS.md", "My own rules.\n");
    let other = add_worktree(&home, &checkout, "app-other");
    let output = home.run(&other, &["pull", "--json"]).json();
    assert_eq!(
        output["leftVisible"],
        json!([{"path":"AGENTS.md","worktree":checkout.root.display().to_string()}])
    );
    assert_eq!(shown(&checkout.root), "?? AGENTS.md\n");
}

/// A worktree moved by hand, without `git worktree move`, keeps the block it
/// pulls at its new place, though Git still names the old one, whose block
/// goes. One deleted by hand loses its block.
#[test]
fn worktrees_moved_or_deleted_by_hand() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    assert_eq!(home.run(&other, &["pull"]).code, 0);
    let moved = checkout.root.with_file_name("app-moved");
    fs::rename(&other, &moved).unwrap();
    // Its record is named by its Git folder, which it keeps, so a newer team
    // version replaces what thencee wrote there.
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    assert_eq!(home.run(&moved, &["link"]).code, 0);
    let run = home.run(&moved, &["pull"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(
        fs::read_to_string(moved.join("AGENTS.md")).unwrap(),
        "Newer team rules.\n"
    );
    pull(&home, &checkout);
    let text = checkout.read(".git/info/exclude");
    assert!(text.contains(&block(&moved)), "{text}");
    assert!(!text.contains(&block(&other)), "{text}");

    fs::remove_dir_all(&moved).unwrap();
    pull(&home, &checkout);
    let text = checkout.read(".git/info/exclude");
    assert!(!text.contains(&block(&moved)), "{text}");
    assert!(text.contains(&block(&checkout.root)), "{text}");
}

/// What `git status` shows as untracked in `root`, every file listed.
fn shown(root: &Path) -> String {
    git(root, &["status", "--porcelain", "--untracked-files=all"])
}

/// Where a file's name can differ only in case, as on most Mac and Windows
/// volumes, a worktree's committed `Agents.md` is its `AGENTS.md`, which Git
/// shows anyway, so the pulled AGENTS.md stays hidden in the other worktrees.
/// On a volume where case matters, the two are different files.
#[test]
fn a_file_git_tracks_in_another_case_is_tracked() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    fs::write(other.join("Agents.md"), "Rules for this branch.\n").unwrap();
    if !other.join("AGENTS.md").exists() {
        return;
    }
    git(&other, &["add", "Agents.md"]);
    git(&other, &["commit", "--quiet", "-m", "Rules"]);
    let output = pull(&home, &checkout);
    assert_eq!(output["leftVisible"], json!([]));
    assert_eq!(shown(&checkout.root), "");
}

/// A worktree that `git worktree move` moved keeps the block its last pull
/// wrote, which names the folder it was in, until it pulls again. So the
/// files thencee wrote there stay hidden, also those no other block hides.
#[test]
fn a_worktree_git_moved_keeps_its_block() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    // Git tracks AGENTS.md here, so the team version goes beside it, and only
    // the other worktree's block hides the one thencee writes there.
    checkout.write("AGENTS.md", "My rules.\n");
    git(&checkout.root, &["add", "AGENTS.md"]);
    git(&checkout.root, &["commit", "--quiet", "-m", "Rules"]);
    pull_at(&home, &other);
    pull(&home, &checkout);
    let moved = checkout.root.with_file_name("app-moved");
    git(
        &checkout.root,
        &[
            "worktree",
            "move",
            other.to_str().unwrap(),
            moved.to_str().unwrap(),
        ],
    );

    pull(&home, &checkout);
    let text = checkout.read(".git/info/exclude");
    assert!(text.contains(&block(&other)), "{text}");
    assert_eq!(shown(&moved), "");

    assert_eq!(home.run(&moved, &["link"]).code, 0);
    pull_at(&home, &moved);
    let text = checkout.read(".git/info/exclude");
    assert!(text.contains(&block(&moved)), "{text}");
    assert!(!text.contains(&block(&other)), "{text}");
    assert_eq!(shown(&moved), "");
}

/// Git lists a worktree moved or deleted by hand at its old place, which is
/// missing, so no pull can read it, and a file you changed there may stay
/// hidden. Each pull says so until `git worktree repair` tells Git where it
/// is, or, with a Git before 2.29, which has no `repair`, it moves back.
/// From then on pulls read it again, and the file shows.
#[test]
fn a_missing_worktree_is_named_until_repaired() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    pull(&home, &checkout);
    assert_eq!(home.run(&other, &["pull"]).code, 0);
    let moved = checkout.root.with_file_name("app-moved");
    fs::rename(&other, &moved).unwrap();
    fs::write(moved.join("AGENTS.md"), "Rules for this branch.\n").unwrap();

    let output = pull(&home, &checkout);
    assert_eq!(
        output["warnings"],
        json!([format!(
            "A worktree of this repository is missing at {}. If you moved it, run \
             `git worktree repair` in it (Git 2.29 or later) or move it back, then \
             pull. If you deleted it, run `git worktree prune`.",
            other.display()
        )])
    );
    assert_eq!(shown(&moved), "");

    let repaired = std::process::Command::new("git")
        .args(["worktree", "repair"])
        .current_dir(&moved)
        .output()
        .unwrap();
    let place = if repaired.status.success() {
        moved
    } else {
        fs::rename(&moved, &other).unwrap();
        other
    };
    let output = pull(&home, &checkout);
    assert_eq!(output["warnings"], json!([]));
    assert_eq!(shown(&place), "?? AGENTS.md\n");
}

/// The record of what thencee wrote lives in the checkout's Git folder, so it
/// moves with a renamed checkout: a team edit replaces thencee's file in
/// place, and a deleted item's file goes.
#[test]
fn a_renamed_checkout_keeps_its_record() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    let moved = checkout.root.with_file_name("app-renamed");
    fs::rename(&checkout.root, &moved).unwrap();
    assert_eq!(home.run(&moved, &["link"]).code, 0);
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    project.delete(SHIP);

    let output = pull_at(&home, &moved);
    assert_eq!(output["staged"], json!([]));
    assert_eq!(output["removed"], json!([".codex/plans/ship.md"]));
    assert_eq!(
        fs::read_to_string(moved.join("AGENTS.md")).unwrap(),
        "Newer team rules.\n"
    );
    assert_eq!(shown(&moved), "");
}

/// A `.git` folder copied under another work tree brings the record of the
/// checkout it came from, which says nothing about the files there. So a
/// pull there has no record: a file of yours with the team's text stays
/// yours, and a team edit goes beside it. Also when the record names no ID,
/// as an earlier thencee's, and the work tree has none either.
#[test]
fn a_git_folder_copied_under_another_work_tree_brings_no_record() {
    for with_id in [true, false] {
        let project = Project::start(false);
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        if !with_id {
            let mut state = pull_state(&checkout);
            state.as_object_mut().unwrap().remove("checkout");
            fs::write(record(&checkout), state.to_string()).unwrap();
        }
        let fresh = checkout.root.with_file_name("fresh");
        copy_folder(&checkout.root.join(".git"), &fresh.join(".git"));
        let agents = project.text(AGENTS);
        fs::write(fresh.join("AGENTS.md"), &agents).unwrap();
        assert_eq!(home.run(&fresh, &["link"]).code, 0);

        let output = pull_at(&home, &fresh);
        assert_eq!(output["yours"], json!(["AGENTS.md"]), "{with_id}");
        project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
        pull_at(&home, &fresh);
        assert_eq!(fs::read_to_string(fresh.join("AGENTS.md")).unwrap(), agents);
        assert_eq!(
            fs::read_to_string(fresh.join("AGENTS.md.incoming")).unwrap(),
            "Newer team rules.\n"
        );
        assert!(
            shown(&fresh).contains("?? AGENTS.md\n"),
            "{}",
            shown(&fresh)
        );
    }
}

/// A record that names no ID, as an earlier thencee's, is still the
/// checkout's in the same folder: a file you changed since the last pull
/// counts as changed, not as one thencee has no record of.
#[test]
fn a_record_without_an_id_is_still_the_checkouts_in_its_folder() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    let mut state = pull_state(&checkout);
    state.as_object_mut().unwrap().remove("checkout");
    fs::write(record(&checkout), state.to_string()).unwrap();
    fs::remove_file(checkout.root.join(".thencee").join("checkout-id")).unwrap();
    checkout.write("AGENTS.md", "My rules.\n");
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    let output = pull(&home, &checkout);
    assert_eq!(output["staged"][0]["path"], "AGENTS.md");
    assert_eq!(output["staged"][0]["reason"], "changed");
}

/// Runs a pull that stops after it writes its files, before it saves its
/// record again, as a pull that is killed there does.
fn stopped_pull(home: &Home, checkout: &Checkout) {
    let run = home.run_with(&checkout.root, &["pull"], &[("THENCEE_TEST_STOP", "1")]);
    assert_eq!(run.code, 9, "{}{}", run.stdout, run.stderr);
}

/// A pull saves what it is about to write in its record first, and Git's
/// exclude file hides it, so a pull stopped before it saves its record again
/// still knows which files it wrote. Each one that holds what the pull was
/// writing is thencee's: a team edit replaces it, and a deletion upstream
/// removes it. One that is missing is written again, and one that holds
/// anything else is yours.
#[test]
fn a_pull_stopped_before_saving_its_record_knows_what_it_wrote() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    stopped_pull(&home, &checkout);
    let state = pull_state(&checkout);
    assert_eq!(state["files"], json!({}));
    assert_eq!(
        state["pending"]["files"]["AGENTS.md"],
        json!(digest(project.text(AGENTS).as_bytes()))
    );
    assert_eq!(shown(&checkout.root), "");
    fs::remove_file(checkout.root.join(".codex/plans/ship.md")).unwrap();
    checkout.write("docs/CLAUDE.md", "My docs.\n");

    let output = pull(&home, &checkout);
    assert_eq!(output["yours"], json!([]));
    let staged = output["staged"].as_array().unwrap();
    assert_eq!(
        staged
            .iter()
            .filter(|item| !item["path"].as_str().unwrap().starts_with(".thencee/"))
            .map(|item| (&item["path"], &item["reason"]))
            .collect::<Vec<_>>(),
        [(&json!("docs/CLAUDE.md"), &json!("unrecorded"))]
    );
    assert_eq!(checkout.read(".codex/plans/ship.md"), project.text(SHIP));
    let state = pull_state(&checkout);
    assert!(state.get("pending").is_none(), "{state}");
    assert!(state["files"].get("AGENTS.md").is_some());
    assert!(state["files"].get("docs/CLAUDE.md").is_none());
    assert_eq!(shown(&checkout.root), "?? docs/CLAUDE.md\n");

    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    pull(&home, &checkout);
    assert_eq!(checkout.read("AGENTS.md"), "Newer team rules.\n");
    project.delete(AGENTS);
    let output = pull(&home, &checkout);
    assert!(output["removed"]
        .as_array()
        .unwrap()
        .contains(&json!("AGENTS.md")));
    assert!(!checkout.root.join("AGENTS.md").exists());
}

/// The same for a later pull that replaces a file thencee wrote and stages a
/// team edit beside a file you changed: the next pull finds that both are
/// thencee's, so newer team edits replace them.
#[test]
fn a_pull_stopped_while_replacing_and_staging_knows_what_it_wrote() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    checkout.write("AGENTS.md", "My rules.\n");
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    project.update(DOCS, &[("content.md", "Docs use title case.\n")]);
    stopped_pull(&home, &checkout);
    assert_eq!(checkout.read("docs/CLAUDE.md"), "Docs use title case.\n");
    assert_eq!(checkout.read("AGENTS.md.incoming"), "Newer team rules.\n");
    assert_eq!(shown(&checkout.root), "?? AGENTS.md\n");

    let output = pull(&home, &checkout);
    let staged = output["staged"].as_array().unwrap();
    let agents = staged.iter().find(|item| item["path"] == "AGENTS.md");
    assert_eq!(agents.unwrap()["stagedBefore"], true, "{staged:?}");
    project.update(AGENTS, &[("content.md", "Newest team rules.\n")]);
    project.update(DOCS, &[("content.md", "Docs use sentence case.\n")]);
    let output = pull(&home, &checkout);
    assert_eq!(output["failed"], json!([]));
    assert_eq!(checkout.read("docs/CLAUDE.md"), "Docs use sentence case.\n");
    assert_eq!(checkout.read("AGENTS.md.incoming"), "Newest team rules.\n");
    assert_eq!(checkout.read("AGENTS.md"), "My rules.\n");
}

/// A file of yours where the incoming version goes that already has the
/// team's text stays yours after a pull that stops between saving its
/// record and saving it again, as when it's killed: Git still shows it, and
/// the next pull leaves it alone.
#[test]
fn an_incoming_file_of_yours_stays_after_a_stopped_pull() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    checkout.write("AGENTS.md.incoming", "Newer team rules.\n");
    stopped_pull(&home, &checkout);
    assert_eq!(checkout.read("AGENTS.md"), "Newer team rules.\n");
    assert_eq!(shown(&checkout.root), "?? AGENTS.md.incoming\n");
    pull(&home, &checkout);
    assert!(checkout.root.join("AGENTS.md.incoming").exists());
    assert_eq!(checkout.read("AGENTS.md.incoming"), "Newer team rules.\n");
    assert_eq!(shown(&checkout.root), "?? AGENTS.md.incoming\n");
}

/// A pull that stops after it writes a file it replaces never names that
/// file's `<file>.incoming` as staged, as it stages one there only if you
/// change the file while it runs, nor does the next pull, which settles its
/// record, also when that one stops too. So one you add there later stays
/// yours: the next whole pull leaves it alone and says so, and Git shows it.
#[test]
fn an_incoming_file_you_add_after_stopped_pulls_stays_yours() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    stopped_pull(&home, &checkout);
    stopped_pull(&home, &checkout);
    assert_eq!(checkout.read("AGENTS.md"), "Newer team rules.\n");
    checkout.write("AGENTS.md.incoming", "My notes.\n");
    checkout.write("AGENTS.md", "My rules.\n");
    let run = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let failed = &run.json()["failed"][0];
    assert_eq!(failed["path"], "AGENTS.md", "{}", run.stdout);
    assert!(
        failed["reason"].as_str().unwrap().starts_with(
            "AGENTS.md.incoming is already there, and thencee has no record of staging it"
        ),
        "{}",
        run.stdout
    );
    assert_eq!(checkout.read("AGENTS.md.incoming"), "My notes.\n");
    assert!(untracked(&checkout).contains(&"AGENTS.md.incoming".to_owned()));
}

/// A skill's staged copy goes whole: a pull that stops after it stages a
/// version with fewer files than the copy before keeps none of the old
/// copy's files in its record, so the next pull stages a newer version in
/// its place, rather than take the copy for one you changed.
#[test]
fn a_skill_staged_with_fewer_files_by_a_stopped_pull_is_staged_again() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    for place in places(SKILL) {
        checkout.write(&format!("{place}/SKILL.md"), "My review skill.\n");
    }
    pull(&home, &checkout);
    let copy = ".thencee/incoming/skills/review";
    project.update(SKILL, &[("notes.md", "Notes.\n")]);
    pull(&home, &checkout);
    assert_eq!(checkout.read(&format!("{copy}/notes.md")), "Notes.\n");
    project.replace(SKILL, &[("SKILL.md", "Review v3.\n")]);
    stopped_pull(&home, &checkout);
    assert!(!checkout.root.join(copy).join("notes.md").exists());
    project.replace(SKILL, &[("SKILL.md", "Review v4.\n")]);
    let output = pull(&home, &checkout);
    assert_eq!(output["failed"], json!([]));
    assert_eq!(checkout.read(&format!("{copy}/SKILL.md")), "Review v4.\n");
}

/// How a pull is stopped on the way.
#[derive(Clone, Copy)]
enum Stop {
    /// Killed, as `kill -9` or a crash does.
    Kill,
    /// With SIGINT, as Ctrl-C does.
    #[cfg(unix)]
    Interrupt,
}

/// Runs a pull that stops for good, as `stop` says, with the file it writes
/// at `path`, which holds `text`, written to a temporary file but not yet
/// moved into place.
fn stopped_before_moving(home: &Home, checkout: &Checkout, path: &str, text: &str, stop: Stop) {
    stopped_after(home, checkout, path, text, stop, || {});
}

/// The same, but runs `meanwhile` while the pull waits, before it stops.
fn stopped_after(
    home: &Home,
    checkout: &Checkout,
    path: &str,
    text: &str,
    stop: Stop,
    meanwhile: impl FnOnce(),
) {
    let wait = format!("wait:{path}");
    let mut child = home
        .command(&checkout.root, &["pull"], &[("THENCEE_TEST_MOVE", &wait)])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Wherever the pull writes it.
    fn find(folder: &Path, text: &str) -> Option<std::path::PathBuf> {
        fs::read_dir(folder).ok()?.flatten().find_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                return (name != ".git").then(|| find(&path, text)).flatten();
            }
            let held = fs::read(&path).is_ok_and(|bytes| bytes == text.as_bytes());
            (name.starts_with(".tmp") && held).then_some(path)
        })
    }
    let waiting = || find(&checkout.root, text);
    // The file that stays there is the one the pull waits to move: others
    // with the same text, as a skill's other copy, move on within moments,
    // also on a busy machine.
    let deadline = Instant::now() + Duration::from_secs(50);
    let mut seen: Option<(std::path::PathBuf, Instant)> = None;
    loop {
        assert!(
            child.try_wait().unwrap().is_none(),
            "the pull ended before it moved {path}"
        );
        assert!(
            Instant::now() < deadline,
            "the pull never waited to move {path}"
        );
        match (waiting(), &seen) {
            (Some(name), Some((before, since))) if name == *before => {
                if since.elapsed() > Duration::from_secs(1) {
                    break;
                }
            }
            (found, _) => seen = found.map(|name| (name, Instant::now())),
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    meanwhile();
    match stop {
        Stop::Kill => child.kill().unwrap(),
        #[cfg(unix)]
        Stop::Interrupt => {
            let pid = libc::pid_t::try_from(child.id()).unwrap();
            // SAFETY: kill only sends a signal to the child, which is ours.
            assert_eq!(unsafe { libc::kill(pid, libc::SIGINT) }, 0);
        }
    }
    assert!(!child.wait().unwrap().success());
}

/// The files in `.thencee/tmp/`, where a pull writes each file first.
fn temporary(checkout: &Checkout) -> usize {
    fs::read_dir(checkout.root.join(".thencee").join("tmp"))
        .map(|entries| entries.count())
        .unwrap_or(0)
}

/// thencee's own files in `.thencee/`, as its `.gitignore`, go through
/// `.thencee/tmp/` too, so a pull killed while it writes one leaves nothing
/// anywhere else, and the next pull empties that folder.
#[test]
fn a_pull_killed_while_it_writes_its_own_files_leaves_nothing_behind() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    stopped_before_moving(&home, &checkout, ".thencee/.gitignore", "*\n", Stop::Kill);
    let own = || -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(checkout.root.join(".thencee"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    assert_eq!(own(), ["tmp"]);
    assert_eq!(shown(&checkout.root), "");

    pull(&home, &checkout);
    assert_eq!(temporary(&checkout), 0);
    assert_eq!(checkout.read(".thencee/.gitignore"), "*\n");
    assert!(
        own().iter().all(|name| !name.starts_with(".tmp")),
        "{:?}",
        own()
    );
    assert_eq!(shown(&checkout.root), "");
}

/// A pull writes each file in `.thencee/tmp/`, which Git never sees, and
/// then moves it into place. So a pull killed on the way leaves no file Git
/// can commit, and the next pull empties that folder.
#[test]
fn a_pull_killed_while_it_writes_leaves_nothing_git_can_commit() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let text = project.text(AGENTS);
    // Not `.thencee/memory/instructions/AGENTS.md`.
    stopped_before_moving(&home, &checkout, "app/AGENTS.md", &text, Stop::Kill);
    assert!(!checkout.root.join("AGENTS.md").exists());
    assert_eq!(temporary(&checkout), 1);
    assert_eq!(shown(&checkout.root), "");

    let output = pull(&home, &checkout);
    assert_eq!(output["staged"], json!([]));
    assert_eq!(output["yours"], json!([]));
    assert_eq!(checkout.read("AGENTS.md"), text);
    assert_eq!(temporary(&checkout), 0);
    assert_eq!(shown(&checkout.root), "");
}

/// The same for a pull stopped with Ctrl-C while it writes a skill: the
/// skill's folder holds nothing of yours, so the next pull writes the rest
/// of it in place rather than staging it as changed.
#[cfg(unix)]
#[test]
fn a_skill_a_pull_stopped_with_ctrl_c_was_writing_holds_nothing_of_yours() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let (_, check) = project.texts(SKILL).remove(1);
    let path = ".agents/skills/review/scripts/check.sh";
    stopped_before_moving(&home, &checkout, path, &check, Stop::Interrupt);
    let skill = checkout.root.join(".agents").join("skills").join("review");
    assert_eq!(files(&skill).into_keys().collect::<Vec<_>>(), ["SKILL.md"]);
    assert_eq!(shown(&checkout.root), "");

    let output = pull(&home, &checkout);
    assert_eq!(output["staged"], json!([]));
    assert_eq!(checkout.read(path), check);
    assert_eq!(temporary(&checkout), 0);
    assert_eq!(shown(&checkout.root), "");
}

/// And a team deletion removes the part of a skill that a killed pull
/// wrote: the file it was writing isn't in the skill's folder to keep it.
#[test]
fn a_skill_a_killed_pull_was_writing_goes_when_the_team_deletes_it() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let (_, check) = project.texts(SKILL).remove(1);
    let path = ".agents/skills/review/scripts/check.sh";
    stopped_before_moving(&home, &checkout, path, &check, Stop::Kill);
    project.delete(SKILL);
    let output = pull(&home, &checkout);
    assert_eq!(output["kept"], json!([]));
    assert_eq!(output["removed"], json!([".agents/skills/review/SKILL.md"]));
    let skill = checkout.root.join(".agents").join("skills").join("review");
    assert!(!skill.exists() || files(&skill).is_empty());
    assert_eq!(shown(&checkout.root), "");
}

/// A file that can't move from `.thencee/tmp/` into place, as when its
/// folder is on another file system, fails alone and says why, naming the
/// file, never the temporary one, which goes.
#[test]
fn a_file_that_cant_move_into_place_fails_alone() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    // EXDEV, or on Windows ERROR_NOT_SAME_DEVICE.
    let code = if cfg!(windows) { "17" } else { "18" };
    let run = home.run_with(
        &checkout.root,
        &["pull", "--json"],
        &[("THENCEE_TEST_MOVE", &format!("{code}:app/AGENTS.md"))],
    );
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    let failed = &run.json()["failed"];
    assert_eq!(failed.as_array().unwrap().len(), 1, "{failed}");
    assert_eq!(failed[0]["path"], "AGENTS.md");
    assert_eq!(
        failed[0]["reason"],
        format!(
            "Can't write {}: it is on another file system than the checkout's .thencee folder, \
             where thencee writes each file before it moves it into place",
            checkout.root.join("AGENTS.md").display()
        )
    );
    assert!(!checkout.root.join("AGENTS.md").exists());
    assert_eq!(checkout.read("docs/CLAUDE.md"), project.text(DOCS));
    assert_eq!(temporary(&checkout), 0);
    assert_eq!(shown(&checkout.root), "");
}

/// A pull writes every file through `.thencee/`, so where that is a file,
/// or a link that may lead into another checkout, it stops before it
/// changes anything, and says what to do.
#[test]
fn a_thencee_file_or_link_stops_a_pull_before_it_changes_anything() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let own = checkout.root.join(".thencee");
    let stopped = |home: &Home| {
        let run = home.run(&checkout.root, &["pull"]);
        assert_eq!(run.code, 1, "{}", run.stdout);
        assert_eq!(
            run.stderr,
            format!(
                "thencee: {} is a symlink or a file, so thencee left it alone. A pull writes \
                 every file through that folder, so this one changed nothing: move it aside, \
                 then pull again.\n",
                own.display()
            )
        );
        assert!(!checkout.root.join("AGENTS.md").exists());
        assert!(!record(&checkout).exists());
    };
    checkout.write(".thencee", "Mine.\n");
    stopped(&home);
    assert_eq!(checkout.read(".thencee"), "Mine.\n");
    #[cfg(unix)]
    {
        let elsewhere = tempfile::tempdir().unwrap();
        fs::remove_file(&own).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), &own).unwrap();
        stopped(&home);
        assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);
    }
}

/// A second pull waits before fetching its snapshot, so it cannot apply an
/// older snapshot after the first pull finishes.
#[test]
fn a_second_pull_in_a_checkout_waits_for_the_first() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let folder = record(&checkout).parent().unwrap().to_path_buf();
    fs::create_dir_all(&folder).unwrap();
    let lock = fs::File::create(folder.join("pull.lock")).unwrap();
    lock.lock().unwrap();
    let mut child = home
        .command(&checkout.root, &["pull"], &[])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(1));
    assert!(child.try_wait().unwrap().is_none());
    assert!(!checkout.root.join("AGENTS.md").exists());
    assert!(
        !project
            .server
            .requests()
            .iter()
            .any(|request| request.path() == "/v2/sync/pull"),
        "the second pull fetched its snapshot before it had the lock"
    );
    lock.unlock().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the pull didn't finish");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(child.wait().unwrap().success());
    assert_eq!(checkout.read("AGENTS.md"), project.text(AGENTS));
}

/// A file you deleted without `git rm` is still Git's, and so is a skill
/// folder whose files Git tracks: the team version goes beside it, as for
/// one you changed, so Git never sees the team's text there.
#[test]
fn a_tracked_file_you_deleted_gets_the_team_version_beside_it() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    checkout.write("AGENTS.md", "Committed rules.\n");
    checkout.write(".claude/skills/review/SKILL.md", "Committed skill.\n");
    git(&checkout.root, &["add", "AGENTS.md", ".claude"]);
    git(&checkout.root, &["commit", "--quiet", "-m", "Rules"]);
    fs::remove_file(checkout.root.join("AGENTS.md")).unwrap();
    fs::remove_dir_all(checkout.root.join(".claude").join("skills")).unwrap();
    // You deleted them, so the summary doesn't say it kept them.
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.contains(
            "Staged for review:\n  AGENTS.md: the team version is at AGENTS.md.incoming (tracked \
             by Git)\n  .claude/skills/review: the team version is at \
             .thencee/incoming/skills/review (tracked by Git)\n"
        ),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("Kept your version"), "{}", run.stdout);
    let output = pull(&home, &checkout);
    let staged = output["staged"].as_array().unwrap();
    for path in ["AGENTS.md", ".claude/skills/review"] {
        let item = staged.iter().find(|item| item["path"] == path);
        assert_eq!(item.unwrap()["reason"], "tracked", "{staged:?}");
        assert_eq!(item.unwrap()["localCopy"], false, "{staged:?}");
    }
    assert!(!checkout.root.join("AGENTS.md").exists());
    assert!(!checkout.root.join(".claude/skills/review").exists());
    assert_eq!(checkout.read("AGENTS.md.incoming"), project.text(AGENTS));
    assert_eq!(
        checkout.read(".thencee/incoming/skills/review/SKILL.md"),
        project.texts(SKILL).remove(0).1
    );
    assert_eq!(
        shown(&checkout.root),
        " D .claude/skills/review/SKILL.md\n D AGENTS.md\n"
    );
}

/// Runs a pull while another holds Git's exclude file, and once it has
/// saved what it will write, which `saved` checks, makes `change` while it
/// waits there, then lets it go on. What it printed, with its exit code.
fn changed_while_pulling(
    home: &Home,
    checkout: &Checkout,
    saved: impl Fn(&Value) -> bool,
    change: impl FnOnce(),
) -> (i32, Value) {
    let lock = fs::File::create(
        checkout
            .root
            .join(".git")
            .join("info")
            .join("thencee-exclude.lock"),
    )
    .unwrap();
    lock.lock().unwrap();
    let mut child = home
        .command(&checkout.root, &["pull", "--json"], &[])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // It waits for the lock up to 10 seconds, but only from when it saved
    // its record, so a busy machine may take longer to get there.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let state: Option<Value> = fs::read(record(checkout))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        if state.is_some_and(|state| saved(&state["pending"])) {
            break;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the pull never saved its record");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    change();
    lock.unlock().unwrap();
    let output = child.wait_with_output().unwrap();
    let printed = serde_json::from_slice(&output.stdout).unwrap();
    (output.status.code().unwrap_or(-1), printed)
}

/// You may change a file while a pull runs, as while it waits for another
/// pull to finish with Git's exclude file. The pull reads each file again
/// just before it replaces it, so one you changed stays as it is, and the
/// team version goes beside it.
#[test]
fn a_file_you_change_while_a_pull_runs_stays_yours() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    let (code, output) = changed_while_pulling(
        &home,
        &checkout,
        |pending| pending["files"].get("AGENTS.md").is_some(),
        || checkout.write("AGENTS.md", "My rules.\n"),
    );
    assert_eq!(code, 0, "{output}");
    assert_eq!(checkout.read("AGENTS.md"), "My rules.\n");
    assert_eq!(checkout.read("AGENTS.md.incoming"), "Newer team rules.\n");
    let staged = output["staged"].as_array().unwrap();
    let agents = staged.iter().find(|item| item["path"] == "AGENTS.md");
    assert_eq!(agents.unwrap()["reason"], "changed", "{staged:?}");
    assert_eq!(agents.unwrap()["localCopy"], true, "{staged:?}");
    assert_eq!(shown(&checkout.root), "?? AGENTS.md\n");

    // And the staged copy a pull would replace, when you edit it then.
    project.update(AGENTS, &[("content.md", "Newest team rules.\n")]);
    let (code, output) = changed_while_pulling(
        &home,
        &checkout,
        |pending| pending["staged"].get("AGENTS.md.incoming").is_some(),
        || checkout.write("AGENTS.md.incoming", "My merge of the rules.\n"),
    );
    assert_eq!(code, 1, "{output}");
    assert_eq!(
        checkout.read("AGENTS.md.incoming"),
        "My merge of the rules.\n"
    );
    assert_eq!(output["failed"][0]["path"], "AGENTS.md", "{output}");
}

/// Runs a pull with `variables` that pauses before it moves into place the
/// file whose path ends with `path`, makes `change` meanwhile, then lets it
/// go on. What it printed, with its exit code.
fn paused_pull(
    home: &Home,
    checkout: &Checkout,
    path: &str,
    variables: &[(&str, &str)],
    change: impl FnOnce(),
) -> (i32, Value) {
    let paused = checkout.root.join(".thencee").join("tmp").join("paused");
    let pause = format!("pause:{path}");
    let mut all = vec![("THENCEE_TEST_MOVE", pause.as_str())];
    all.extend_from_slice(variables);
    let mut child = home
        .command(&checkout.root, &["pull", "--json"], &all)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(50);
    while !paused.exists() {
        if Instant::now() > deadline || child.try_wait().unwrap().is_some() {
            let _ = child.kill();
            panic!("the pull never paused before it moved {path}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    change();
    fs::remove_file(&paused).unwrap();
    let output = child.wait_with_output().unwrap();
    let printed = serde_json::from_slice(&output.stdout).unwrap_or_default();
    (output.status.code().unwrap_or(-1), printed)
}

/// The pull reads a file again last, once the new version is on disk and
/// just before that moves into place, so a file you change while thencee
/// writes the new version stays as it is too, and the team version goes
/// beside it.
#[test]
fn a_file_you_change_while_its_new_version_is_written_stays_yours() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    // Not its copy in `.thencee/memory/instructions/`.
    let (code, printed) = paused_pull(&home, &checkout, "app/AGENTS.md", &[], || {
        checkout.write("AGENTS.md", "My rules.\n")
    });
    assert_eq!(code, 0, "{printed}");
    assert_eq!(checkout.read("AGENTS.md"), "My rules.\n");
    assert_eq!(checkout.read("AGENTS.md.incoming"), "Newer team rules.\n");
    let staged = printed["staged"].as_array().unwrap();
    let agents = staged.iter().find(|item| item["path"] == "AGENTS.md");
    assert_eq!(agents.unwrap()["reason"], "changed", "{staged:?}");
    assert_eq!(temporary(&checkout), 0);
}

/// A file you delete while a pull is about to replace it isn't called
/// kept, as nothing is left to keep: the team version goes where it would
/// have gone beside it, and the summary lists that with why.
#[test]
fn a_file_you_delete_while_a_pull_replaces_it_isnt_called_kept() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    let (code, printed) = paused_pull(&home, &checkout, "app/AGENTS.md", &[], || {
        fs::remove_file(checkout.root.join("AGENTS.md")).unwrap()
    });
    assert_eq!(code, 0, "{printed}");
    assert!(!checkout.root.join("AGENTS.md").exists());
    assert_eq!(checkout.read("AGENTS.md.incoming"), "Newer team rules.\n");
    let staged = printed["staged"].as_array().unwrap();
    let agents = staged.iter().find(|item| item["path"] == "AGENTS.md");
    assert_eq!(agents.unwrap()["reason"], "changed", "{staged:?}");
    assert_eq!(agents.unwrap()["localCopy"], false, "{staged:?}");
}

/// A skill folder you delete while a pull runs stays deleted, also when
/// the pull was about to update it: no empty folder comes back in its
/// place, and the team version waits in `.thencee/incoming/skills/`.
#[test]
fn a_skill_folder_you_delete_while_a_pull_runs_stays_deleted() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    project.update(SKILL, &[("SKILL.md", "Review v2.\n")]);
    // AGENTS.md comes before the skill.
    let (code, printed) = paused_pull(&home, &checkout, "app/AGENTS.md", &[], || {
        fs::remove_dir_all(checkout.root.join(".claude/skills/review")).unwrap()
    });
    assert_eq!(code, 0, "{printed}");
    assert!(!checkout.root.join(".claude/skills/review").exists());
    assert_eq!(
        checkout.read(".thencee/incoming/skills/review/SKILL.md"),
        "Review v2.\n"
    );
    assert_eq!(
        checkout.read(".agents/skills/review/SKILL.md"),
        "Review v2.\n"
    );
}

/// The pull reads a staged copy again last too, just before the newer
/// version takes its place, so an edit you make to it meanwhile stays, and
/// the pull fails that item, saying why. A skill's newer version is written
/// whole in `.thencee/tmp/` first.
#[test]
fn a_staged_copy_you_change_while_a_pull_replaces_it_stays() {
    for item in [AGENTS, SKILL] {
        let project = Project::start(false);
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        let (path, file, staged, last) = match item == SKILL {
            true => (
                ".claude/skills/review/SKILL.md",
                "SKILL.md",
                ".thencee/incoming/skills/review/SKILL.md",
                "incoming/skills/review/scripts/check.sh",
            ),
            false => (
                "AGENTS.md",
                "content.md",
                "AGENTS.md.incoming",
                "app/AGENTS.md.incoming",
            ),
        };
        checkout.write(path, "My version.\n");
        project.update(item, &[(file, "Newer team version.\n")]);
        pull(&home, &checkout);
        assert_eq!(checkout.read(staged), "Newer team version.\n");
        project.update(item, &[(file, "Newest team version.\n")]);
        let (code, printed) = paused_pull(&home, &checkout, last, &[], || {
            checkout.write(staged, "My merge.\n")
        });
        assert_eq!(code, 1, "{printed}");
        assert_eq!(checkout.read(staged), "My merge.\n");
        let failed = &printed["failed"][0];
        assert_eq!(
            failed["path"],
            places(item)[places(item).len() - 1],
            "{printed}"
        );
        assert!(
            failed["reason"]
                .as_str()
                .unwrap()
                .contains("changed since thencee staged it"),
            "{printed}"
        );
    }
}

/// A pull writes a staged copy only where its record says so first. If you
/// change a file while a pull replaces it, and a copy of yours that was
/// where the team version would go when the pull began is gone by then, the
/// pull stages nothing there and says so. So one stopped after that leaves
/// nothing that Git can commit.
#[test]
fn a_pull_stages_nothing_its_record_doesnt_name() {
    for stop in [false, true] {
        let project = Project::start(false);
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
        checkout.write("AGENTS.md.incoming", "My notes.\n");
        let variables: &[(&str, &str)] = if stop {
            &[("THENCEE_TEST_STOP", "1")]
        } else {
            &[]
        };
        let (code, printed) = paused_pull(&home, &checkout, "app/AGENTS.md", variables, || {
            checkout.write("AGENTS.md", "My rules.\n");
            fs::remove_file(checkout.root.join("AGENTS.md.incoming")).unwrap();
        });
        assert!(!checkout.root.join("AGENTS.md.incoming").exists());
        assert!(!untracked(&checkout).contains(&"AGENTS.md.incoming".to_owned()));
        if stop {
            assert_eq!(code, 9);
        } else {
            assert_eq!(code, 1, "{printed}");
            assert_eq!(printed["failed"][0]["path"], "AGENTS.md", "{printed}");
            assert!(
                printed["failed"][0]["reason"]
                    .as_str()
                    .unwrap()
                    .starts_with("AGENTS.md changed while thencee pulled"),
                "{printed}"
            );
        }
        // The next pull stages it beside your file.
        pull(&home, &checkout);
        assert_eq!(checkout.read("AGENTS.md.incoming"), "Newer team rules.\n");
        assert_eq!(checkout.read("AGENTS.md"), "My rules.\n");
    }
}

/// A pull killed while it stages a newer version of a skill, which it
/// writes whole in `.thencee/tmp/` before it takes the place of the one it
/// staged before, leaves that one as it was. The next pull stages the new version whole, rather than taking
/// part of it for your edits and failing the skill.
#[test]
fn a_skill_a_killed_pull_was_staging_is_staged_whole_next_time() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    checkout.write(".claude/skills/review/SKILL.md", "My review skill.\n");
    project.update(
        SKILL,
        &[
            ("SKILL.md", "Review v2.\n"),
            ("scripts/check.sh", "exit 2\n"),
        ],
    );
    approve_fixture(&home, &project, PROJECT, SKILL);
    pull(&home, &checkout);
    assert_eq!(
        checkout.read(".thencee/incoming/skills/review/SKILL.md"),
        "Review v2.\n"
    );
    project.update(
        SKILL,
        &[
            ("SKILL.md", "Review v3.\n"),
            ("scripts/check.sh", "exit 3\n"),
        ],
    );
    approve_fixture(&home, &project, PROJECT, SKILL);
    let path = ".thencee/incoming/skills/review/scripts/check.sh";
    let writing = "incoming/skills/review/scripts/check.sh";
    stopped_before_moving(&home, &checkout, writing, "exit 3\n", Stop::Kill);
    assert_eq!(checkout.read(path), "exit 2\n");
    assert_eq!(
        checkout.read(".thencee/incoming/skills/review/SKILL.md"),
        "Review v2.\n"
    );

    let output = pull(&home, &checkout);
    assert_eq!(output["failed"], json!([]));
    assert_eq!(
        checkout.read(".thencee/incoming/skills/review/SKILL.md"),
        "Review v3.\n"
    );
    assert_eq!(checkout.read(path), "exit 3\n");
    assert_eq!(
        checkout.read(".claude/skills/review/SKILL.md"),
        "My review skill.\n"
    );
}

/// A file you delete from a skill while a pull updates it stays deleted,
/// whether the pull replaces that file or not, and whether the pull goes on
/// or is killed: the pull, or the next one, takes the skill for one you
/// changed, and stages the team version beside it.
#[test]
fn a_file_you_delete_from_a_skill_while_a_pull_updates_it_stays_deleted() {
    for (file, killed) in [
        ("scripts/check.sh", true),
        ("SKILL.md", true),
        ("SKILL.md", false),
    ] {
        let project = Project::start(false);
        let (home, checkout) = linked(&project);
        pull(&home, &checkout);
        let texts = project.texts(SKILL);
        let script = &texts[1];
        assert_eq!(script.0, "scripts/check.sh");
        project.update(
            SKILL,
            &[
                ("SKILL.md", "Review v2.\n"),
                ("scripts/check.sh", &script.1),
            ],
        );
        approve_fixture(&home, &project, PROJECT, SKILL);
        let deleted = checkout.root.join(".agents/skills/review").join(file);
        let delete = || fs::remove_file(&deleted).unwrap();
        let replaced = ".agents/skills/review/SKILL.md";
        if killed {
            stopped_after(
                &home,
                &checkout,
                replaced,
                "Review v2.\n",
                Stop::Kill,
                delete,
            );
        } else {
            let saved = |pending: &Value| pending["files"].get(replaced).is_some();
            let (code, output) = changed_while_pulling(&home, &checkout, saved, delete);
            assert_eq!(code, 0, "{output}");
        }

        let output = pull(&home, &checkout);
        assert!(!deleted.exists(), "{file}, killed: {killed}");
        let staged = output["staged"].as_array().unwrap();
        let skill = staged
            .iter()
            .find(|item| item["path"] == ".agents/skills/review");
        assert_eq!(skill.unwrap()["reason"], "changed", "{staged:?}");
        assert_eq!(
            checkout.read(".thencee/incoming/skills/review/SKILL.md"),
            "Review v2.\n"
        );
    }
}

/// A skill whose second file can't be written fails, but the first one the
/// pull wrote is thencee's, so the next pull writes the rest in place
/// rather than taking the skill for one you changed.
#[test]
fn a_skill_a_pull_could_write_only_part_of_is_written_whole_next_time() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    project.update(
        SKILL,
        &[
            ("SKILL.md", "Review v2.\n"),
            ("scripts/check.sh", "exit 2\n"),
        ],
    );
    approve_fixture(&home, &project, PROJECT, SKILL);
    // EIO, or on Windows ERROR_ACCESS_DENIED.
    let failing = [(
        "THENCEE_TEST_MOVE",
        "5:.agents/skills/review/scripts/check.sh",
    )];
    let run = home.run_with(&checkout.root, &["pull", "--json"], &failing);
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert_eq!(
        checkout.read(".agents/skills/review/SKILL.md"),
        "Review v2.\n"
    );
    let output = pull(&home, &checkout);
    assert_eq!(output["staged"], json!([]));
    assert_eq!(output["failed"], json!([]));
    assert_eq!(
        checkout.read(".agents/skills/review/scripts/check.sh"),
        "exit 2\n"
    );
    assert_eq!(shown(&checkout.root), "");
}

/// A pull saves its record before it writes anything, so one that can't
/// save it, here because the record is a symlink, changes nothing.
#[cfg(unix)]
#[test]
fn a_pull_that_cant_save_its_record_changes_nothing() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let record = record(&checkout);
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("nowhere.json", &record).unwrap();
    let exclude = checkout.read(".git/info/exclude");
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert_eq!(
        run.stderr,
        format!(
            "thencee: {} is a symlink, so thencee left it alone. A pull saves its record there \
             before it writes anything, so this one changed nothing.\n",
            record.display()
        )
    );
    assert_eq!(files(&checkout.root), BTreeMap::new());
    assert!(!checkout.root.join(".thencee").exists());
    assert_eq!(checkout.read(".git/info/exclude"), exclude);
}

/// A staged copy you took stays yours after you rename the checkout: Git
/// shows it, and a deletion upstream leaves it.
#[test]
fn a_staged_copy_you_took_stays_yours_in_a_renamed_checkout() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    checkout.write("AGENTS.md", "My own rules, not committed yet.\n");
    pull(&home, &checkout);
    fs::rename(
        checkout.root.join("AGENTS.md.incoming"),
        checkout.root.join("AGENTS.md"),
    )
    .unwrap();
    pull(&home, &checkout);
    let moved = checkout.root.with_file_name("app-renamed");
    fs::rename(&checkout.root, &moved).unwrap();
    assert_eq!(home.run(&moved, &["link"]).code, 0);

    pull_at(&home, &moved);
    assert_eq!(shown(&moved), "?? AGENTS.md\n");
    project.delete(AGENTS);
    let output = pull_at(&home, &moved);
    assert!(
        !output["removed"]
            .as_array()
            .unwrap()
            .contains(&json!("AGENTS.md")),
        "{}",
        output["removed"]
    );
    assert_eq!(
        fs::read_to_string(moved.join("AGENTS.md")).unwrap(),
        project.text(AGENTS)
    );
}

/// The record is in the checkout, not in `~/.thencee`, so a pull from a new
/// home folder, as in a sandbox, still tells what thencee wrote from what is
/// yours: thencee updates its own files, and a file you wrote with the
/// team's text stays yours.
#[test]
fn a_new_home_finds_the_checkouts_record() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    let rules = "Rules for the library.\n";
    checkout.write("lib/AGENTS.md", rules);
    let library = "3c000000-0000-4000-8000-000000000003";
    project.add(
        AGENTS,
        library,
        "instructions/lib/AGENTS.md",
        &[("content.md", rules)],
    );
    let fresh = Home::new();
    fresh.sign_in(&project.server.origin, json!({"write":true}));
    assert_eq!(fresh.run(&checkout.root, &["link"]).code, 0);

    let output = pull(&fresh, &checkout);
    assert_eq!(output["yours"], json!(["lib/AGENTS.md"]));
    assert_eq!(shown(&checkout.root), "?? lib/AGENTS.md\n");
    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    project.delete(library);
    let output = pull(&fresh, &checkout);
    assert_eq!(output["staged"], json!([]));
    assert_eq!(checkout.read("AGENTS.md"), "Newer team rules.\n");
    assert_eq!(checkout.read("lib/AGENTS.md"), rules);
}

/// A worktree's record follows it through `git worktree move`: pulls in
/// other worktrees still tell what thencee wrote there from what is yours,
/// and its own next pull, once linked at the new place, updates what thencee
/// wrote instead of staging beside it.
#[test]
fn a_worktree_keeps_its_record_through_git_worktree_move() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    pull(&home, &checkout);
    assert_eq!(home.run(&other, &["pull"]).code, 0);
    let moved = checkout.root.with_file_name("app-moved");
    git(
        &checkout.root,
        &[
            "worktree",
            "move",
            other.to_str().unwrap(),
            moved.to_str().unwrap(),
        ],
    );

    let output = pull(&home, &checkout);
    assert_eq!(output["leftVisible"], json!([]));
    assert_eq!(shown(&checkout.root), "");
    assert_eq!(shown(&moved), "");

    project.update(AGENTS, &[("content.md", "Newer team rules.\n")]);
    assert_eq!(home.run(&moved, &["link"]).code, 0);
    let output = home.run(&moved, &["pull", "--json"]).json();
    assert_eq!(output["staged"], json!([]));
    assert_eq!(
        fs::read_to_string(moved.join("AGENTS.md")).unwrap(),
        "Newer team rules.\n"
    );
}

/// What `git add -A`, which assistants run, would add in `root`.
fn would_add(root: &Path) -> Vec<String> {
    git(root, &["add", "-A", "--dry-run"])
        .lines()
        .filter_map(|line| line.strip_prefix("add '")?.strip_suffix('\''))
        .map(str::to_owned)
        .collect()
}

/// Whether `git add -A` in `root` would add anything in `.thencee/`.
fn adds_thencees_folder(root: &Path) -> bool {
    would_add(root)
        .iter()
        .any(|path| path.starts_with(".thencee/"))
}

/// `.thencee/` is thencee's own folder, so it stays hidden in every worktree
/// whatever lands in it, such as a Finder `.DS_Store` or a memory you edited:
/// `git add -A` never commits the team's mirrored knowledge.
#[test]
fn thencees_folder_always_stays_hidden() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    pull(&home, &checkout);
    assert_eq!(home.run(&other, &["pull"]).code, 0);
    checkout.write(".thencee/memory/.DS_Store", "Finder\n");
    fs::write(other.join(".thencee/memory/index.md"), "My own index.\n").unwrap();

    let output = pull(&home, &checkout);
    assert_eq!(output["leftVisible"], json!([]));
    assert!(checkout
        .read(".git/info/exclude")
        .contains("\n/.thencee/\n"));
    for root in [&checkout.root, &other] {
        assert!(!adds_thencees_folder(root), "{:?}", would_add(root));
    }
}

/// A worktree with no record thencee can read, as one an earlier build
/// pulled, has files in `.thencee/` that thencee can't tell from yours.
/// `.thencee/` still stays in every block, as it does in a worktree where
/// you changed a file there: nothing in it is yours to commit.
#[test]
fn thencees_folder_stays_in_every_block_without_a_record() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    pull_at(&home, &other);
    fs::remove_file(
        checkout
            .root
            .join(".git/worktrees/app-other/thencee/state.json"),
    )
    .unwrap();

    pull(&home, &checkout);
    pull_at(&home, &other);
    let text = checkout.read(".git/info/exclude");
    for root in [&checkout.root, &other] {
        assert!(
            block_lines(&text, root).contains(&"/.thencee/".to_owned()),
            "{text}"
        );
    }
}

/// The lines of the block a pull in `root` wrote in `text`, Git's exclude
/// file.
fn block_lines(text: &str, root: &Path) -> Vec<String> {
    let start = block(root);
    text.lines()
        .skip_while(|line| !line.starts_with(&start))
        .skip(1)
        .take_while(|line| *line != "# thencee: end")
        .map(str::to_owned)
        .collect()
}

/// Git applies every block in every worktree. A file of yours in one
/// worktree takes its path out of all of them, also the blocks of worktrees
/// that didn't pull, so Git shows it and won't remove the worktree.
#[test]
fn a_file_of_yours_leaves_every_block() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    let third = add_worktree(&home, &checkout, "app-third");
    pull(&home, &checkout);
    assert_eq!(home.run(&third, &["pull"]).code, 0);
    fs::write(other.join("AGENTS.md"), "Rules for this branch.\n").unwrap();

    let output = pull(&home, &checkout);
    assert_eq!(
        output["leftVisible"],
        json!([{"path":"AGENTS.md","worktree":other.display().to_string()}])
    );
    let text = checkout.read(".git/info/exclude");
    assert!(!text.contains("\n/AGENTS.md\n"), "{text}");
    assert_eq!(shown(&other), "?? AGENTS.md\n");
    let removed = std::process::Command::new("git")
        .args(["worktree", "remove", other.to_str().unwrap()])
        .current_dir(&checkout.root)
        .output()
        .unwrap();
    assert!(!removed.status.success());
    assert!(other.join("AGENTS.md").exists());
}

/// A pull sees the files that are there when it runs. A file you add after
/// a pull stays hidden until the next pull, in any worktree, finds it.
#[test]
fn a_file_added_after_a_pull_shows_once_a_pull_finds_it() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    pull(&home, &checkout);
    fs::write(other.join("AGENTS.md"), "Rules for this branch.\n").unwrap();
    assert_eq!(shown(&other), "");

    let output = home.run(&other, &["pull", "--json"]).json();
    assert_eq!(output["staged"][0]["incoming"], "AGENTS.md.incoming");
    assert_eq!(
        output["leftVisible"],
        json!([{"path":"AGENTS.md","worktree":other.display().to_string()}])
    );
    assert_eq!(shown(&other), "?? AGENTS.md\n");
}

/// A skill folder thencee can't read whole counts as yours, as one with a
/// link in it does: thencee never writes one.
#[cfg(unix)]
#[test]
fn a_skill_folder_with_a_link_in_it_is_yours() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    assert_eq!(home.run(&other, &["pull"]).code, 0);
    std::os::unix::fs::symlink("SKILL.md", other.join(".claude/skills/review/link.md")).unwrap();

    let output = pull(&home, &checkout);
    assert_eq!(
        output["leftVisible"],
        json!([{"path":".claude/skills/review/","worktree":other.display().to_string()}])
    );
}

/// A skill folder you added a file to is yours from the pull that finds it,
/// and no block hides it, not even the block of a worktree where the folder
/// is still thencee's.
#[test]
fn a_skill_folder_of_yours_leaves_every_block() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    pull(&home, &checkout);
    assert_eq!(home.run(&other, &["pull"]).code, 0);
    let added = ".claude/skills/review/local-config.json";
    fs::write(other.join(added), "{\"mine\":true}\n").unwrap();
    project.delete(SKILL);

    let output = home.run(&other, &["pull", "--json"]).json();
    assert_eq!(output["kept"][0]["reason"], "unrecorded");
    let worktree = other.display().to_string();
    assert_eq!(
        output["leftVisible"],
        json!([
            {"path":".agents/skills/review/","worktree":worktree},
            {"path":".claude/skills/review/","worktree":worktree},
        ])
    );
    let text = checkout.read(".git/info/exclude");
    assert!(!text.contains("/skills/review/\n"), "{text}");
    assert!(shown(&other).contains(&format!("?? {added}\n")));
}

/// Exclude rules never hide a file Git tracks, so a file another worktree
/// tracks at a path leaves the path in the blocks.
#[test]
fn a_file_tracked_in_another_worktree_keeps_its_path_hidden() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    fs::write(other.join("AGENTS.md"), "Rules for this branch.\n").unwrap();
    git(&other, &["add", "AGENTS.md"]);
    git(&other, &["commit", "--quiet", "-m", "Rules"]);

    let output = pull(&home, &checkout);
    assert_eq!(output["leftVisible"], json!([]));
    let text = checkout.read(".git/info/exclude");
    assert!(text.contains("\n/AGENTS.md\n"), "{text}");
    assert_eq!(untracked(&checkout), Vec::<String>::new());
}

/// An exclude file that is a link, or in a linked folder, may be shared by
/// other repositories, so a pull leaves it as it is, says so, and still
/// pulls. `.thencee/` stays hidden all the same.
#[cfg(unix)]
#[test]
fn a_linked_exclude_file_is_left_alone() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let shared = checkout.root.with_file_name("shared");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("exclude"), "*.log\n").unwrap();
    let info = checkout.root.join(".git/info");
    fs::remove_file(info.join("exclude")).unwrap();
    std::os::unix::fs::symlink(shared.join("exclude"), info.join("exclude")).unwrap();
    let output = pull(&home, &checkout);
    assert_eq!(
        output["warnings"],
        json!([linked_note(&info.join("exclude"))])
    );
    assert_eq!(
        fs::read_to_string(shared.join("exclude")).unwrap(),
        "*.log\n"
    );
    assert!(checkout.root.join("AGENTS.md").exists());
    assert!(
        !adds_thencees_folder(&checkout.root),
        "{:?}",
        would_add(&checkout.root)
    );

    fs::remove_file(info.join("exclude")).unwrap();
    fs::rename(&info, shared.join("info")).unwrap();
    std::os::unix::fs::symlink(shared.join("info"), &info).unwrap();
    fs::write(shared.join("info/exclude"), "*.log\n").unwrap();
    let output = pull(&home, &checkout);
    assert_eq!(output["warnings"], json!([linked_note(&info)]));
    assert!(
        !adds_thencees_folder(&checkout.root),
        "{:?}",
        would_add(&checkout.root)
    );
    assert_eq!(
        fs::read_to_string(shared.join("info/exclude")).unwrap(),
        "*.log\n"
    );
    let left: Vec<String> = fs::read_dir(shared.join("info"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["exclude"]);
}

/// A pull keeps the exclude file's mode, such as 0664 in a repository
/// shared with a group. One it creates gets 0644, as Git's template gives
/// it, less what the umask takes away.
#[cfg(unix)]
#[test]
fn a_pull_keeps_the_exclude_files_mode() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let exclude = checkout.root.join(".git/info/exclude");
    fs::set_permissions(&exclude, fs::Permissions::from_mode(0o664)).unwrap();
    pull(&home, &checkout);
    assert!(exclude_block(&checkout).contains(&"/AGENTS.md".to_owned()));
    assert_eq!(mode(&exclude), 0o664);

    fs::remove_file(&exclude).unwrap();
    // A file created as most are: 0666, less what the umask takes away.
    let usual = checkout.root.join(".git/usual");
    fs::File::create(&usual).unwrap();
    pull(&home, &checkout);
    assert!(exclude_block(&checkout).contains(&"/AGENTS.md".to_owned()));
    assert_eq!(mode(&exclude), mode(&usual) & 0o644);
}

/// Pulls in other worktrees, also other users' in a repository shared with
/// a group, read the record, so it gets a new file's usual mode, not a
/// private one.
#[cfg(unix)]
#[test]
fn the_record_is_readable_as_files_usually_are() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    let usual = checkout.root.join(".git").join("usual");
    fs::File::create(&usual).unwrap();
    assert_eq!(mode(&record(&checkout)), mode(&usual) & 0o644);
}

/// The error a file system that can't lock files gives, as NFS without its
/// lock service.
#[cfg(unix)]
fn no_locks() -> String {
    libc::ENOLCK.to_string()
}

/// ERROR_NOT_SUPPORTED.
#[cfg(windows)]
fn no_locks() -> String {
    "50".to_owned()
}

/// A stand-in for Git before 2.31, which has no `--path-format`: `rev-parse`
/// prints it back, as an option it doesn't know, and the paths it gives
/// relative to the folder it runs in. Nor has it `-z` for `worktree list`,
/// which came in 2.36, and that list doesn't say which worktrees are locked
/// or prunable. It runs the Git after it in `PATH`.
#[cfg(unix)]
const OLD_GIT: &str = r#"#!/bin/sh
PATH="${PATH#*:}"
if [ "$3" = worktree ] && [ "$4" = list ]; then
  for arg do
    if [ "$arg" = -z ]; then
      echo "error: unknown switch \`z'" >&2
      exit 129
    fi
  done
  list=$(git "$@") || exit
  printf '%s\n' "$list" | sed -e '/^locked/d' -e '/^prunable/d'
  exit
fi
for arg do
  shift
  if [ "$arg" = --path-format=absolute ]; then
    echo "$arg"
  else
    set -- "$@" "$arg"
  fi
done
exec git "$@"
"#;

/// A folder with `script` as `git`, and the `PATH` that puts it first.
#[cfg(unix)]
fn fake_git(script: &str) -> (tempfile::TempDir, String) {
    use std::os::unix::fs::PermissionsExt;
    let bin = tempfile::tempdir().unwrap();
    let git = bin.path().join("git");
    fs::write(&git, script).unwrap();
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.path().display(),
        std::env::var("PATH").unwrap()
    );
    (bin, path)
}

/// A folder with `OLD_GIT` as `git`, and the `PATH` that puts it first.
#[cfg(unix)]
fn old_git() -> (tempfile::TempDir, String) {
    fake_git(OLD_GIT)
}

/// A pull that Git can't tell where the exclude file is says what Git says,
/// and asks for a newer Git only when Git is too old to know.
#[cfg(unix)]
#[test]
fn a_pull_says_why_git_cant_find_the_exclude_file() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    for (answer, says) in [
        (
            "echo 'fatal: detected dubious ownership in repository' >&2; exit 128",
            "Git says: fatal: detected dubious ownership in repository",
        ),
        ("exit 128", "Git stopped with exit status: 128"),
        // Git before 2.5 prints back an option it doesn't know.
        (
            "echo --git-common-dir; exit 0",
            "thencee needs Git 2.7 or later.",
        ),
    ] {
        let (_bin, path) = fake_git(&format!(
            "#!/bin/sh\nPATH=\"${{PATH#*:}}\"\nif [ \"$3\" = rev-parse ] && [ \"$4\" = --git-common-dir ]; then\n  {answer}\nfi\nexec git \"$@\"\n"
        ));
        let run = home.run_with(&checkout.root, &["pull"], &[("PATH", &path)]);
        assert_eq!(run.code, 1, "{}", run.stdout);
        assert_eq!(
            run.stderr,
            format!("thencee: Can't find this checkout's Git exclude file. {says}\n")
        );
        assert!(!checkout.root.join("AGENTS.md").exists());
    }
}

/// Pulls work with Git before 2.31, in a main checkout and in a worktree,
/// also from a folder inside one, and hide what they write. A file of yours
/// in the other worktree still takes its path out of the blocks.
#[cfg(unix)]
#[test]
fn pulls_work_with_git_before_2_31() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let other = add_worktree(&home, &checkout, "app-other");
    let (_bin, path) = old_git();
    fs::create_dir(checkout.root.join("src")).unwrap();
    for (root, folder) in [(&checkout.root, "src"), (&other, "")] {
        let run = home.run_with(&root.join(folder), &["pull"], &[("PATH", &path)]);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
        assert_eq!(shown(root), "", "{}", root.display());
        assert!(checkout.read(".git/info/exclude").contains(&block(root)));
    }
    fs::write(other.join("AGENTS.md"), "Rules for this branch.\n").unwrap();
    let run = home.run_with(&checkout.root, &["pull", "--json"], &[("PATH", &path)]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(
        run.json()["leftVisible"],
        json!([{"path":"AGENTS.md","worktree":other.display().to_string()}])
    );
    assert_eq!(shown(&other), "?? AGENTS.md\n");
}

/// Git before 2.31 doesn't say which worktrees are locked or missing, so a
/// pull reads that where Git keeps each one: a locked worktree on a drive
/// that isn't mounted keeps its block, and one moved by hand is named.
#[cfg(unix)]
#[test]
fn pulls_with_git_before_2_31_know_locked_and_missing_worktrees() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let unmounted = add_worktree(&home, &checkout, "app-unmounted");
    let other = add_worktree(&home, &checkout, "app-other");
    let (_bin, path) = old_git();
    let old = [("PATH", path.as_str())];
    for root in [&unmounted, &other] {
        let run = home.run_with(root, &["pull"], &old);
        assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    }
    git(
        &checkout.root,
        &["worktree", "lock", unmounted.to_str().unwrap()],
    );
    fs::rename(&unmounted, checkout.root.with_file_name("app-away")).unwrap();
    fs::rename(&other, checkout.root.with_file_name("app-moved")).unwrap();

    let run = home.run_with(&checkout.root, &["pull", "--json"], &old);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(
        run.json()["warnings"],
        json!([format!(
            "A worktree of this repository is missing at {}. If you moved it, run \
             `git worktree repair` in it (Git 2.29 or later) or move it back, then \
             pull. If you deleted it, run `git worktree prune`.",
            other.display()
        )])
    );
    let text = checkout.read(".git/info/exclude");
    assert!(text.contains(&block(&unmounted)), "{text}");
}

/// Where the file system can't lock files, a pull updates the exclude file
/// without waiting for pulls in other worktrees, and says so.
#[test]
fn a_pull_where_files_cant_be_locked_says_so() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let run = home.run_with(
        &checkout.root,
        &["pull", "--json"],
        &[("THENCEE_TEST_LOCK_ERROR", &no_locks())],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(
        run.json()["warnings"],
        json!([
            "This file system can't lock Git's exclude file, so the pull updated it without \
             waiting for pulls in other worktrees. If one ran at the same time, pull again."
        ])
    );
    assert!(exclude_block(&checkout).contains(&"/AGENTS.md".to_owned()));
}

/// A pull hides each file in Git's exclude file before it writes it, so
/// one that can't update that file stops and changes nothing. One with
/// nothing new to write says what not updating it leaves: other pulled
/// files may show, and files you changed may stay hidden, until a pull
/// can. `.thencee/` stays hidden all the same.
#[test]
fn a_pull_that_cant_update_the_exclude_file_changes_nothing() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    // EIO, or on Windows ERROR_ACCESS_DENIED: no sign of a file system that
    // can't lock files.
    let failing = [("THENCEE_TEST_LOCK_ERROR", "5")];
    // One part at a time, so the path shows with Windows' separators there.
    let lock = checkout
        .root
        .join(".git")
        .join("info")
        .join("thencee-exclude.lock");
    let cant_lock = format!(
        "Couldn't update Git's exclude file: Can't lock {}: ",
        lock.display()
    );
    let run = home.run_with(&checkout.root, &["pull"], &failing);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert!(
        run.stderr.starts_with(&format!("thencee: {cant_lock}"))
            && run.stderr.ends_with(
                ". A pull hides each file there before it writes it, so this one changed \
                 nothing.\n"
            ),
        "{}",
        run.stderr
    );
    assert!(!checkout.root.join("AGENTS.md").exists());
    assert!(!checkout.root.join(".thencee").exists());
    assert!(pull_state(&checkout).get("pending").is_none());
    assert_eq!(shown(&checkout.root), "");

    pull(&home, &checkout);
    let run = home.run_with(&checkout.root, &["pull", "--json"], &failing);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let output = run.json();
    let warning = output["warnings"][0].as_str().unwrap();
    assert!(
        warning.starts_with(&cant_lock)
            && warning.ends_with(
                ". Until a pull can update it, the files thencee pulls outside .thencee/ may \
                 show as untracked, and files you changed may stay hidden."
            ),
        "{warning}"
    );
    assert!(
        !adds_thencees_folder(&checkout.root),
        "{:?}",
        would_add(&checkout.root)
    );
}

/// What a pull that can't write to `folder`, in the checkout's Git folder,
/// says before the OS error.
fn cant_write_git_folder(folder: &Path) -> String {
    format!("Can't write to {}: ", folder.display())
}

/// Whether `stderr` says that a pull can't write to `folder` and changed
/// nothing, with the OS error between, which names no file.
fn says_cant_write(stderr: &str, folder: &Path) -> bool {
    stderr
        .split_once(&cant_write_git_folder(folder))
        .and_then(|(_, rest)| rest.split_once(CHANGED_NOTHING))
        .is_some_and(|(error, _)| !error.contains(['/', '\\']))
}

/// What it says after the OS error.
const CHANGED_NOTHING: &str = ". thencee needs to write to this checkout's Git folder, where it \
     keeps its record of each pull and Git's exclude file, so it changed nothing. If a sandbox \
     protects that folder, as some agent sandboxes do, run thencee outside it or allow it to \
     write there, then pull again.";

/// A pull that can't write the exclude file's folder stops before it
/// changes anything, and says why.
#[test]
fn a_pull_that_cant_write_the_exclude_files_folder_changes_nothing() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    // One part at a time, so the path shows with Windows' separators there.
    let info = checkout.root.join(".git").join("info");
    fs::remove_dir_all(&info).unwrap();
    fs::write(&info, "").unwrap();
    let before = files(&checkout.root);
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
    assert!(says_cant_write(&run.stderr, &info), "{}", run.stderr);
    assert_eq!(files(&checkout.root), before);
    // Nor did it make the folder for its record, which it could.
    assert!(!checkout.root.join(".git").join("thencee").exists());
}

/// A pull that can't write to the checkout's Git folder, as in an agent's
/// sandbox that protects it, stops before it changes anything, so it never
/// leaves the files it pulls without a record. Once it can, a pull writes
/// them all as thencee's.
#[cfg(unix)]
#[test]
fn a_pull_that_cant_write_the_git_folder_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let git = checkout.root.join(".git");
    let before = files(&checkout.root);
    fs::set_permissions(&git, fs::Permissions::from_mode(0o555)).unwrap();
    // Root, as in a container, can write there all the same.
    if tempfile::NamedTempFile::new_in(&git).is_err() {
        let run = home.run(&checkout.root, &["pull"]);
        fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
        assert!(
            says_cant_write(&run.stderr, &git.join("thencee")),
            "{}",
            run.stderr
        );
        assert_eq!(files(&checkout.root), before);
    }
    fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
    let output = pull(&home, &checkout);
    assert_eq!(output["yours"], json!([]));
    assert_eq!(would_add(&checkout.root), Vec::<String>::new());

    // A folder for the record that is there but can't be written is named,
    // and nothing in it.
    let folder = git.join("thencee");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    if tempfile::NamedTempFile::new_in(&folder).is_err() {
        let run = home.run(&checkout.root, &["pull"]);
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(run.code, 1, "{}{}", run.stdout, run.stderr);
        assert!(says_cant_write(&run.stderr, &folder), "{}", run.stderr);
    }
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
}

/// In a repository shared with a group, the lock file beside Git's exclude
/// file can be another member's, which only they can write. A pull still
/// takes the lock and updates the exclude file.
#[cfg(unix)]
#[test]
fn a_lock_file_only_another_member_can_write_doesnt_stop_a_pull() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let lock = checkout.root.join(".git/info/thencee-exclude.lock");
    fs::write(&lock, "").unwrap();
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o444)).unwrap();
    let output = pull(&home, &checkout);
    assert_eq!(output["warnings"], json!([]));
    assert!(exclude_block(&checkout).contains(&"/AGENTS.md".to_owned()));
}

/// NFS on Linux can't lock a file opened only to read for one pull alone.
/// A pull that can only read the lock file there updates the exclude file
/// without the lock, and says so.
#[cfg(unix)]
#[test]
fn a_lock_file_that_can_only_be_read_and_not_locked_doesnt_stop_a_pull() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let lock = checkout
        .root
        .join(".git")
        .join("info")
        .join("thencee-exclude.lock");
    fs::write(&lock, "").unwrap();
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o444)).unwrap();
    // Root, as in a container, can write it all the same.
    if fs::OpenOptions::new().write(true).open(&lock).is_ok() {
        return;
    }
    let run = home.run_with(
        &checkout.root,
        &["pull", "--json"],
        &[("THENCEE_TEST_LOCK_ERROR", &libc::EBADF.to_string())],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(
        run.json()["warnings"],
        json!([
            "This file system can't lock Git's exclude file, so the pull updated it without \
             waiting for pulls in other worktrees. If one ran at the same time, pull again."
        ])
    );
    assert!(exclude_block(&checkout).contains(&"/AGENTS.md".to_owned()));
}

/// In a repository shared with a group, the group may write the lock file
/// too, as Git lets it write its own, so every member's pull can lock it.
#[cfg(unix)]
#[test]
fn the_group_can_write_the_lock_file_of_a_shared_repository() {
    use std::os::unix::fs::PermissionsExt;
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    git(
        &checkout.root,
        &["config", "core.sharedRepository", "group"],
    );
    pull(&home, &checkout);
    let usual = checkout.root.join(".git").join("usual");
    fs::File::create(&usual).unwrap();
    let lock = checkout
        .root
        .join(".git")
        .join("info")
        .join("thencee-exclude.lock");
    assert_eq!(mode(&lock), mode(&usual) | 0o060);
}

/// What a pull says when Git's exclude file, or its `info` folder, is the
/// link at `link`.
#[cfg(unix)]
fn linked_note(link: &Path) -> String {
    format!(
        "Left Git's exclude file alone: {} is a link, which other repositories may \
         share. The files thencee pulls outside .thencee/ show as untracked, and `git \
         add -A` would add them.",
        link.display()
    )
}

/// Each pull keeps a `.gitignore` in `.thencee/` that hides everything
/// there, so the folder stays hidden whatever happens to Git's exclude
/// file. One you changed, or that Git tracks, stays as it is.
#[test]
fn thencees_folder_hides_itself() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    assert_eq!(checkout.read(".thencee/.gitignore"), "*\n");
    fs::write(checkout.root.join(".git/info/exclude"), "").unwrap();
    assert!(
        !adds_thencees_folder(&checkout.root),
        "{:?}",
        would_add(&checkout.root)
    );
    fs::remove_file(checkout.root.join(".thencee/.gitignore")).unwrap();
    pull(&home, &checkout);
    assert_eq!(checkout.read(".thencee/.gitignore"), "*\n");

    checkout.write(".thencee/.gitignore", "*\n!memory/\n");
    pull(&home, &checkout);
    assert_eq!(checkout.read(".thencee/.gitignore"), "*\n!memory/\n");

    git(&checkout.root, &["add", "--force", ".thencee/.gitignore"]);
    git(&checkout.root, &["commit", "--quiet", "-m", "Ignore"]);
    fs::remove_file(checkout.root.join(".thencee/.gitignore")).unwrap();
    pull(&home, &checkout);
    assert!(!checkout.root.join(".thencee/.gitignore").exists());
}

/// Where the file system can't add a file without the risk of replacing
/// one, as exFAT drives on macOS can't, a pull writes thencee's own
/// `.gitignore` and the checkout's ID in place, still never in place of
/// anything.
#[cfg(unix)]
#[test]
fn a_pull_writes_thencees_own_files_in_place_where_it_must() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let unsupported = libc::ENOTSUP.to_string();
    let run = home.run_with(
        &checkout.root,
        &["pull", "--json"],
        &[("THENCEE_TEST_CREATE_ERROR", &unsupported)],
    );
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(run.json()["warnings"], json!([]));
    assert_eq!(checkout.read(".thencee/.gitignore"), "*\n");
    let id = checkout.read(CHECKOUT_ID);
    assert!(uuid::Uuid::parse_str(id.trim()).is_ok(), "{id}");
    assert_eq!(pull_state(&checkout)["checkout"], json!(id.trim()));
    assert_eq!(shown(&checkout.root), "");
}

/// A pull that can't give the checkout an ID says so, once while that
/// lasts, as its record then names only the checkout's folder: where the
/// ID's file holds none, and where the ID can't be written. It never
/// replaces a file there.
#[test]
fn a_pull_that_cant_give_the_checkout_an_id_says_so_once() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    checkout.write(CHECKOUT_ID, "Mine.\n");
    assert_eq!(
        pull(&home, &checkout)["warnings"],
        json!([format!(
            "{CHECKOUT_ID} doesn't hold an ID, and thencee never replaces it, so the record of \
             this pull names only this folder: if you move the checkout, its next pull has no \
             record. Delete that file, and the next pull gives the checkout an ID."
        )])
    );
    assert_eq!(pull_state(&checkout)["checkout"], Value::Null);
    assert_eq!(pull(&home, &checkout)["warnings"], json!([]));
    assert_eq!(checkout.read(CHECKOUT_ID), "Mine.\n");
    fs::remove_file(checkout.root.join(CHECKOUT_ID)).unwrap();
    assert_eq!(pull(&home, &checkout)["warnings"], json!([]));
    let id = checkout.read(CHECKOUT_ID);
    assert_eq!(pull_state(&checkout)["checkout"], json!(id.trim()));

    // EIO, or on Windows ERROR_ACCESS_DENIED, for each file a pull adds
    // without replacing one, so `.thencee/.gitignore` has a warning too.
    fs::remove_file(checkout.root.join(CHECKOUT_ID)).unwrap();
    let failing = [("THENCEE_TEST_CREATE_ERROR", "5")];
    let path = checkout.root.join(".thencee").join("checkout-id");
    let run = home.run_with(&checkout.root, &["pull", "--json"], &failing);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    let warnings = run.json()["warnings"].clone();
    assert!(
        warnings.as_array().unwrap().iter().any(|warning| {
            let warning = warning.as_str().unwrap();
            warning.starts_with(&format!(
                "Couldn't give this checkout an ID: Can't write {}: ",
                path.display()
            )) && warning.ends_with(
                ". So the record of this pull names only this folder: if you move the \
                 checkout, its next pull has no record.",
            )
        }),
        "{warnings}"
    );
    assert!(!path.exists());
    let run = home.run_with(&checkout.root, &["pull", "--json"], &failing);
    assert!(
        !run.stdout.contains("Couldn't give this checkout an ID"),
        "{}",
        run.stdout
    );
}

/// A pull that can't write `.thencee/.gitignore` says so, and what hides
/// the folder until it can.
#[test]
fn a_pull_that_cant_hide_thencees_folder_says_so() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let run = home.run_with(
        &checkout.root,
        &["pull", "--json"],
        &[("THENCEE_TEST_CREATE_ERROR", "5")],
    );
    let warning = run.json()["warnings"][0].as_str().unwrap().to_owned();
    assert!(
        warning.starts_with(&format!(
            "Couldn't write .thencee/.gitignore: Can't write {}: ",
            checkout.root.join(".thencee").join(".gitignore").display()
        )) && warning
            .ends_with(". Until a pull can, only Git's exclude file keeps .thencee/ hidden."),
        "{warning}"
    );
    assert!(!checkout.root.join(".thencee/.gitignore").exists());
    assert_eq!(shown(&checkout.root), "");
}

/// Pulls in several worktrees at once keep each other's blocks: one pull at
/// a time reads and writes the shared exclude file.
#[test]
fn pulls_at_once_keep_every_block() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let exclude = checkout.root.join(".git/info/exclude");
    let original = fs::read_to_string(&exclude).unwrap();
    let roots = [
        checkout.root.clone(),
        add_worktree(&home, &checkout, "app-other"),
        add_worktree(&home, &checkout, "app-third"),
    ];
    for root in &roots {
        assert_eq!(home.run(root, &["pull"]).code, 0);
    }
    for _ in 0..10 {
        fs::write(&exclude, &original).unwrap();
        std::thread::scope(|scope| {
            for root in &roots {
                let home = &home;
                scope.spawn(move || {
                    let run = home.run(root, &["pull"]);
                    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
                });
            }
        });
        let text = fs::read_to_string(&exclude).unwrap();
        for root in &roots {
            assert!(text.contains(&block(root)), "{text}");
        }
    }
    // The lock's file stays, and no pull holds it.
    let lock = fs::File::options()
        .write(true)
        .open(checkout.root.join(".git/info/thencee-exclude.lock"))
        .unwrap();
    assert!(lock.try_lock().is_ok());
}

/// Names and titles teammates set print on one line, without characters that
/// reorder or hide text, and `--json` escapes DEL, the C1 controls and those
/// characters.
#[test]
fn teammates_names_print_on_one_line() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    let name = "Team\nRemoved 9 files.\u{202e}txt.exe\u{7f}";
    let mut links = home.read_state("links.json");
    links["links"][0]["projectName"] = json!(name);
    fs::write(home.state("links.json"), links.to_string()).unwrap();
    let run = home.run(&checkout.root, &["pull"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(
        run.stdout
            .starts_with("Pulled Team Removed 9 files.txt.exe (repository “app”) into "),
        "{}",
        run.stdout
    );
    let run = home.run(&checkout.root, &["status"]);
    assert!(
        run.stdout.contains(" → Team Removed 9 files.txt.exe ("),
        "{}",
        run.stdout
    );
    let run = home.run(&checkout.root, &["status", "--json"]);
    for (raw, escape) in [('\u{7f}', "\\u007f"), ('\u{202e}', "\\u202e")] {
        assert!(
            run.stdout.contains(escape) && !run.stdout.contains(raw),
            "{}",
            run.stdout
        );
    }
    assert_eq!(run.json()["links"][0]["projectName"], name);
}

/// A staged copy of an item a pull leaves out, because access narrowed,
/// stays, as the item's files do.
#[test]
fn staged_copies_of_items_left_out_stay() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    checkout.write(".claude/skills/review/SKILL.md", "My own take.\n");
    project.update(SKILL, &[("SKILL.md", "A newer team version.\n")]);
    let output = pull(&home, &checkout);
    assert_eq!(
        output["staged"][0]["incoming"],
        ".thencee/incoming/skills/review"
    );
    let staged: BTreeMap<String, String> = files(&checkout.root)
        .into_iter()
        .filter(|(path, _)| path.starts_with(".thencee/incoming/skills/review/"))
        .collect();
    assert_eq!(staged.len(), 2);

    project.hide(SKILL);
    for _ in 0..2 {
        let output = pull(&home, &checkout);
        assert_eq!(output["removed"], json!([]));
        assert!(
            output["notInPull"]
                .as_array()
                .unwrap()
                .contains(&json!(".thencee/incoming/skills/review/")),
            "{}",
            output["notInPull"]
        );
        let now = files(&checkout.root);
        for (path, hash) in &staged {
            assert_eq!(now.get(path), Some(hash), "{path}");
        }
    }
}

/// An item left out of a pull whose files you deleted is forgotten: with
/// nothing left to keep, the pull neither lists it nor records it.
#[test]
fn an_item_left_out_whose_files_you_deleted_is_forgotten() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    pull(&home, &checkout);
    fs::remove_file(checkout.root.join(".codex/plans/ship.md")).unwrap();
    project.hide(SHIP);
    let output = pull(&home, &checkout);
    assert_eq!(output["notInPull"], json!([]));
    let state = pull_state(&checkout);
    for map in ["files", "items"] {
        assert!(state[map].get(".codex/plans/ship.md").is_none(), "{state}");
    }
}

#[cfg(unix)]
fn make_pipe(path: &Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

/// A link to a pipe at Claude's settings never blocks a pull: thencee can't
/// tell where Claude keeps plans, so it skips them and says why.
#[cfg(unix)]
#[test]
fn a_pipe_at_claudes_settings_is_never_read() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    fs::create_dir_all(checkout.root.join(".claude")).unwrap();
    make_pipe(&checkout.root.join("pipe"));
    std::os::unix::fs::symlink(
        checkout.root.join("pipe"),
        checkout.root.join(".claude/settings.json"),
    )
    .unwrap();
    let output = pull(&home, &checkout);
    assert_eq!(
        output["skipped"],
        json!([{
            "resourceId": DESIGN,
            "title": "API design",
            "reason": format!(
                "Can't read {}: it isn't a regular file of at most 1 MiB",
                checkout.root.join(".claude/settings.json").display()
            ),
        }])
    );
    assert!(checkout.root.join(".codex/plans/ship.md").is_file());
}

#[cfg(unix)]
#[test]
fn pipes_at_destinations_are_never_read() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    // A pipe where a plan goes, and a link to a pipe where AGENTS.md goes.
    fs::create_dir_all(checkout.root.join(".codex/plans")).unwrap();
    make_pipe(&checkout.root.join(".codex/plans/ship.md"));
    make_pipe(&checkout.root.join("pipe"));
    std::os::unix::fs::symlink(checkout.root.join("pipe"), checkout.root.join("AGENTS.md"))
        .unwrap();
    let run = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let failed: Vec<Value> = run.json()["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["path"].clone())
        .collect();
    assert_eq!(failed, [json!("AGENTS.md"), json!(".codex/plans/ship.md")]);
    assert!(checkout.root.join("docs/CLAUDE.md").exists());
}

#[cfg(unix)]
#[test]
fn links_to_devices_are_never_read() {
    let project = Project::start(false);
    let (home, checkout) = linked(&project);
    fs::create_dir_all(checkout.root.join(".claude/plans/design")).unwrap();
    std::os::unix::fs::symlink(
        "/dev/zero",
        checkout.root.join(".claude/plans/design/web.md"),
    )
    .unwrap();
    let run = home.run(&checkout.root, &["pull", "--json"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert_eq!(
        run.json()["failed"][0]["path"],
        ".claude/plans/design/web.md"
    );
    assert!(checkout.root.join(".codex/plans/ship.md").exists());
}
