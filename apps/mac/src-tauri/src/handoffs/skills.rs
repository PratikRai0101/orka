use super::{clamp_title, slugify, Redactor, PAYLOAD_LIMIT};
use crate::{
    db::{self, Result},
    indexer, packages, projects,
    session_redaction::SessionRedactor,
    sources,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

const MAX_SKILLS: usize = 50;
const MAX_FILES: usize = 200;
const MAX_FILE_BYTES: usize = 1_000_000;
const SKILL_GUIDE: &str = "SKILL.md";
pub(super) const REVIEW_CHANGED: &str =
    "The session or a selected memory or skill changed. Reopen the handoff to review it again.";
const TOO_LARGE: &str =
    "The selected skills are too large to send. Choose fewer skills and try again. Nothing was shared.";

pub(super) type Selection = BTreeMap<String, String>;

pub(super) fn selection(input: &Value) -> Result<Selection> {
    if input.is_null() {
        return Ok(Selection::new());
    }
    let selected: Selection =
        serde_json::from_value(input.clone()).map_err(|_| "Invalid skill selection")?;
    if selected.len() > MAX_SKILLS {
        return Err(format!("Choose up to {MAX_SKILLS} skills per handoff."));
    }
    Ok(selected)
}

struct Skill {
    id: String,
    source_id: Option<String>,
    title: String,
    slug: String,
    scope: &'static str,
    files: Vec<Value>,
    local_copies: Vec<PathBuf>,
}

impl Skill {
    fn from_resource(
        resource: &Value,
        local_copies: Vec<PathBuf>,
        blobs: &db::BlobStore,
    ) -> Option<Self> {
        if resource["deleted"] == true || resource["access"]["mode"] == "hidden" {
            return None;
        }
        let id = resource["resourceId"].as_str()?.to_owned();
        let name = resource["logicalPath"].as_str()?.rsplit('/').next()?;
        let title = resource["title"]
            .as_str()
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(name)
            .to_owned();
        let mut slug = slugify(&SessionRedactor::text(name), "skill");
        let scrubbed = SessionRedactor::text(&slug);
        if scrubbed != slug {
            slug = slugify(&scrubbed, "skill");
        }
        // Operating-system metadata is no part of a skill, so no handoff sends it.
        let files = packages::skill_files(&resource["files"]);
        let files = files.as_array()?;
        if files.len() > MAX_FILES || !valid_files(files) || !blobs.all_present(files) {
            return None;
        }
        let guide = files.iter().find(|file| file["path"] == SKILL_GUIDE)?;
        let guide = db::blob_read(guide["hash"].as_str()?).ok()?;
        if text(&guide)?.trim().is_empty() {
            return None;
        }
        Some(Self {
            id,
            source_id: resource["sourceId"].as_str().map(str::to_owned),
            title,
            slug,
            scope: if local_copies.is_empty() {
                "shared"
            } else {
                "local"
            },
            files: files.clone(),
            local_copies,
        })
    }

    fn version(&self) -> String {
        // Bind paths, hashes and presentation fields to the version shown during review.
        db::digest(
            json!([self.files, self.title, self.slug, self.scope])
                .to_string()
                .as_bytes(),
        )
    }
}

fn valid_files(files: &[Value]) -> bool {
    let mut paths = HashSet::new();
    for file in files {
        let Some(path) = file["path"].as_str() else {
            return false;
        };
        // Leave room for the generated skills/<slug>/ prefix and collision suffix.
        if packages::safe_relative(path).is_err()
            || packages::is_env_path(path)
            || SessionRedactor::text(path) != path
            || path.encode_utf16().count() > 1024 - "skills/".len() - 80 - "-50/".len()
            || path.contains([':', '<', '>', '"', '|', '?', '*'])
            || !path.split('/').all(portable_component)
            || file["size"]
                .as_u64()
                .is_none_or(|size| size > MAX_FILE_BYTES as u64)
            || !file["hash"].is_string()
            || !paths.insert(portable_path_key(path))
        {
            return false;
        }
    }
    paths.iter().all(|path| {
        Path::new(path)
            .ancestors()
            .skip(1)
            .all(|parent| !parent.to_str().is_some_and(|parent| paths.contains(parent)))
    })
}

// The receiving archive validator compares canonically equivalent paths using
// Unicode case folding (including expansions such as ß to ss).
#[cfg(target_os = "macos")]
fn portable_path_key(path: &str) -> String {
    use objc2_foundation::{NSLocale, NSString, NSStringCompareOptions};

    if path.is_ascii() {
        return path.to_ascii_lowercase();
    }
    let locale = NSLocale::localeWithLocaleIdentifier(&NSString::from_str("en_US_POSIX"));
    NSString::from_str(path)
        .decomposedStringWithCanonicalMapping()
        .stringByFoldingWithOptions_locale(
            NSStringCompareOptions::CaseInsensitiveSearch,
            Some(&locale),
        )
        .precomposedStringWithCanonicalMapping()
        .to_string()
}

#[cfg(not(target_os = "macos"))]
fn portable_path_key(path: &str) -> String {
    path.to_lowercase()
}

fn portable_component(part: &str) -> bool {
    if part.is_empty() || matches!(part, "." | "..") || part.ends_with([' ', '.']) {
        return false;
    }
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|suffix| suffix.chars().count() == 1 && "123456789¹²³".contains(suffix))
}

fn local_copies(views: &[Value], entry: &Value) -> Option<Vec<PathBuf>> {
    let view = views
        .iter()
        .find(|view| sources::matches(view, &entry["resource"]) && view["path"] == entry["path"])?;
    let root = Path::new(view["path"].as_str()?);
    let copies: Vec<_> = entry["paths"]
        .as_array()?
        .iter()
        .filter_map(|path| path.as_str().map(PathBuf::from))
        .collect();
    (!copies.is_empty()
        && copies
            .iter()
            .all(|copy| packages::check_existing_directory(root, copy).is_ok()))
    .then_some(copies)
}

fn text(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?;
    text.chars()
        .all(|ch| !ch.is_control() || matches!(ch, '\t' | '\n' | '\r'))
        .then_some(text)
}

fn cached_local_skills(db: &Connection, project: &str) -> Result<Vec<Value>> {
    db::rows(
        db,
        "SELECT value FROM local_resources WHERE project=? AND json_extract(value,'$.resource.kind')='skill' ORDER BY id",
        &[&project],
    )
}

fn project_skills(
    db: &Connection,
    project: &Value,
    local: Vec<Value>,
    selected: Option<&Selection>,
) -> Result<Vec<Skill>> {
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let views = sources::views(project);
    let blobs = db::BlobStore::current()?;
    let shared = db::rows(
        db,
        "SELECT value FROM resources WHERE project=? AND json_extract(value,'$.kind')='skill' ORDER BY id",
        &[&project_id],
    )?;
    let by_id: BTreeMap<_, _> = shared
        .iter()
        .filter_map(|resource| Some((resource["resourceId"].as_str()?, resource)))
        .collect();
    let reviewed = |skill: &Skill| {
        selected.is_none_or(|selected| {
            selected
                .get(&skill.id)
                .is_some_and(|version| *version == skill.version())
        })
    };
    let mut seen = HashSet::new();
    let mut skills = Vec::new();
    for entry in local {
        let resource = &entry["resource"];
        let Some(id) = resource["resourceId"].as_str() else {
            continue;
        };
        if let Some(known) = by_id.get(id) {
            if known["access"]["mode"] == "hidden" || known["deleted"] == true {
                continue;
            }
            // A local copy never holds the shared revision's operating-system metadata.
            if crate::packages::skill_files(&known["files"]) == resource["files"] {
                continue;
            }
        }
        let Some(copies) = local_copies(&views, &entry) else {
            continue;
        };
        if let Some(skill) = Skill::from_resource(resource, copies, &blobs).filter(reviewed) {
            seen.insert(skill.id.clone());
            skills.push(skill);
        }
    }
    for resource in shared {
        if resource["resourceId"]
            .as_str()
            .is_some_and(|id| seen.contains(id))
        {
            continue;
        }
        if let Some(skill) = Skill::from_resource(&resource, Vec::new(), &blobs).filter(reviewed) {
            skills.push(skill);
        }
    }
    skills.sort_by(|a, b| (&a.title, &a.id).cmp(&(&b.title, &b.id)));
    Ok(skills)
}

fn source_display_name(source: &Value) -> Option<&str> {
    source["repository"]["fullName"]
        .as_str()
        .or_else(|| source["name"].as_str())
        .or_else(|| source["path"].as_str())
}

fn source_label<'a>(project: &'a Value, source_id: Option<&str>) -> Option<&'a str> {
    let source_id = source_id?;
    let sources = project["sources"].as_array()?;
    let source = sources
        .iter()
        .find(|source| source["id"].as_str() == Some(source_id))?;
    let label = source_display_name(source)?;
    if sources.iter().any(|other| {
        other["id"].as_str() != Some(source_id) && source_display_name(other) == Some(label)
    }) {
        return source["path"].as_str().or(Some(label));
    }
    Some(label)
}

pub(super) fn candidates(db: &Connection, project: &Value) -> Result<Vec<Value>> {
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let local = match projects::try_lock_scope(Some(project_id))? {
        Some(_lock) => indexer::discover_handoff_skills(db, project)?,
        None => cached_local_skills(db, project_id)?,
    };
    let skills: Vec<_> = project_skills(db, project, local, None)?
        .into_iter()
        .map(|skill| (clamp_title(&SessionRedactor::text(&skill.title)), skill))
        .collect();
    let mut title_counts = BTreeMap::new();
    for (title, _) in &skills {
        *title_counts.entry(title.as_str()).or_insert(0) += 1;
    }
    Ok(skills
        .iter()
        .map(|(title, skill)| {
            let mut candidate = json!({
                "id": skill.id,
                "version": skill.version(),
                "title": title,
                "scope": skill.scope,
            });
            if title_counts[title.as_str()] > 1 {
                if let Some(label) = source_label(project, skill.source_id.as_deref()) {
                    candidate["sourceLabel"] = json!(clamp_title(&SessionRedactor::text(label)));
                }
            }
            candidate
        })
        .collect())
}

pub(super) fn prepare(
    db: &Connection,
    project: &Value,
    selected: &Selection,
    redactor: &mut Redactor,
) -> Result<Vec<Value>> {
    if selected.is_empty() {
        return Ok(Vec::new());
    }
    let mut skills = Vec::new();
    let mut bytes = 0;
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let local = cached_local_skills(db, project_id)?;
    // A stale local edit can share an ID with the reviewed shared version.
    // Resolve the review by version before a local candidate can shadow it.
    let reviewed = project_skills(db, project, local, Some(selected))?;
    if reviewed.len() != selected.len() {
        return Err(REVIEW_CHANGED.into());
    }
    for skill in reviewed {
        if skill
            .local_copies
            .iter()
            .any(|copy| !packages::directory(copy).is_ok_and(|files| files == skill.files))
        {
            return Err(REVIEW_CHANGED.into());
        }
        let mut files = Vec::new();
        for file in skill.files {
            let path = file["path"].as_str().ok_or(REVIEW_CHANGED)?;
            let hash = file["hash"].as_str().ok_or(REVIEW_CHANGED)?;
            let raw = db::blob_read(hash).map_err(|_| REVIEW_CHANGED)?;
            let Some(content) = text(&raw) else { continue };
            let content = redactor.text(content);
            bytes += content.len();
            if content.len() > MAX_FILE_BYTES || bytes > PAYLOAD_LIMIT {
                return Err(TOO_LARGE.into());
            }
            files.push(json!({"path": path, "content": content}));
        }
        skills.push(json!({
            "slug": skill.slug,
            "title": clamp_title(&redactor.text(&skill.title)),
            "files": files,
        }));
    }
    Ok(skills)
}
