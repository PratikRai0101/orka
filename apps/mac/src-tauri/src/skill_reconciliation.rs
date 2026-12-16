use crate::{
    db::{self, Result},
    governance, indexer,
};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) const LOCAL_EDITS: &str =
    "Local skill edits preserved; resolve them before applying the shared update";

const SKILL_DECISION_VERSION: u64 = 3;

type Copy<'a> = (&'a PathBuf, Value);

fn installed_base<'a>(binding: &'a Value, shared: &Value) -> Option<&'a Value> {
    let base = &binding["base"];
    let (revision, current) = base["revision"].as_u64().zip(shared["revision"].as_u64())?;
    (revision > 0
        && revision <= current
        && base["deleted"] != true
        && base["files"]
            .as_array()
            .is_some_and(|files| !files.is_empty())
        && [
            "resourceId",
            "projectId",
            "sourceId",
            "kind",
            "source",
            "logicalPath",
        ]
        .into_iter()
        .all(|key| base[key] == shared[key]))
    .then_some(base)
}

fn hold_unsent_drafts(db: &Connection, project: &str, resource: &str) -> Result<()> {
    db.execute(
        "UPDATE drafts SET value=json_set(value,'$.automaticSharing',json('false'),'$.conflictReview',json('true'))
         WHERE project=?1 AND json_extract(value,'$.resource.resourceId')=?2
           AND json_extract(value,'$.status')='local'
           AND json_extract(value,'$.submission') IS NULL
           AND json_extract(value,'$.requestId') IS NULL",
        params![project, resource],
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

fn retire_candidates(
    db: &Connection,
    project: &str,
    resource: &str,
    keep: Option<&str>,
) -> Result<()> {
    db.execute(
        "UPDATE drafts SET value=json_set(value,'$.status','dismissed','$.dismissalReason','superseded','$.archivedAt',?1)
         WHERE project=?2 AND json_extract(value,'$.resource.resourceId')=?3
           AND json_extract(value,'$.skillReconciliation')=1 AND json_extract(value,'$.status')='local'
           AND json_extract(value,'$.submission') IS NULL AND json_extract(value,'$.requestId') IS NULL
           AND (?4 IS NULL OR id<>?4)",
        params![db::now(), project, resource, keep],
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

// Background capture can predate the shared revision that creates the hold.
// Its exact local files are already in the private snapshot. Keep independently
// submitted proposals and other local versions in their original state. A
// stale upload is archived only when the retained snapshot has its exact files.
fn archive_retained_captures(
    db: &Connection,
    project: &str,
    resource: &str,
    copies: &[Copy<'_>],
) -> Result<()> {
    let manifests = copies.iter().map(|(_, files)| files).collect::<Vec<_>>();
    db.execute(
        "UPDATE drafts SET value=json_set(value,'$.status','dismissed','$.dismissalReason','superseded','$.archivedAt',?1)
         WHERE project=?2 AND json_extract(value,'$.resource.resourceId')=?3
           AND json_extract(value,'$.status')='local' AND json_type(value,'$.paths')='array'
           AND json_extract(value,'$.submission') IS NULL AND json_extract(value,'$.requestId') IS NULL
           AND (json_extract(value,'$.lastRejectedSubmission') IS NULL OR
                (json_extract(value,'$.lastRejectedSubmission.resource.resourceId')=?3
                 AND json_extract(value,'$.lastRejectedSubmission.resource.files')=json_extract(value,'$.resource.files')))
           AND json_extract(value,'$.resource.files') IN (SELECT value FROM json_each(?4))",
        params![db::now(), project, resource, json!(manifests).to_string()],
    ).map(|_| ()).map_err(|e| e.to_string())
}

fn guard_path(path: &Path) -> String {
    path.canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn snapshot(copies: &[Copy<'_>]) -> BTreeMap<String, String> {
    copies
        .iter()
        .filter(|(_, files)| files.as_array().is_some_and(|files| !files.is_empty()))
        .map(|(path, files)| (guard_path(path), indexer::manifest_hash(files)))
        .collect()
}

fn decision(shared: &Value, guards: &BTreeMap<String, String>) -> Value {
    json!({"revision":shared["revision"],"manifest":indexer::manifest_hash(&shared["files"]),"guards":guards})
}

fn fingerprint(base: Option<&Value>, shared: &Value, guards: &BTreeMap<String, String>) -> String {
    db::digest(
        json!([base, decision(shared, guards)])
            .to_string()
            .as_bytes(),
    )
}

fn path_guards(paths: &Value, guards: &[String]) -> Result<BTreeMap<String, String>> {
    let paths = paths.as_array().ok_or("Missing skill paths")?;
    let empty = indexer::manifest_hash(&json!([]));
    if paths.len() != guards.len() {
        return Err("Missing skill guards".into());
    }
    paths
        .iter()
        .zip(guards)
        .filter(|(_, hash)| *hash != &empty)
        .map(|(path, hash)| {
            let path = Path::new(path.as_str().ok_or("Invalid skill path")?);
            Ok((guard_path(path), hash.clone()))
        })
        .collect()
}

pub(crate) fn kept(binding: &Value, shared: &Value, copies: &[Copy<'_>]) -> bool {
    !binding["keptLocalSkill"].is_null()
        && binding["keptLocalSkill"] == decision(shared, &snapshot(copies))
}

pub(crate) fn keep(
    db: &Connection,
    project: &Value,
    shared: &Value,
    mut binding: Value,
    review: &Value,
) -> Result<()> {
    let id = shared["resourceId"].as_str().ok_or("Missing resource")?;
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let hashes = review["guards"]
        .as_array()
        .ok_or("Missing review guards")?
        .iter()
        .map(|hash| {
            hash.as_str()
                .map(str::to_owned)
                .ok_or("Invalid review guard")
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let guards = path_guards(&binding["paths"], &hashes)?;
    binding["keptLocalSkill"] = decision(shared, &guards);
    binding["skillReviewFingerprint"] = Value::Null;
    binding["installationState"] = json!("kept_local");
    binding["availableRevision"] = shared["revision"].clone();
    let tx = db
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    db::upsert(&tx, "bindings", id, project_id, &binding)?;
    retire_candidates(&tx, project_id, id, None)?;
    clear_review_errors(&tx, project, shared)?;
    tx.commit().map_err(|error| error.to_string())
}

pub(crate) fn verify_candidate(db: &Connection, project: &Value, draft: &Value) -> Result<()> {
    if draft["skillReconciliation"] != true || !draft["submission"].is_null() {
        return Ok(());
    }
    let changed = "Local or shared files changed; review the update again";
    if draft["status"] != "local" {
        return Err(changed.into());
    }
    let id = draft["resource"]["resourceId"].as_str().ok_or(changed)?;
    let shared = governance::resource(db, id)?;
    if draft["baseRevision"] != shared["revision"] {
        return Err(changed.into());
    }
    let source = crate::sources::for_resource(project, &shared).ok_or(changed)?;
    crate::sources::validate(&source)?;
    let root = Path::new(source["path"].as_str().ok_or(changed)?);
    let binding = indexer::binding(db, id)?;
    let live = crate::sync::live_hash(&binding, "skill", root)?;
    let guards = path_guards(&binding["paths"], &live)?;
    if draft["skillReviewFingerprint"]
        != fingerprint(installed_base(&binding, &shared), &shared, &guards)
    {
        return Err(changed.into());
    }
    Ok(())
}

pub(crate) fn clear_review_errors(db: &Connection, project: &Value, shared: &Value) -> Result<()> {
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let skill = shared["logicalPath"].as_str().ok_or("Missing skill path")?;
    let scan_id = project["sourceId"]
        .as_str()
        .map(|source| format!("{project_id}:{source}"))
        .unwrap_or_else(|| project_id.into());
    db.execute(
        "DELETE FROM errors WHERE (source=?1 OR source=?2) AND error IN (?3,?4)",
        params![
            shared["resourceId"].as_str(),
            format!("{scan_id}:scan:skills/{skill}"),
            LOCAL_EDITS,
            indexer::SKILL_MIRROR_REVIEW,
        ],
    )
    .map(|_| ())
    .map_err(|error| error.to_string())
}

fn own_published_version(db: &Connection, project: &str, shared: &Value) -> Result<bool> {
    let user = db::get(db, "user")?;
    if !user.is_string() || shared["updatedBy"] != user || shared["deleted"] == true {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM drafts WHERE project=?1
           AND json_extract(value,'$.status') IN ('published','approved')
           AND json_extract(value,'$.submission.resource.resourceId')=?2
           AND json_extract(value,'$.submission.resource.files')=json(?3))",
        params![
            project,
            shared["resourceId"].as_str(),
            shared["files"].to_string()
        ],
        |row| row.get(0),
    )
    .map_err(|error| error.to_string())
}

/// Once read access is revoked, the private archive owns only divergent local
/// work. Drop the accepted/base snapshots and candidates derived from them.
pub(crate) fn detach_retained(db: &Connection, project: &str, resource: &str) -> Result<()> {
    for mut record in db::rows(db, "SELECT value FROM drafts WHERE project=? AND json_extract(value,'$.resource.resourceId')=? AND json_extract(value,'$.status')='retained' AND json_type(value,'$.sharedFiles')='array'", &[&project,&resource])? {
        let id = record["id"].as_str().ok_or("Missing retained skill ID")?.to_owned();
        let mut mirrors = record["mirrors"].as_array().cloned().unwrap_or_default();
        // Without operating-system metadata, which those revisions and the
        // mirrors an older app recorded may hold.
        let (base, shared) = (crate::packages::skill_files(&record["baseFiles"]), crate::packages::skill_files(&record["sharedFiles"]));
        mirrors.retain(|m| { let files = crate::packages::skill_files(&m["files"]); files != base && files != shared && files.as_array().is_some_and(|files| !files.is_empty()) });
        if let Some(first) = mirrors.first() {
            record["resource"]["files"] = first["files"].clone();
            record["mirrors"] = json!(mirrors);
            let fields = record.as_object_mut().ok_or("Invalid retained skill")?;
            for key in ["baseFiles","sharedFiles","candidateFiles"] {fields.remove(key);}
            db::upsert(db,"drafts",&id,project,&record)?;
        } else {
            db.execute("DELETE FROM drafts WHERE id=? AND project=?", params![id,project]).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// The background scanner normally chooses a single edited mirror for publication.
/// A new shared revision or two independently edited mirrors require reconciliation
/// first, even on a project that normally publishes skills automatically.
pub(crate) fn defer_scan(
    db: &Connection,
    project: &Value,
    id: &str,
    name: &str,
    binding: &mut Value,
    copies: &[Copy<'_>],
) -> Result<bool> {
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let shared = db::rows(
        db,
        "SELECT value FROM resources WHERE id=? AND project=?",
        &[&id, &project_id],
    )?
    .into_iter()
    .next();
    let mirrors_differ = copies.windows(2).any(|pair| pair[0].1 != pair[1].1);
    if let Some(shared) = shared {
        if kept(binding, &shared, copies) {
            return Ok(true);
        }
        let base = &binding["base"];
        let installed = installed_base(binding, &shared);
        let base_is_current = base["revision"] == shared["revision"]
            && (installed.is_some_and(|base| base["files"] == shared["files"])
                || (base["resourceId"] == shared["resourceId"]
                    && base["deleted"] == true
                    && shared["deleted"] == true));
        if !base_is_current {
            if shared["deleted"] == true
                && installed.is_some_and(|base| {
                    let installed_files = crate::packages::skill_files(&base["files"]);
                    copies
                        .iter()
                        .filter(|(_, files)| *files != installed_files)
                        .count()
                        <= 1
                })
            {
                return Ok(false);
            }
            if binding["keptLocalSkill"].is_null()
                && copies.len() == 1
                && own_published_version(db, project_id, &shared)?
            {
                return Ok(false);
            }
            hold_unsent_drafts(db, project_id, id)?;
            return Ok(true);
        }
        // A copy never holds the metadata a shared revision may.
        let shared_files = crate::packages::skill_files(&shared["files"]);
        let local_differs = copies.iter().any(|(_, files)| *files != shared_files);
        if (mirrors_differ && copies.iter().all(|(_, files)| *files != shared_files))
            || (!binding["keptLocalSkill"].is_null() && local_differs)
        {
            if reconcile(db, project, &shared, binding, copies)? == Outcome::Review {
                return Err(LOCAL_EDITS.into());
            }
            return Ok(true);
        }
        if !binding["skillReviewFingerprint"].is_null() || !binding["keptLocalSkill"].is_null() {
            let tx = db
                .unchecked_transaction()
                .map_err(|error| error.to_string())?;
            retire_candidates(&tx, project_id, id, None)?;
            binding["skillReviewFingerprint"] = Value::Null;
            binding["keptLocalSkill"] = Value::Null;
            if !local_differs {
                binding["installationState"] = json!("current");
            }
            db::upsert(&tx, "bindings", id, project_id, binding)?;
            tx.commit().map_err(|error| error.to_string())?;
        }
    } else if mirrors_differ {
        let fingerprint = db::digest(json!(snapshot(copies)).to_string().as_bytes());
        if binding["skillReviewFingerprint"] != fingerprint {
            let tx = db
                .unchecked_transaction()
                .map_err(|error| error.to_string())?;
            for (path, files) in copies {
                let resource = json!({"resourceId":id,"kind":"skill","source":"shared","logicalPath":name,"title":name,"files":files,"deleted":false});
                governance::capture(&tx, project, &resource, &json!([path]))?;
            }
            hold_unsent_drafts(&tx, project_id, id)?;
            binding["skillReviewFingerprint"] = json!(fingerprint);
            db::upsert(&tx, "bindings", id, project_id, binding)?;
            tx.commit().map_err(|error| error.to_string())?;
        }
        return Err(indexer::SKILL_MIRROR_REVIEW.into());
    }
    Ok(false)
}

#[derive(PartialEq)]
pub(crate) enum Outcome {
    Install,
    Queued,
    Retained,
    Review,
}

fn held_evidence(has_candidate: bool) -> Value {
    if has_candidate {
        json!({"score":1,"reason":"unverified_combination"})
    } else {
        json!({"score":0,"reason":"conflicting_versions"})
    }
}

/// Reconciliation preserves active files until an accepted version contains every local edit.
pub(crate) fn reconcile(
    db: &Connection,
    project: &Value,
    shared: &Value,
    binding: &mut Value,
    copies: &[Copy<'_>],
) -> Result<Outcome> {
    let id = shared["resourceId"].as_str().ok_or("Missing resource")?;
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let base = installed_base(binding, shared);
    let fingerprint = fingerprint(base, shared, &snapshot(copies));
    if binding["installationState"] == "queued" {
        let queued: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM outbox o JOIN drafts d ON d.id=json_extract(o.value,'$.skillImport')
              WHERE o.project=?1 AND d.project=o.project AND o.error IS NULL
              AND (json_extract(o.value,'$.automaticSkillMerge')=1 OR json_extract(d.value,'$.automaticMergeRequestId')=o.id)
              AND json_extract(d.value,'$.skillReviewFingerprint')=?2)",
            params![project_id, &fingerprint], |row| row.get(0),
        ).map_err(|error| error.to_string())?;
        if queued {
            return Ok(Outcome::Queued);
        }
    }
    // The copies never hold the operating-system metadata that the shared
    // and installed revisions may, so these are merged without it.
    let shared_files = crate::packages::skill_files(&shared["files"]);
    let can_retain = project["governed"] == true
        && project["sharing"]["skill"] == true
        && shared["access"]["mode"] == "publish"
        && shared["deleted"] != true
        && base.is_some()
        && binding["keptLocalSkill"].is_null();
    let retained_draft_id = || {
        let key = json!(["retained_skill", project_id, id, fingerprint]).to_string();
        uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, key.as_bytes()).to_string()
    };
    if binding["skillReviewFingerprint"] == fingerprint {
        if binding["skillDecisionVersion"] == SKILL_DECISION_VERSION {
            if binding["installationState"] == "retained" && can_retain {
                archive_retained_captures(db, project_id, id, copies)?;
                if binding["heldSkillEvidence"].is_null() {
                    if let Some(record) = db::rows(
                        db,
                        "SELECT value FROM drafts WHERE id=? AND project=?
                           AND json_extract(value,'$.status')='retained'
                           AND json_type(value,'$.sharedFiles')='array'",
                        &[&retained_draft_id(), &project_id],
                    )?
                    .first()
                    {
                        binding["heldSkillEvidence"] =
                            held_evidence(record["candidateFiles"].is_array());
                        db::upsert(db, "bindings", id, project_id, binding)?;
                    }
                }
                return Ok(Outcome::Retained);
            }
            if binding["installationState"] != "retained"
                && binding["skillRetentionEligible"] == can_retain
            {
                return Ok(Outcome::Review);
            }
        }
        // A new policy may reconsider a private preview, but a definitive
        // rejection of the same inputs still belongs to the owner.
        let rejected: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM drafts WHERE project=?1
               AND json_extract(value,'$.resource.resourceId')=?2
               AND json_extract(value,'$.skillReviewFingerprint')=?3
               AND json_extract(value,'$.lastRejectedSubmission') IS NOT NULL)",
                params![project_id, id, &fingerprint],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if rejected {
            return Ok(Outcome::Review);
        }
    }
    let safe = base
        .filter(|base| {
            shared["deleted"] != true
                && (base["revision"] != shared["revision"] || base["files"] == shared["files"])
                && base["contextSources"] == shared["contextSources"]
                && base["title"] == shared["title"]
        })
        .and_then(|base| {
            crate::skill_decision::candidate(
                &crate::packages::skill_files(&base["files"]),
                &shared_files,
                copies.iter().map(|(_, files)| files),
            )
        });
    let automatic = safe.is_some() && binding["keptLocalSkill"].is_null();

    let candidate = safe.or_else(|| {
        base.and_then(|base| {
            if shared["deleted"] == true {
                return None;
            }
            let base_files = crate::packages::skill_files(&base["files"]);
            copies
                .iter()
                .filter(|(_, files)| files.as_array().is_some_and(|f| !f.is_empty()))
                .try_fold(shared_files.clone(), |candidate, (_, files)| {
                    merge_manifest(&base_files, &candidate, files)
                })
        })
    });
    if candidate.as_ref() == Some(&shared_files) {
        retire_candidates(db, project_id, id, None)?;
        return Ok(Outcome::Install);
    }

    let tx = db
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    hold_unsent_drafts(&tx, project_id, id)?;
    let base_files = base.map(|b| b["files"].clone());
    binding["skillRetentionEligible"] = json!(can_retain);
    if can_retain && !automatic {
        // Reuse the local draft store for an immutable record of the exact
        // inputs (and any clean text candidate). The private record is never
        // eligible for sync or installation.
        let draft_id = retained_draft_id();
        let mut resource = shared.clone();
        if let Some(files) = &candidate {
            resource["files"] = files.clone();
        }
        let record = json!({
            "id":draft_id, "projectId":project_id, "status":"retained", "createdAt":db::now(),
            "baseRevision":shared["revision"], "resource":resource, "candidateFiles":candidate,
            "baseFiles":base_files, "sharedFiles":shared["files"],
            "mirrors":copies.iter().map(|(path, files)| json!({"path":path,"files":files})).collect::<Vec<_>>(),
        });
        tx.execute(
            "INSERT OR IGNORE INTO drafts VALUES(?1,?2,?3)",
            params![draft_id, project_id, record.to_string()],
        )
        .map_err(|e| e.to_string())?;
        retire_candidates(&tx, project_id, id, None)?;
        archive_retained_captures(&tx, project_id, id, copies)?;
        binding["installationState"] = json!("retained");
        binding["availableRevision"] = shared["revision"].clone();
        binding["heldSkillEvidence"] = held_evidence(candidate.is_some());
        binding["skillReviewFingerprint"] = json!(fingerprint);
        binding["skillDecisionVersion"] = json!(SKILL_DECISION_VERSION);
        clear_review_errors(&tx, project, shared)?;
        db::upsert(&tx, "bindings", id, project_id, binding)?;
        tx.commit().map_err(|e| e.to_string())?;
        return Ok(Outcome::Retained);
    }
    let retained = if let Some(files) = candidate {
        let existing: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM drafts WHERE project=?1
                 AND json_extract(value,'$.resource.resourceId')=?2
                 AND json_extract(value,'$.resource.files')=json(?3)
                 AND coalesce(json_extract(value,'$.skillReconciliation'),0)=0)",
                params![project_id, id, files.to_string()],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        let mut draft = shared.clone();
        draft["files"] = files;
        let paths = copies.iter().map(|(path, _)| *path).collect::<Vec<_>>();
        let draft_id = governance::capture(&tx, project, &draft, &json!(paths))?;
        // Keep a captured candidate private until the pull verifies its guards,
        // or a person explicitly submits it for review.
        tx.execute(
            "UPDATE drafts SET value=json_set(value,'$.baseRevision',?1,'$.automaticSharing',json('false'),'$.conflictReview',json('true'),'$.skillReconciliation',json('true'),'$.skillReviewFingerprint',?5,'$.automaticMergeCandidate',json(?6))
             WHERE id=?2 AND project=?3 AND json_extract(value,'$.status')='local'
               AND json_extract(value,'$.submission') IS NULL AND json_extract(value,'$.requestId') IS NULL AND NOT ?4",
            params![
                shared["revision"].as_i64().ok_or("Invalid shared revision")?,
                &draft_id,
                project_id,
                existing,
                &fingerprint,
                if automatic { "true" } else { "false" }
            ],
        )
        .map_err(|error| error.to_string())?;
        Some(draft_id)
    } else {
        None
    };
    retire_candidates(&tx, project_id, id, retained.as_deref())?;
    binding["installationState"] = json!("locally_modified");
    binding["availableRevision"] = shared["revision"].clone();
    binding["skillReviewFingerprint"] = json!(fingerprint);
    binding["skillDecisionVersion"] = json!(SKILL_DECISION_VERSION);
    binding["keptLocalSkill"] = Value::Null;
    db::upsert(&tx, "bindings", id, project_id, binding)?;
    tx.commit().map_err(|error| error.to_string())?;
    Ok(Outcome::Review)
}

/// Freeze verified candidates only after a successful pull refreshed permissions and revisions.
/// The ordinary outbox then owns retries and the accepted receipt owns installation.
pub(crate) fn queue_verified(db: &Connection, project: &Value) -> Result<()> {
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    if project["governed"] != true
        || project["captureOnly"] == true
        || project["deferAutomaticSharing"] == true
        || project["sharing"]["skill"] != true
    {
        return Ok(());
    }
    let ids = db::rows(db, "SELECT json_quote(id) FROM drafts WHERE project=?
        AND json_extract(value,'$.automaticMergeCandidate')=1 AND json_extract(value,'$.status')='local'
        AND json_extract(value,'$.submission') IS NULL AND json_extract(value,'$.requestId') IS NULL", &[&project_id])?;
    for id in ids {
        let draft_id = id.as_str().ok_or("Missing merge draft")?;
        let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        let Some(draft) = db::rows(
            &tx,
            "SELECT value FROM drafts WHERE id=? AND project=?",
            &[&draft_id, &project_id],
        )?
        .into_iter()
        .next() else {
            continue;
        };
        let resource_id = draft["resource"]["resourceId"]
            .as_str()
            .ok_or("Missing skill")?;
        let Some(current) = db::rows(
            &tx,
            "SELECT value FROM resources WHERE id=? AND project=?",
            &[&resource_id, &project_id],
        )?
        .into_iter()
        .next() else {
            continue;
        };
        let mut binding = indexer::binding(&tx, resource_id)?;
        let active_project = governance::project(&tx, project_id)?;
        let Some(source) = crate::sources::for_resource(&active_project, &current) else {
            continue;
        };
        if active_project["sharing"]["skill"] != true
            || active_project["governed"] != true
            || draft["status"] != "local"
            || !draft["submission"].is_null()
            || !draft["requestId"].is_null()
            || draft["automaticMergeCandidate"] != true
            || draft["skillReconciliation"] != true
            || [
                "kind",
                "sourceId",
                "source",
                "logicalPath",
                "title",
                "contextSources",
            ]
            .into_iter()
            .any(|field| draft["resource"][field] != current[field])
            || current["access"]["mode"] != "publish"
            || current["projectId"] != project["id"]
            || current["deleted"] == true
            || source["firstSyncWaiting"] == true
            || binding["skillReviewFingerprint"] != draft["skillReviewFingerprint"]
            || !binding["keptLocalSkill"].is_null()
            || governance::latest_draft(&tx, project_id, resource_id)?
                .is_none_or(|latest| latest["id"] != id)
            || crate::attention::blocked(&tx, project_id, resource_id, &binding)?
            || crate::context_sharing::require_active_source(&active_project, &draft).is_err()
            || verify_candidate(&tx, &active_project, &draft).is_err()
        {
            continue;
        }
        let result = crate::context_sharing::queue_in(&tx, &active_project, draft_id, true)?;
        if result["status"] != "queued" {
            continue;
        }
        binding["installationState"] = json!("queued");
        binding["skillReviewFingerprint"] = Value::Null;
        db::upsert(&tx, "bindings", resource_id, project_id, &binding)?;
        clear_review_errors(&tx, &source, &current)?;
        tx.commit().map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// The server looks up an existing receipt before checking the exact base. Its
/// stale-base refusal is definitive; a lost response is not. Keep the rejected
/// request in the draft and let the next pull evaluate the new shared head.
pub(crate) fn release_stale(db: &Connection, queued: &Value, error: &str) -> Result<bool> {
    if error != crate::sync::EXACT_REVISION_CONFLICT
        || queued["path"] != crate::global_skills::IMPORT_PATH
        || queued["value"]["resource"]["kind"] != "skill"
        || (queued["value"]["reviewRequired"] == true
            && !crate::context_sharing::automatic_skill_request(db, queued)?)
    {
        return Ok(false);
    }
    let project = queued["project"].as_str().ok_or("Missing project")?;
    let id = queued["id"].as_str().ok_or("Missing request")?;
    let Some(draft) = queued["value"]["skillImport"].as_str() else {
        return Ok(false);
    };
    let resource = queued["value"]["resource"]["resourceId"]
        .as_str()
        .ok_or("Missing skill")?;
    let submission = crate::context_sharing::wire_change(queued)?;
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
        .map_err(|error| error.to_string())?;
    let updated = tx
        .execute(
            "UPDATE drafts SET value=json_remove(json_set(value,
             '$.lastRejectedSubmission',json_extract(value,'$.submission'),
             '$.automaticMergeCandidate',json('false'),'$.automaticSharing',json('false'),
             '$.conflictReview',json('true')), '$.requestId','$.submission','$.automaticMergeRequestId')
         WHERE id=?1 AND project=?2 AND json_extract(value,'$.requestId')=?3
           AND json_extract(value,'$.submission')=json(?4)
           AND EXISTS(SELECT 1 FROM outbox WHERE id=?3 AND project=?2 AND value=?5)",
            params![
                draft,
                project,
                id,
                submission.to_string(),
                queued["value"].to_string()
            ],
        )
        .map_err(|error| error.to_string())?;
    if updated != 1 {
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM outbox WHERE id=? AND project=?",
        params![id, project],
    )
    .map_err(|error| error.to_string())?;
    tx.execute("UPDATE bindings SET value=json_set(value,'$.installationState','locally_modified',
        '$.skillReviewFingerprint',(SELECT json_extract(value,'$.skillReviewFingerprint') FROM drafts WHERE id=?1))
        WHERE id=?2 AND project=?3 AND json_extract(value,'$.installationState')='queued'",
        params![draft, resource, project]).map_err(|error| error.to_string())?;
    tx.commit().map_err(|error| error.to_string())?;
    Ok(true)
}

fn file_map(files: &Value) -> Option<BTreeMap<&str, &Value>> {
    let files = files.as_array()?;
    let map: BTreeMap<_, _> = files
        .iter()
        .map(|file| Some((file["path"].as_str()?, file)))
        .collect::<Option<_>>()?;
    (map.len() == files.len()).then_some(map)
}

fn merge_manifest(base: &Value, shared: &Value, local: &Value) -> Option<Value> {
    let base = file_map(base)?;
    let shared = file_map(shared)?;
    let local = file_map(local)?;
    let paths = base
        .keys()
        .chain(shared.keys())
        .chain(local.keys())
        .collect::<BTreeSet<_>>();
    let mut merged = Vec::new();
    for path in paths {
        let base = base.get(path).copied();
        let shared = shared.get(path).copied();
        let local = local.get(path).copied();
        let selected = if local == base || local == shared {
            shared.cloned()
        } else if shared == base {
            local.cloned()
        } else {
            Some(merge_file(base?, shared?, local?)?)
        };
        merged.extend(selected);
    }
    let size: u64 = merged
        .iter()
        .try_fold(0_u64, |size, file| size.checked_add(file["size"].as_u64()?))?;
    (merged.len() <= 200
        && size <= 4_000_000
        && merged.iter().any(|file| file["path"] == "SKILL.md"))
    .then(|| json!(merged))
}

fn merge_file(base: &Value, shared: &Value, local: &Value) -> Option<Value> {
    let executable = if local["executable"] == base["executable"] {
        &shared["executable"]
    } else {
        &local["executable"]
    };
    let mut file = if local["hash"] == base["hash"] || shared["hash"] == local["hash"] {
        shared.clone()
    } else if shared["hash"] == base["hash"] {
        local.clone()
    } else {
        let text = merge_text(
            local["hash"].as_str()?,
            base["hash"].as_str()?,
            shared["hash"].as_str()?,
        )?;
        let mut file = shared.clone();
        file["hash"] = json!(db::blob(&text).ok()?);
        file["size"] = json!(text.len());
        file
    };
    file["executable"] = executable.clone();
    Some(file)
}

fn merge_text(local: &str, base: &str, shared: &str) -> Option<Vec<u8>> {
    let temp = tempfile::tempdir().ok()?;
    let mut paths = Vec::new();
    for (name, hash) in [("local", local), ("base", base), ("shared", shared)] {
        let bytes = db::blob_read(hash).ok()?;
        if bytes.len() > 1_000_000 || bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
            return None;
        }
        let path = temp.path().join(name);
        fs::write(&path, bytes).ok()?;
        paths.push(path);
    }
    let developer = Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .env_clear()
        .output()
        .ok();
    let git = developer
        .as_ref()
        .filter(|selection| selection.status.success())
        .and_then(|selection| std::str::from_utf8(&selection.stdout).ok())
        .map(|developer| Path::new(developer.trim()).join("usr/bin/git"))
        .filter(|git| git.is_absolute() && git.is_file());
    let output = if let Some(git) = git {
        Command::new(git)
            .args(["merge-file", "-p", "--"])
            .env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(&paths)
            .current_dir(temp.path())
            .output()
            .ok()?
    } else {
        Command::new("/usr/bin/diff3")
            .args(["-m", "-E"])
            .args(&paths)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .output()
            .ok()?
    };
    (output.status.success() && output.stdout.len() <= 1_000_000).then_some(output.stdout)
}
