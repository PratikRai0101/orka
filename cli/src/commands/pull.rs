use super::{current_checkout, linked_here, now, one_line, Output, Signed};
use crate::api::Api;
use crate::apply::{self, Outcome, State};
use crate::config;
use crate::desktop;
use crate::download_cache::{self, Cache};
use crate::error::{Error, Result};
use crate::exclude;
use crate::files::{self, digest};
use crate::git;
use crate::layout::{self, Target, Unit};
use crate::memory;
use crate::paths::display;
use crate::snapshot;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
};

pub fn pull(json: bool) -> Result<Output> {
    desktop::refuse_writes()?;
    let mut signed = Signed::load(linked_here()?.as_deref())?;
    let root = current_checkout()?;
    let link = need_link(&root)?;
    let account = signed
        .account()?
        .ok_or("The sign-in did not identify an account.")?;
    receive(&root, &link, &signed, &account, json, false, || Ok(()))
}

pub(super) fn need_link(root: &Path) -> Result<config::Link> {
    config::link_for(root)?.ok_or_else(|| {
        Error::failed("This checkout isn't linked to a project. Run `thencee link` first.")
    })
}

pub(super) fn check_link(link: &config::Link, signed: &Signed, account: &str) -> Result<()> {
    if link.server != signed.credential.server {
        return Err(Error::failed(format!(
            "This checkout is linked on {}, but thencee is signed in to {}. Run `thencee link` again.",
            link.server, signed.credential.server
        )));
    }
    if link
        .account_id
        .as_deref()
        .is_some_and(|linked| account != linked)
    {
        return Err(Error::failed(
            "This checkout was linked by another account. Run `thencee link` again.",
        ));
    }
    Ok(())
}

pub(super) fn receive(
    root: &Path,
    link: &config::Link,
    signed: &Signed,
    account: &str,
    json: bool,
    full: bool,
    before_apply: impl Fn() -> Result<()>,
) -> Result<Output> {
    check_link(link, signed, account)?;
    if uuid::Uuid::parse_str(&link.project_id).is_err() {
        return Err(Error::failed(
            "This checkout's project ID is invalid. Run `thencee link` again.",
        ));
    }
    check_git_folder(root)?;
    // Lock before reading the feed. Otherwise a slow request for an older
    // snapshot could finish after a newer pull and put old files back.
    let _pulling = apply::hold(root)?;
    if config::link_for(root)?.as_ref() != Some(link) {
        return Err(Error::failed(
            "The checkout link changed. Run thencee pull again.",
        ));
    }
    super::engine::check_basic_owner(root)?;
    let session = signed.saved_session();
    let authorization = session.and_then(|session| {
        crate::hook_context::authorization(session, &link.project_id)
            .ok()
            .flatten()
    });
    let snapshot = snapshot::fetch(&signed.api, &link.project_id, session)?;
    let held_memory = snapshot.held_memory;
    let source = json!(link.source_id);
    let resources: Vec<Value> = snapshot
        .resources
        .into_iter()
        .filter(|resource| matches!(resource["kind"].as_str(), Some("memory" | "skill" | "plan")))
        .collect();
    let mut plan = layout::plan(root, &resources, &source, snapshot.governed);

    let previous = apply::load(root)?
        .map(|record| record.for_project(&link.project_id))
        .unwrap_or_default();
    // The feed keeps a deleted item as a tombstone for everyone who can still
    // read it. An item that is simply missing, because access was hidden or
    // the grant narrowed, keeps its files, as in the app.
    let deleted: BTreeSet<String> = resources
        .iter()
        .filter(|resource| resource["deleted"] == true && resource["access"]["mode"] != "hidden")
        .filter_map(|resource| resource["resourceId"].as_str().map(str::to_owned))
        .collect();
    // The service scopes resource IDs to projects, but the checkout record
    // can associate each ID with only one project.
    if let Some(id) = plan
        .units
        .iter()
        .filter_map(|unit| unit.resource_id.as_deref())
        .chain(deleted.iter().map(String::as_str))
        .find(|id| previous.project_of(id) != previous.project_id)
    {
        return Err(Error::failed(format!(
            "Resource {id} is already recorded for another project. Link this project in a separate checkout and pull there. The files and pull record in this checkout were left unchanged."
        )));
    }

    let mut sizes = HashMap::new();
    for file in resources
        .iter()
        .flat_map(|resource| resource["files"].as_array().into_iter().flatten())
    {
        if let (Some(hash), Some(size)) = (file["hash"].as_str(), file["size"].as_u64()) {
            sizes.insert(hash.to_owned(), size);
        }
    }
    // The index lists memories by their text, so it needs every memory's
    // first file even when the memory itself was skipped.
    let catalog_hashes: BTreeSet<String> = resources
        .iter()
        .filter(|r| {
            r["kind"] == "memory"
                && r["deleted"] == false
                && r["sourceId"] == source
                && r["access"]["mode"] != "hidden"
        })
        .filter_map(|r| r["files"][0]["hash"].as_str().map(str::to_owned))
        .collect();
    let held = crate::approvals::hold(&signed.api.server, account, link, &plan.units, json)?;
    plan.units.retain(|unit| !held.contains(unit));
    let cache = Cache::open(&signed.api.server, account, &link.project_id);
    let Downloads {
        mut content,
        unusable,
    } = download(
        &signed.api,
        &link.project_id,
        root,
        &plan.units,
        &catalog_hashes,
        &sizes,
        DownloadPolicy {
            cache: cache.as_ref(),
            full,
        },
    )?;
    if let Some(cache) = cache {
        cache.trim();
    }
    let texts: HashMap<String, String> = catalog_hashes
        .iter()
        .filter_map(|hash| {
            let text = String::from_utf8(content.get(hash)?.clone()).ok()?;
            Some((hash.clone(), text))
        })
        .collect();
    let index = memory::index(&resources, &texts, &source, snapshot.governed).into_bytes();
    let index_hash = digest(&index);
    content.insert(index_hash.clone(), index);
    plan.units.push(Unit {
        kind: layout::Kind::Memory,
        resource_id: None,
        title: "Memory index".into(),
        path: memory::INDEX_PATH.into(),
        folder: false,
        files: vec![Target {
            path: memory::INDEX_PATH.into(),
            hash: index_hash,
            executable: false,
        }],
        review: false,
    });

    // Without its record, every file here is yours. With it, the items that
    // a pull for another project put here stay that project's.
    before_apply()?;
    apply::ready_own_folder(root)?;
    // Git is asked about every place this pull may write, stage or remove.
    let mut places: Vec<String> = plan
        .units
        .iter()
        .flat_map(|unit| [unit.path.clone(), unit.incoming()])
        .collect();
    places.extend(previous.items.keys().cloned());
    places.extend(previous.files.keys().cloned());
    places.extend(previous.staged.keys().cloned());
    let tracked = git::tracked(root, &pathspecs(&places))?;
    let decisions = apply::decide(root, &plan.units, &content, &previous, &tracked);
    // The record names the checkout's ID, so it stays the checkout's when the
    // checkout moves.
    let found = apply::checkout_id(root);
    let id = found
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    // Before anything is written, the record says what will be, so a pull
    // that stops before it saves its record again still knows which files
    // it wrote. A pull that can't save it changes nothing.
    let mut record = previous.clone();
    record.root = root.to_string_lossy().into_owned();
    record.checkout = Some(id.clone());
    record.project_id = link.project_id.clone();
    record.source_id = link.source_id.clone();
    record.pending = Some(decisions.pending.clone());
    before_apply()?;
    apply::save(root, &record).map_err(|error| {
        Error::failed(format!(
            "{}. A pull saves its record there before it writes anything, so this one changed nothing.",
            error.message.trim_end_matches('.')
        ))
    })?;
    // Read at the start of the pull, so this fails only if the file changed.
    let linked: Vec<PathBuf> = config::links()
        .unwrap_or_default()
        .into_iter()
        .map(|link| PathBuf::from(link.root))
        .collect();
    // And Git's exclude file hides each file before it is written. Files
    // that thencee wrote and that a pull replaces are checked against what
    // they hold now, so they stay hidden. A pull that can't update it stops,
    // and its record goes back to what it was, so it changed nothing. Paths
    // it leaves visible are named with the update after the pull's.
    let mut early = Vec::new();
    if exclude::link(root).is_none() && decisions.pending != apply::Pending::default() {
        let hidden = excluded(&record.clone().settled(|_, _| apply::Found::Same), &tracked);
        let update = exclude::update(root, &hidden, &linked, |checkout| {
            recorded(checkout, root, &previous)
        })
        .map_err(|error| {
            // Without a record before, one with no root is none.
            let _ = apply::save(root, &previous);
            Error::failed(format!(
                "Couldn't update Git's exclude file: {}. A pull hides each file there before it writes it, so this one changed nothing.",
                error.message.trim_end_matches('.')
            ))
        })?;
        early = update.visible;
    }
    let mut warnings = Vec::new();
    // Before anything lands in `.thencee/`.
    if let Err(error) = exclude::hide_own(root, &tracked) {
        warnings.push(format!(
            "Couldn't write {}: {}. Until a pull can, only Git's exclude file keeps .thencee/ hidden.",
            exclude::OWN_IGNORE,
            error.message.trim_end_matches('.')
        ));
    }
    let mut unmarked = None;
    let checkout = match found {
        Some(_) => Some(id),
        None => match apply::mark(root, &id) {
            Ok(true) => Some(id),
            Ok(false) => {
                unmarked = Some(format!(
                    "{} doesn't hold an ID, and thencee never replaces it, so the record of this pull names only this folder: if you move the checkout, its next pull has no record. Delete that file, and the next pull gives the checkout an ID.",
                    apply::CHECKOUT_ID
                ));
                None
            }
            Err(error) => {
                unmarked = Some(format!(
                    "Couldn't give this checkout an ID: {}. So the record of this pull names only this folder: if you move the checkout, its next pull has no record.",
                    error.message.trim_end_matches('.')
                ));
                None
            }
        },
    };
    // Each pull that can't says so, but once while it stays that way.
    warnings.extend(unmarked.filter(|_| !previous.unmarked));
    let mut report = apply::apply(
        root,
        &plan.units,
        &content,
        &previous,
        decisions,
        &tracked,
        &deleted,
    )?;
    // A file that couldn't be downloaded fails only the items that need it.
    for (unit, outcome) in plan.units.iter().zip(&mut report.outcomes) {
        let reason = unit.files.iter().find_map(|file| {
            let reason = unusable.get(&file.hash)?;
            Some(format!("Couldn't download {}: {reason}", file.path))
        });
        if let (Outcome::Failed(message), Some(reason)) = (outcome, reason) {
            *message = reason;
        }
    }
    report.absent.retain(|path| !held.kept_path(path));
    report.state.root = root.to_string_lossy().into_owned();
    report.state.unmarked = checkout.is_none();
    report.state.checkout = checkout;
    report.state.project_id = link.project_id.clone();
    report.state.source_id = link.source_id.clone();
    report.state.pulled_at = now();
    stop_for_tests();
    apply::save(root, &report.state)?;
    if let Err(error) = crate::hook_context::refresh(
        root,
        link,
        account,
        &resources,
        &held_memory,
        &texts,
        authorization.as_ref(),
    ) {
        warnings.push(format!(
            "Couldn't refresh local prompt context: {}",
            error.message
        ));
    }

    let hidden = excluded(&report.state, &tracked);
    let update = match exclude::link(root) {
        // Such a file stays as it is, however many pulls run.
        Some(link) => Err(format!(
            "Left Git's exclude file alone: {} is a link, which other repositories may share. The files thencee pulls outside .thencee/ show as untracked, and `git add -A` would add them.",
            display(&link)
        )),
        None => exclude::update(root, &hidden, &linked, |checkout| {
            recorded(checkout, root, &report.state)
        })
        .map_err(|error| {
            format!(
                "Couldn't update Git's exclude file: {}. Until a pull can update it, the files thencee pulls outside .thencee/ may show as untracked, and files you changed may stay hidden.",
                error.message.trim_end_matches('.')
            )
        }),
    };
    let mut exclusion = match update {
        Ok(update) => {
            if update.unlocked {
                warnings.push(
                    "This file system can't lock Git's exclude file, so the pull updated it without waiting for pulls in other worktrees. If one ran at the same time, pull again.".to_owned(),
                );
            }
            for path in &update.missing {
                warnings.push(format!(
                    "A worktree of this repository is missing at {}. If you moved it, run `git worktree repair` in it (Git 2.29 or later) or move it back, then pull. If you deleted it, run `git worktree prune`.",
                    display(path)
                ));
            }
            Exclusion {
                file: Some(display(&update.file)),
                visible: update.visible,
            }
        }
        Err(warning) => {
            warnings.push(warning);
            Exclusion {
                file: None,
                visible: Vec::new(),
            }
        }
    };
    exclusion.visible.extend(early);
    exclusion.visible.sort();
    exclusion.visible.dedup();
    let mut output = summary(
        link,
        root,
        snapshot.governed,
        &plan,
        &report,
        exclusion,
        warnings,
    );
    held.append_to(&mut output);
    Ok(output)
}

/// The record of the last pull in `checkout`, as far as its block in Git's
/// exclude file goes: for `root`, `state`. `None` when there is no record it
/// can read.
fn recorded(checkout: &Path, root: &Path, state: &State) -> Option<exclude::Recorded> {
    let other: State;
    let state = if checkout == root {
        state
    } else {
        other = apply::load(checkout).ok()??;
        &other
    };
    Some(exclude::Recorded {
        root: PathBuf::from(&state.root),
        files: state
            .files
            .iter()
            .chain(&state.staged)
            .map(|(path, hash)| (path.clone(), hash.clone()))
            .collect(),
    })
}

/// What Git doesn't need to see: thencee's own folder, and each file it
/// wrote or staged that Git doesn't track. A skill folder thencee wrote goes
/// in whole unless Git tracks something inside it. A file that was already
/// there is never recorded, so it never lands here.
fn excluded(state: &State, tracked: &BTreeSet<String>) -> BTreeSet<String> {
    let untracked = |path: &str| {
        let folder = format!("{path}/");
        !tracked
            .iter()
            .any(|file| file == path || file.starts_with(&folder))
    };
    let mut excluded = BTreeSet::from([exclude::OWN.to_owned()]);
    for path in state.files.keys().chain(state.staged.keys()) {
        if path.starts_with(exclude::OWN) {
            continue;
        }
        let folder = state
            .items
            .keys()
            .find(|item| path.starts_with(&format!("{item}/")));
        match folder {
            Some(folder) if untracked(folder) => excluded.insert(format!("{folder}/")),
            _ if untracked(path) => excluded.insert(path.clone()),
            _ => false,
        };
    }
    excluded
}

/// What the pull did with Git's exclude file.
struct Exclusion {
    /// The file, when the pull could update it.
    file: Option<String>,
    /// The paths no block hides because a checkout has a file of yours
    /// there, with that checkout.
    visible: Vec<(String, PathBuf)>,
}

/// The paths to ask Git about, each once: `.thencee/` as one folder, and
/// nothing inside a folder that is already asked about.
fn pathspecs(paths: &[String]) -> BTreeSet<String> {
    let all: BTreeSet<&str> = paths
        .iter()
        .map(|path| match path.strip_prefix(".thencee/") {
            Some(_) => ".thencee",
            None => path.as_str(),
        })
        .collect();
    all.iter()
        .filter(|path| {
            !all.iter()
                .any(|folder| path.starts_with(&format!("{folder}/")))
        })
        .map(|path| (*path).to_owned())
        .collect()
}

/// The verified bytes of each file by hash, and why any other file can't be used.
struct Downloads {
    content: HashMap<String, Vec<u8>>,
    unusable: HashMap<String, String>,
}

struct DownloadPolicy<'a> {
    cache: Option<&'a Cache>,
    full: bool,
}

/// Gets the bytes for every file to write, reusing matching local copies and
/// downloading each remaining blob once. Files that can't be used are left
/// out, with the reason, so only the items that need them fail.
fn download(
    api: &Api,
    project: &str,
    root: &Path,
    units: &[Unit],
    extra: &BTreeSet<String>,
    sizes: &HashMap<String, u64>,
    policy: DownloadPolicy<'_>,
) -> Result<Downloads> {
    let mut local: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for unit in units {
        for (file, incoming) in unit.files.iter().zip(unit.incoming_files()) {
            local
                .entry(&file.hash)
                .or_default()
                .extend([file.path.clone(), incoming.path]);
        }
    }
    let hashes = local
        .keys()
        .copied()
        .chain(extra.iter().map(String::as_str))
        .collect::<BTreeSet<_>>();
    let mut content = HashMap::new();
    let mut unusable = HashMap::new();
    let mut needed = Vec::new();
    for hash in hashes {
        let Some(&size) = sizes.get(hash) else {
            unusable.insert(
                hash.to_owned(),
                "The service gave no size for it".to_owned(),
            );
            continue;
        };
        if !download_cache::blob_hash(hash) {
            unusable.insert(
                hash.to_owned(),
                "The service gave an invalid blob hash".to_owned(),
            );
            continue;
        }
        if size > crate::api::MAX_BLOB {
            unusable.insert(
                hash.to_owned(),
                "It is larger than the service allows".to_owned(),
            );
            continue;
        }
        if !policy.full {
            let reused = local
                .get(hash)
                .into_iter()
                .flatten()
                .find_map(|path| {
                    let path = root.join(path);
                    let metadata = fs::symlink_metadata(&path).ok()?;
                    if !metadata.is_file() || metadata.len() != size {
                        return None;
                    }
                    let bytes = fs::read(&path).ok()?;
                    orka_sync::blob_matches(&bytes, hash, size).then_some(bytes)
                })
                .or_else(|| policy.cache?.read(hash, size));
            if let Some(bytes) = reused {
                content.insert(hash.to_owned(), bytes);
                continue;
            }
        }
        needed.push((hash, size));
    }
    let supported = !needed.is_empty()
        && api
            .get("/v2/instance")
            .is_ok_and(|instance| instance["blobLinks"] == 1);
    let hashes = needed.iter().map(|(hash, _)| *hash).collect::<Vec<_>>();
    let links = api.blob_links(project, &hashes, supported);
    for (hash, size) in needed {
        let fetched = match links
            .get(hash)
            .and_then(|url| api.signed_blob(url, project, hash, size))
        {
            Some(bytes) => Ok(bytes),
            None => api.blob(project, hash, size)?,
        };
        match fetched {
            Ok(bytes) => {
                if let Some(cache) = policy.cache {
                    cache.write(hash, &bytes);
                }
                content.insert(hash.to_owned(), bytes);
            }
            Err(reason) => {
                unusable.insert(hash.to_owned(), reason);
            }
        }
    }
    Ok(Downloads { content, unusable })
}

#[derive(Default)]
struct Counts {
    added: usize,
    updated: usize,
    unchanged: usize,
    staged: usize,
    failed: usize,
}

fn rank(outcome: &Outcome) -> u8 {
    match outcome {
        Outcome::Unchanged => 0,
        Outcome::Added => 1,
        Outcome::Updated => 2,
        Outcome::Staged(_) => 3,
        Outcome::Failed(_) => 4,
    }
}

/// Debug builds stop here, before the pull saves its record again, when
/// `THENCEE_TEST_STOP` is set, as a pull killed after it wrote its files
/// would, since tests can't time a kill. They exit with 9, as no run
/// otherwise does.
fn stop_for_tests() {
    #[cfg(debug_assertions)]
    if std::env::var_os("THENCEE_TEST_STOP").is_some() {
        std::process::exit(9);
    }
}

/// Stops a pull that can't write where it keeps its record and Git's
/// exclude file, in the checkout's Git folder, which some agent sandboxes
/// protect, before it changes anything. Git would see the files of a pull
/// that can't update the exclude file.
fn check_git_folder(root: &Path) -> Result<()> {
    let mut folders = vec![apply::record_folder(root)?];
    // An exclude file that is a link is left alone.
    if exclude::link(root).is_none() {
        folders.extend(git::exclude_file(root)?.parent().map(Path::to_path_buf));
    }
    for folder in folders {
        files::writable(&folder).map_err(|error| {
            Error::failed(format!(
                "Can't write to {}: {error}. thencee needs to write to this checkout's Git folder, where it keeps its record of each pull and Git's exclude file, so it changed nothing. If a sandbox protects that folder, as some agent sandboxes do, run thencee outside it or allow it to write there, then pull again.",
                display(&folder)
            ))
        })?;
    }
    Ok(())
}

fn summary(
    link: &config::Link,
    root: &Path,
    governed: bool,
    plan: &layout::Plan,
    report: &apply::Report,
    exclusion: Exclusion,
    warnings: Vec<String>,
) -> Output {
    // One outcome per shared item: a skill's two copies count once, as the
    // copy that needs the most attention.
    let mut items: BTreeMap<(layout::Kind, String), &Outcome> = BTreeMap::new();
    let mut staged = Vec::new();
    let mut failed = Vec::new();
    // Staged copies from earlier pulls that still wait. A copy of yours that
    // has the incoming version is named once, with the files of yours that
    // have the team's text.
    let mut waiting = 0;
    for (unit, outcome) in plan.units.iter().zip(&report.outcomes) {
        if let Some(id) = &unit.resource_id {
            let entry = items.entry((unit.kind, id.clone())).or_insert(outcome);
            if rank(outcome) > rank(entry) {
                *entry = outcome;
            }
        }
        match outcome {
            Outcome::Staged(staging) => {
                waiting += usize::from(staging.again && !staging.yours);
                staged.push(json!({
                    "title": unit.title,
                    "path": unit.path,
                    "incoming": unit.incoming(),
                    "reason": staging.reason.key(),
                    "detail": staging.reason.describe(),
                    "localCopy": staging.beside,
                    "stagedBefore": staging.again,
                }))
            }
            Outcome::Failed(reason) => {
                failed.push(json!({"title":unit.title,"path":unit.path,"reason":reason}))
            }
            _ => {}
        }
    }
    let mut counts: BTreeMap<layout::Kind, Counts> = BTreeMap::new();
    for ((kind, _), outcome) in items {
        let count = counts.entry(kind).or_default();
        match outcome {
            Outcome::Added => count.added += 1,
            Outcome::Updated => count.updated += 1,
            Outcome::Unchanged => count.unchanged += 1,
            Outcome::Staged(_) => count.staged += 1,
            Outcome::Failed(_) => count.failed += 1,
        }
    }

    let repository = link
        .source_name
        .as_deref()
        .map(|name| format!(" (repository “{}”)", one_line(name)))
        .unwrap_or_default();
    let mut text = format!(
        "Pulled {}{repository} into {}.\n",
        one_line(&link.project_name),
        display(root)
    );
    let mut kinds = serde_json::Map::new();
    for kind in [
        layout::Kind::Memory,
        layout::Kind::Instruction,
        layout::Kind::Skill,
        layout::Kind::Plan,
    ] {
        let count = counts.remove(&kind).unwrap_or_default();
        let parts: Vec<String> = [
            (count.added, "added"),
            (count.updated, "updated"),
            (count.unchanged, "unchanged"),
            (count.staged, "staged"),
            (count.failed, "failed"),
        ]
        .into_iter()
        .filter(|(number, _)| *number > 0)
        .map(|(number, label)| format!("{number} {label}"))
        .collect();
        text.push_str(&format!(
            "{}: {}\n",
            kind.label(),
            if parts.is_empty() {
                "none".to_owned()
            } else {
                parts.join(", ")
            }
        ));
        kinds.insert(
            kind.key().into(),
            json!({"added":count.added,"updated":count.updated,"unchanged":count.unchanged,"staged":count.staged,"failed":count.failed}),
        );
    }
    // Staged copies are listed once, by the pull that stages them.
    let fresh = |beside: bool| {
        staged
            .iter()
            .filter(move |item| item["localCopy"] == beside && item["stagedBefore"] == false)
            .peekable()
    };
    let mut beside = fresh(true);
    if beside.peek().is_some() {
        text.push_str("Kept your version; the incoming version is next to it:\n");
        for item in beside {
            text.push_str(&format!(
                "  {} → {} ({})\n",
                item["path"].as_str().unwrap_or_default(),
                item["incoming"].as_str().unwrap_or_default(),
                item["detail"].as_str().unwrap_or_default()
            ));
        }
    }
    let mut review = fresh(false);
    if review.peek().is_some() {
        text.push_str("Staged for review:\n");
        for item in review {
            // Only a file you deleted has another reason: one Git tracks, or
            // one you deleted while the pull ran.
            let why = match item["reason"].as_str() {
                Some("review") => String::new(),
                _ => format!(" ({})", item["detail"].as_str().unwrap_or_default()),
            };
            text.push_str(&format!(
                "  {}: the team version is at {}{why}\n",
                item["path"].as_str().unwrap_or_default(),
                item["incoming"].as_str().unwrap_or_default()
            ));
        }
    }
    // Files of yours with the team's text are named once too, by the pull
    // that finds them.
    let mut yours = report
        .yours
        .iter()
        .filter(|path| !report.yours_before.contains(*path))
        .peekable();
    if yours.peek().is_some() {
        text.push_str("Already the team version, but thencee has no record of writing these. If an earlier pull wrote them, delete them and pull again:\n");
        for path in yours {
            text.push_str(&format!("  {path}\n"));
        }
    }
    if waiting > 0 {
        text.push_str(&format!(
            "{waiting} incoming version{} from earlier pulls still wait{} next to your files.\n",
            if waiting == 1 { "" } else { "s" },
            if waiting == 1 { "s" } else { "" }
        ));
    }
    if !report.removed.is_empty() {
        text.push_str(&format!(
            "Removed {} file{} of shared items that were deleted or moved.\n",
            report.removed.len(),
            if report.removed.len() == 1 { "" } else { "s" }
        ));
    }
    if !report.kept.is_empty() {
        text.push_str("Kept the old files of shared items that were deleted or moved:\n");
        for kept in &report.kept {
            let file = if kept.paths == [kept.file.as_str()] {
                "it".to_owned()
            } else {
                kept.file.clone()
            };
            let why = match kept.reason {
                apply::Reason::Tracked => format!("Git tracks {file}"),
                apply::Reason::Unrecorded => format!(
                    "you added {file}, so {} yours now",
                    if kept.paths.len() == 1 {
                        "it's"
                    } else {
                        "they're"
                    }
                ),
                _ => format!("you changed {file}"),
            };
            text.push_str(&format!("  {} ({why})\n", kept.paths.join(", ")));
        }
    }
    if !report.absent.is_empty() {
        text.push_str("No longer in this pull; kept:\n");
        for path in &report.absent {
            text.push_str(&format!("  {path}\n"));
        }
    }
    if !exclusion.visible.is_empty() {
        text.push_str("Left visible to Git, because a worktree has a file of yours there:\n");
        for (path, worktree) in &exclusion.visible {
            text.push_str(&format!("  {path} (in {})\n", display(worktree)));
        }
    }
    if !plan.skipped.is_empty() {
        text.push_str("Skipped:\n");
        for skipped in &plan.skipped {
            text.push_str(&format!(
                "  {}: {}\n",
                one_line(&skipped.title),
                skipped.reason
            ));
        }
    }
    if !failed.is_empty() {
        text.push_str("Couldn't write:\n");
        for item in &failed {
            text.push_str(&format!(
                "  {}: {}\n",
                item["path"].as_str().unwrap_or_default(),
                item["reason"].as_str().unwrap_or_default()
            ));
        }
    }
    for warning in &warnings {
        text.push_str(&format!("Note: {warning}\n"));
    }
    let skipped: Vec<Value> = plan
        .skipped
        .iter()
        .map(|item| json!({"resourceId":item.resource_id,"title":item.title,"reason":item.reason}))
        .collect();
    let kept: Vec<Value> = report
        .kept
        .iter()
        .map(|kept| json!({"paths":kept.paths,"file":kept.file,"reason":kept.reason.key()}))
        .collect();
    let visible: Vec<Value> = exclusion
        .visible
        .iter()
        .map(|(path, worktree)| json!({"path":path,"worktree":display(worktree)}))
        .collect();
    let output = Output::new(
        text,
        json!({
            "project": {"id": link.project_id, "name": link.project_name},
            "sourceId": link.source_id,
            "root": display(root),
            "governed": governed,
            "kinds": kinds,
            "staged": staged,
            "yours": report.yours,
            "removed": report.removed,
            "kept": kept,
            "notInPull": report.absent,
            "skipped": skipped,
            "failed": failed,
            "leftVisible": visible,
            "excludeFile": exclusion.file,
            "warnings": warnings,
        }),
    );
    if failed.is_empty() {
        output
    } else {
        output.failing(Error::failed(format!(
            "Couldn't write {} shared item{}. See \"failed\" for why.",
            failed.len(),
            if failed.len() == 1 { "" } else { "s" }
        )))
    }
}
