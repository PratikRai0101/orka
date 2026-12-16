//! Watches connected project folders for edits to shared Markdown instructions,
//! plans, and skills, queueing a local sync shortly after a save instead of
//! waiting for the periodic sync timer.

use crate::{
    db::{self, Result},
    memory_context, projects, sources,
    sync_queue::{Priority, SyncQueue},
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as NotifyWatcher};
use rusqlite::Connection;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::Notify, time::Instant};

const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const DEBOUNCE: Duration = Duration::from_secs(2);
const COOLDOWN: Duration = Duration::from_secs(5);
const REASON: &str = "local edit";
const SKILL_DIRS: [&str; 2] = [".agents/skills", ".claude/skills"];
const PLAN_DIRS: [&str; 2] = [".claude/plans", ".codex/plans"];

pub(crate) struct Watcher(tokio::task::JoinHandle<()>);

impl Watcher {
    pub(crate) fn start() -> Self {
        Self(tokio::spawn(run(Watches::default())))
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    project_id: String,
    root: PathBuf,
    share_memory: bool,
    share_plan: bool,
    share_skill: bool,
}

#[derive(Default)]
struct Pending {
    projects: Mutex<BTreeSet<String>>,
    wake: Notify,
}

impl Pending {
    fn signal(&self, project_id: &str) {
        self.projects.lock().unwrap().insert(project_id.to_owned());
        self.wake.notify_one();
    }

    fn take(&self) -> BTreeSet<String> {
        std::mem::take(&mut *self.projects.lock().unwrap())
    }
}

struct Subscription {
    identity: (u64, u64),
    share_memory: bool,
    share_plan: bool,
    share_skill: bool,
    _watcher: Option<RecommendedWatcher>,
}

type Subscribe = fn(&Target, Arc<Pending>) -> notify::Result<RecommendedWatcher>;

struct Watches {
    pending: Arc<Pending>,
    subscriptions: BTreeMap<(String, PathBuf), Subscription>,
    subscribe: Subscribe,
}

impl Default for Watches {
    fn default() -> Self {
        Self {
            pending: Arc::default(),
            subscriptions: BTreeMap::new(),
            subscribe,
        }
    }
}

impl Watches {
    fn refresh(&mut self, targets: impl IntoIterator<Item = Target>) {
        let mut available = BTreeMap::new();
        for target in targets {
            let Ok(meta) = fs::metadata(&target.root) else {
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            let Ok(identity) = crate::compat::path_identity(&target.root, &meta) else {
                continue;
            };
            available.insert(
                (target.project_id.clone(), target.root.clone()),
                (target, identity),
            );
        }
        self.subscriptions.retain(|key, sub| {
            available.get(key).is_some_and(|(target, identity)| {
                sub.identity == *identity
                    && sub.share_memory == target.share_memory
                    && sub.share_plan == target.share_plan
                    && sub.share_skill == target.share_skill
            })
        });
        for (key, (target, identity)) in available {
            if self.subscriptions.contains_key(&key) {
                continue;
            }
            let watcher = (self.subscribe)(&target, self.pending.clone())
                .map_err(|error| {
                    eprintln!(
                        "Local edit watch {}: {error}; using the periodic sync timer",
                        target.root.display()
                    );
                })
                .ok();
            self.subscriptions.insert(
                key,
                Subscription {
                    identity,
                    share_memory: target.share_memory,
                    share_plan: target.share_plan,
                    share_skill: target.share_skill,
                    _watcher: watcher,
                },
            );
        }
    }
}

fn relative_to_root<'a>(root: &Path, canonical: &Path, path: &'a Path) -> Option<&'a Path> {
    path.strip_prefix(root)
        .or_else(|_| path.strip_prefix(canonical))
        .ok()
}

fn is_relevant_relative(
    relative: &Path,
    share_memory: bool,
    share_plan: bool,
    share_skill: bool,
) -> bool {
    if relative.as_os_str().is_empty()
        || !memory_context::discoverable(relative)
        || relative.file_name().is_some_and(|name| name == ".DS_Store")
    {
        return false;
    }
    if share_skill && SKILL_DIRS.iter().any(|dir| relative.starts_with(dir)) {
        return true;
    }
    if share_plan
        && PLAN_DIRS.iter().any(|dir| relative.starts_with(dir))
        && relative
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return true;
    }
    share_memory
        && relative
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| {
                matches!(
                    name,
                    "AGENTS.md" | "AGENTS.override.md" | "CLAUDE.md" | "MEMORY.md"
                )
            })
}

fn watch_paths(watcher: &mut RecommendedWatcher, target: &Target) -> notify::Result<()> {
    #[cfg(target_os = "linux")]
    {
        // Avoid exhausting inotify descriptors by watching only root and
        // dedicated skill/plan folders on Linux.
        watcher.watch(&target.root, RecursiveMode::NonRecursive)?;
        for dir in SKILL_DIRS.into_iter().chain(PLAN_DIRS) {
            let sub = target.root.join(dir);
            if sub.is_dir() {
                let _ = watcher.watch(&sub, RecursiveMode::Recursive);
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        watcher.watch(&target.root, RecursiveMode::Recursive)
    }
}

fn subscribe(target: &Target, pending: Arc<Pending>) -> notify::Result<RecommendedWatcher> {
    let root = target.root.clone();
    let canonical = fs::canonicalize(&target.root).unwrap_or_else(|_| target.root.clone());
    let project_id = target.project_id.clone();
    let share_memory = target.share_memory;
    let share_plan = target.share_plan;
    let share_skill = target.share_skill;
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else {
            return;
        };
        if event.kind.is_access() || matches!(event.kind, EventKind::Other) {
            return;
        }
        if event.paths.iter().any(|path| {
            relative_to_root(&root, &canonical, path)
                .is_some_and(|rel| is_relevant_relative(rel, share_memory, share_plan, share_skill))
        }) {
            pending.signal(&project_id);
        }
    })?;
    watch_paths(&mut watcher, target)?;
    Ok(watcher)
}

fn ready_for_sync(db: &Connection) -> Result<bool> {
    let signed_in = db::get(db, "user")?.as_str().is_some_and(|s| !s.is_empty());
    if !signed_in {
        return Ok(false);
    }
    Ok(db::get(db, "onboarding")?["active"] != true)
}

fn targets_from_db(db: &Connection) -> Result<Vec<Target>> {
    if !ready_for_sync(db)? {
        return Ok(Vec::new());
    }
    let mut targets = Vec::new();
    for project in db::rows(
        db,
        &format!("SELECT value FROM projects WHERE {}", projects::ACTIVE),
        &[],
    )? {
        if project["knowledgeRole"] == "consumer" {
            continue;
        }
        let share_memory = projects::sharing_allowed(&project, "memory");
        let share_plan = projects::sharing_allowed(&project, "plan");
        let share_skill = projects::sharing_allowed(&project, "skill");
        if !share_memory && !share_plan && !share_skill {
            continue;
        }
        let Some(project_id) = project["id"].as_str() else {
            continue;
        };
        let (ready_project, _) = sources::without_waiting(db, &project)?;
        let paused = sources::paused_upload_sources(&ready_project);
        for view in sources::views(&ready_project) {
            if paused.contains(&view["sourceId"]) {
                continue;
            }
            if let Some(path) = view["path"].as_str().filter(|p| !p.is_empty()) {
                targets.push(Target {
                    project_id: project_id.to_owned(),
                    root: PathBuf::from(path),
                    share_memory,
                    share_plan,
                    share_skill,
                });
            }
        }
    }
    Ok(targets)
}

/// Queues `projects` unless a job for the project is already queued/running
/// or held back by a user cancel, preserving retry backoffs and cancel holds.
fn request_sync(db: &Connection, projects: &BTreeSet<String>) -> Result<()> {
    if projects.is_empty() || !ready_for_sync(db)? {
        return Ok(());
    }
    let now = SyncQueue::now();
    for project_id in projects {
        if SyncQueue::queued(db, project_id)? || SyncQueue::held(db, project_id, now)? {
            continue;
        }
        SyncQueue::request(db, project_id, Priority::Local, REASON)?;
    }
    Ok(())
}

async fn run(mut watches: Watches) {
    let pending = watches.pending.clone();
    let mut last_requested: BTreeMap<String, Instant> = BTreeMap::new();
    let mut deferred: BTreeSet<String> = BTreeSet::new();
    let mut next_refresh = Instant::now();
    loop {
        let next_deferred = deferred
            .iter()
            .filter_map(|id| last_requested.get(id).map(|at| *at + COOLDOWN))
            .min();
        enum Event {
            Refresh,
            Wake,
            Deferred,
        }
        let event = tokio::select! {
            biased;
            () = tokio::time::sleep_until(next_refresh) => Event::Refresh,
            () = pending.wake.notified() => Event::Wake,
            () = async {
                match next_deferred {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending::<()>().await,
                }
            } => Event::Deferred,
        };
        if matches!(event, Event::Refresh) {
            let Ok(next) = tokio::task::spawn_blocking(move || {
                if !crate::onboarding::sync_running().unwrap_or(false) {
                    match db::open().and_then(|db| targets_from_db(&db)) {
                        Ok(targets) => watches.refresh(targets),
                        Err(error) => eprintln!("Local edit watch refresh: {error}"),
                    }
                }
                watches
            })
            .await
            else {
                return;
            };
            watches = next;
            next_refresh = Instant::now() + REFRESH_INTERVAL;
            continue;
        }
        if matches!(event, Event::Wake) {
            tokio::time::sleep(DEBOUNCE).await;
        }
        let now = Instant::now();
        let mut candidates = pending.take();
        candidates.append(&mut deferred);
        let mut ready = BTreeSet::new();
        for id in candidates {
            if last_requested
                .get(&id)
                .is_none_or(|at| now.duration_since(*at) >= COOLDOWN)
            {
                ready.insert(id);
            } else {
                deferred.insert(id);
            }
        }
        if ready.is_empty() {
            continue;
        }
        let queued = ready.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            if crate::onboarding::sync_running().unwrap_or(false) {
                return Ok(false);
            }
            db::open().and_then(|db| request_sync(&db, &queued).map(|()| true))
        })
        .await;
        match outcome {
            Ok(Ok(true)) => {
                for id in ready {
                    last_requested.insert(id, now);
                }
            }
            Ok(Ok(false)) => {
                deferred.extend(ready);
            }
            Ok(Err(error)) => {
                eprintln!("Local edit watch queue: {error}");
                deferred.extend(ready);
            }
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct TestHome {
        _guard: std::sync::MutexGuard<'static, ()>,
        dir: tempfile::TempDir,
        previous: Option<std::ffi::OsString>,
    }

    impl TestHome {
        fn new() -> Self {
            let guard = crate::tests::SERIAL
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let dir = tempfile::tempdir().unwrap();
            let previous = std::env::var_os("ORKA_TEST_HOME");
            std::env::set_var("ORKA_TEST_HOME", dir.path());
            Self {
                _guard: guard,
                dir,
                previous,
            }
        }

        fn db(&self) -> Connection {
            db::open_at(self.dir.path()).unwrap()
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var("ORKA_TEST_HOME", value),
                None => std::env::remove_var("ORKA_TEST_HOME"),
            }
        }
    }

    #[test]
    fn relevant_change_matches_shared_instructions_plans_skills_and_ignores_noise() {
        let check = |path: &str, mem: bool, plan: bool, skill: bool| {
            is_relevant_relative(Path::new(path), mem, plan, skill)
        };
        assert!(check("CLAUDE.md", true, false, false));
        assert!(check("AGENTS.md", true, false, false));
        assert!(check("sub/AGENTS.override.md", true, false, false));
        assert!(check("MEMORY.md", true, false, false));
        assert!(!check("README.md", true, true, true));
        assert!(!check("docs/CHANGELOG.md", true, true, true));
        assert!(!check("CLAUDE.md", false, true, true));

        assert!(check(".claude/plans/rollout.md", false, true, false));
        assert!(check(".codex/plans/step.MD", false, true, false));
        assert!(!check(".claude/plans/rollout.md", true, false, true));

        assert!(check(".claude/skills/deploy/SKILL.md", false, false, true));
        assert!(check(
            ".agents/skills/deploy/scripts/run.sh",
            false,
            false,
            true
        ));
        assert!(!check(
            ".agents/skills/deploy/scripts/run.sh",
            true,
            true,
            false
        ));

        for ignored in [
            ".git/CLAUDE.md",
            ".orka/memory/CLAUDE.md",
            "node_modules/pkg/CLAUDE.md",
            "target/doc/AGENTS.md",
            "vendor/AGENTS.md",
            "src/main.rs",
            ".claude/skills/deploy/.DS_Store",
        ] {
            assert!(
                !check(ignored, true, true, true),
                "expected {ignored} to be ignored"
            );
        }
    }

    #[test]
    fn relative_to_root_matches_both_raw_and_canonical_prefixes() {
        let raw = Path::new("/var/tmp/repo");
        let canonical = Path::new("/private/var/tmp/repo");
        assert_eq!(
            relative_to_root(raw, canonical, Path::new("/var/tmp/repo/CLAUDE.md")),
            Some(Path::new("CLAUDE.md"))
        );
        assert_eq!(
            relative_to_root(raw, canonical, Path::new("/private/var/tmp/repo/CLAUDE.md")),
            Some(Path::new("CLAUDE.md"))
        );
        assert_eq!(
            relative_to_root(raw, canonical, Path::new("/other/CLAUDE.md")),
            None
        );
    }

    #[test]
    fn watches_refresh_updates_targets_and_tolerates_subscribe_failure() {
        let dir = tempfile::tempdir().unwrap();
        let mut watches = Watches {
            subscribe: |_, _| Err(notify::Error::generic("injected")),
            ..Watches::default()
        };
        let target = Target {
            project_id: "proj-1".into(),
            root: dir.path().to_path_buf(),
            share_memory: true,
            share_plan: false,
            share_skill: true,
        };
        watches.refresh([target]);
        assert_eq!(watches.subscriptions.len(), 1);
        assert!(watches
            .subscriptions
            .values()
            .all(|sub| sub._watcher.is_none()));

        watches.refresh(std::iter::empty());
        assert!(watches.subscriptions.is_empty());
    }

    #[test]
    fn targets_from_db_respects_roles_sharing_onboarding_and_waiting_sources() {
        let db_dir = tempfile::tempdir().unwrap();
        let db = db::open_at(db_dir.path()).unwrap();

        // Signed out -> no targets.
        assert!(targets_from_db(&db).unwrap().is_empty());

        db::set(&db, "user", &json!("user-1")).unwrap();
        for (id, role, sharing) in [
            (
                "active",
                "contributor",
                json!({"memory": true, "plan": true, "skill": false}),
            ),
            (
                "consumer",
                "consumer",
                json!({"memory": true, "plan": true, "skill": true}),
            ),
            (
                "off",
                "contributor",
                json!({"memory": false, "plan": false, "skill": false}),
            ),
        ] {
            let project = json!({
                "id": id,
                "name": id,
                "path": "/tmp/project",
                "knowledgeRole": role,
                "sharing": sharing,
            });
            db::upsert(&db, "projects", id, id, &project).unwrap();
        }
        let targets = targets_from_db(&db).unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].project_id, "active");
        assert!(targets[0].share_memory);
        assert!(targets[0].share_plan);
        assert!(!targets[0].share_skill);

        // Active onboarding -> no targets.
        db::set(&db, "onboarding", &json!({"active": true})).unwrap();
        assert!(targets_from_db(&db).unwrap().is_empty());
    }

    #[test]
    fn request_sync_preserves_existing_backoff_and_cancel_holds() {
        let home = TestHome::new();
        let db = home.db();
        db::set(&db, "user", &json!("user-1")).unwrap();

        let backed_off = "proj-backoff";
        let future = SyncQueue::now() + 120_000;
        SyncQueue::request_at(&db, backed_off, Priority::Local, "retry", future).unwrap();

        let cancelled = "proj-cancelled";
        SyncQueue::request(&db, cancelled, Priority::User, "sync now").unwrap();
        SyncQueue::mark_cancelled(&db, cancelled).unwrap();
        SyncQueue::cancel(&db, cancelled).unwrap();

        let ready_proj = "proj-ready";
        let set: BTreeSet<String> = [backed_off, cancelled, ready_proj]
            .into_iter()
            .map(str::to_owned)
            .collect();
        request_sync(&db, &set).unwrap();

        // Only proj-ready should be runnable immediately; backoff and cancel hold stay intact.
        let job = SyncQueue::next(&db, SyncQueue::now()).unwrap().unwrap();
        assert_eq!(job.project, ready_proj);
        assert_eq!(job.reason(), REASON);
    }

    #[tokio::test]
    async fn real_md_and_skill_edits_signal_watcher_and_queue_local_sync() {
        let home = TestHome::new();
        let db = home.db();
        db::set(&db, "user", &json!("user-1")).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let skill_dir = dir.path().join(".claude/skills/demo");
        fs::create_dir_all(&skill_dir).unwrap();

        let project_id = "proj-watch";
        let project = json!({
            "id": project_id,
            "name": "Watch test",
            "path": dir.path(),
            "sharing": {"memory": true, "skill": true}
        });
        db::upsert(&db, "projects", project_id, project_id, &project).unwrap();

        let targets = targets_from_db(&db).unwrap();
        assert_eq!(targets.len(), 1);

        let mut watches = Watches::default();
        watches.refresh(targets);
        let pending = watches.pending.clone();
        // macOS FSEvents may replay the skill folder created before watching.
        tokio::time::sleep(Duration::from_millis(250)).await;
        let _ = pending.take();

        // Ignored files (code and non-instruction README.md) should not signal.
        fs::write(dir.path().join("main.rs"), "fn main() {}").unwrap();
        fs::write(dir.path().join("README.md"), "# Readme\n").unwrap();
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(pending.take().is_empty());

        let wait_for_project = || async {
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    let changed = pending.take();
                    if changed.contains(project_id) {
                        return changed;
                    }
                    pending.wake.notified().await;
                }
            })
            .await
        };

        // Editing a shared instruction .md file signals the project.
        fs::write(dir.path().join("CLAUDE.md"), "# Team rules\n").unwrap();
        let changed = wait_for_project()
            .await
            .expect("expected watcher wakeup for CLAUDE.md edit");

        // Queueing from the watcher creates a local sync job.
        request_sync(&db, &changed).unwrap();
        let job = SyncQueue::next(&db, SyncQueue::now()).unwrap().unwrap();
        assert_eq!(job.project, project_id);
        assert_eq!(job.reason(), REASON);

        // Drain any trailing event from the CLAUDE.md write, then edit a skill file.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _ = pending.take();
        fs::write(skill_dir.join("SKILL.md"), "# Demo skill\n").unwrap();
        wait_for_project()
            .await
            .expect("expected watcher wakeup for SKILL.md edit");
    }
}
