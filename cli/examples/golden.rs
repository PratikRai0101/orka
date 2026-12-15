//! Writes the golden fixtures in `tests/fixtures` from copies of the desktop
//! app's own code in `apps/mac/src-tauri/src`, as it is at 40be9eb. Functions are
//! copied as they are, named after their originals; SQLite reads become the
//! same filter and order over a list, and blob reads a map lookup. The tests
//! compare thencee with these files. The copies don't follow the app:
//! `cli/mirror.lock` fails the repository check when an original changes, and
//! then these copies and thencee's are updated together and this is run again:
//!
//!     cargo run --example golden -- tests/fixtures && bun fmt tests/fixtures

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;

// db::digest
fn digest(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

// packages::safe_relative (Unix branch)
pub fn safe_relative(raw: &str) -> Result<PathBuf> {
    let p = Path::new(raw);
    if raw.is_empty()
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
        || p.is_absolute()
        || p.components().any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("Unsafe relative path".into());
    }
    Ok(p.into())
}

// governance::protected
pub fn protected(resource: &Value) -> bool {
    resource["kind"] == "skill"
        || (resource["kind"] == "memory"
            && resource["logicalPath"]
                .as_str()
                .is_some_and(|p| p.starts_with("instructions/")))
}

// sources::matches
pub fn matches(project: &Value, resource: &Value) -> bool {
    project["sourceId"] == resource["sourceId"]
}

// indexer::resource_id
pub fn indexer_resource_id(project: &str, kind: &str, path: &str) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("orka:{project}:{kind}:{path}").as_bytes(),
    )
    .to_string()
}

// sources::resource_id
pub fn resource_id(project: &Value, kind: &str, path: &str) -> Result<String> {
    let id = project["id"].as_str().ok_or("Missing project")?;
    let namespace = project["sourceId"]
        .as_str()
        .filter(|source| *source != id)
        .map(|source| format!("{id}:{source}"))
        .unwrap_or(id.into());
    Ok(indexer_resource_id(&namespace, kind, path))
}

// memory_context::discoverable
pub fn discoverable(path: &Path) -> bool {
    !path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some(
                ".git"
                    | ".orka"
                    | ".runtime"
                    | ".tmp"
                    | "node_modules"
                    | "target"
                    | "dist"
                    | "artifacts"
                    | "coverage"
                    | "backups"
                    | "vendor"
            )
        )
    })
}

// memory_context::summary_thread
pub fn summary_thread(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.strip_prefix("thread_id: "))
        .and_then(|id| uuid::Uuid::parse_str(id.trim()).ok())
        .map(|id| id.to_string())
}

// memory_context::summary_references
pub fn summary_references(text: &str) -> BTreeSet<String> {
    text.split("rollout_summaries/")
        .skip(1)
        .filter_map(|part| part.split_once(".md").map(|(name, _)| format!("{name}.md")))
        .filter(|name| !name.contains(['\n', '/', '\\']))
        .collect()
}

// memory_context::paragraphs
fn paragraphs(text: &str) -> Vec<String> {
    let text = text.trim();
    let text = if let Some(frontmatter) = text.strip_prefix("---\n") {
        frontmatter
            .split_once("\n---")
            .map_or(text, |(_, body)| body)
    } else {
        text
    };
    let mut skip_section = false;
    let mut lines = Vec::new();
    for line in text.lines() {
        let clean = line.trim();
        if clean.starts_with('#') {
            let heading = clean.trim_start_matches('#').trim().to_lowercase();
            skip_section = matches!(heading.as_str(), "rollout_summary_files" | "keywords");
            if skip_section || heading.starts_with("task ") || heading.starts_with("task group:") {
                continue;
            }
        }
        if skip_section
            || clean.starts_with("Task Group:")
            || [
                "thread_id:",
                "updated_at:",
                "rollout_path:",
                "cwd:",
                "git_branch:",
                "scope:",
                "applies_to:",
            ]
            .iter()
            .any(|prefix| clean.starts_with(prefix))
            || clean.contains("rollout_summaries/")
        {
            continue;
        }
        lines.push(line);
    }
    let cleaned = lines.join("\n");
    let parts: Vec<_> = cleaned
        .split("\n\n")
        .map(str::trim)
        .filter(|part| !part.is_empty() && !part.lines().all(|line| line.starts_with('#')))
        .map(str::to_owned)
        .collect();
    if parts.is_empty() && cleaned.trim().starts_with('#') {
        vec![cleaned.trim().trim_start_matches('#').trim().to_owned()]
    } else {
        parts
    }
}

// memory_context::preview
pub fn preview(text: &str) -> String {
    paragraphs(text)
        .first()
        .map(|text| text.chars().take(160).collect())
        .unwrap_or_default()
}

pub struct Entry {
    pub resource: Value,
    pub text: String,
}

// The app's query: SELECT value FROM resources WHERE project=? AND kind='memory'
// AND deleted=0 ORDER BY json_extract(value,'$.updatedAt') DESC, id
fn memory_rows_by_update(all: &[Value]) -> Vec<Value> {
    let mut rows: Vec<Value> = all
        .iter()
        .filter(|r| r["kind"] == "memory" && r["deleted"] == false)
        .cloned()
        .collect();
    // SQLite: NULL sorts lowest, so it comes last when descending.
    rows.sort_by(|a, b| {
        b["updatedAt"]
            .as_str()
            .cmp(&a["updatedAt"].as_str())
            .then(a["resourceId"].as_str().cmp(&b["resourceId"].as_str()))
    });
    rows
}

// memory_context::catalog_entries with include_merged_sources = false
fn catalog(all: &[Value], blobs: &HashMap<String, Vec<u8>>, project: &Value) -> Vec<Entry> {
    let resources = memory_rows_by_update(all);
    let superseded: BTreeSet<_> = resources
        .iter()
        .flat_map(|r| {
            r["memory"]["supersedes"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect();
    let aliases: BTreeSet<&str> = BTreeSet::new();
    let mut entries = Vec::new();
    for resource in resources {
        if !matches(project, &resource)
            && !resource["sourceId"]
                .as_str()
                .is_some_and(|id| aliases.contains(id))
        {
            continue;
        }
        let logical = resource["logicalPath"].as_str().unwrap_or("");
        if !discoverable(Path::new(
            logical.strip_prefix("instructions/").unwrap_or(logical),
        )) || superseded.contains(resource["resourceId"].as_str().unwrap_or(""))
            || resource["access"]["mode"] == "hidden"
        {
            continue;
        }
        let Some(hash) = resource["files"][0]["hash"].as_str() else {
            continue;
        };
        let Some(bytes) = blobs.get(hash).cloned() else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        entries.push(Entry { resource, text });
    }
    let covered: BTreeSet<_> = entries
        .iter()
        .filter(|e| {
            e.resource["logicalPath"]
                .as_str()
                .is_some_and(|p| p.starts_with("codex/entries/"))
        })
        .flat_map(|e| summary_references(&e.text))
        .collect();
    let covered_threads: BTreeSet<_> = entries
        .iter()
        .filter(|e| {
            e.resource["logicalPath"]
                .as_str()
                .and_then(|p| p.rsplit('/').next())
                .is_some_and(|name| covered.contains(name))
        })
        .filter_map(|e| summary_thread(&e.text))
        .collect();
    entries.sort_by_cached_key(|e| {
        let curated = usize::from(e.resource["memory"].is_object()) * 2
            + usize::from(
                e.resource["logicalPath"]
                    .as_str()
                    .is_some_and(|p| p.starts_with("codex/entries/")),
            );
        std::cmp::Reverse((
            curated,
            e.text
                .lines()
                .find_map(|line| line.strip_prefix("updated_at: "))
                .unwrap_or(e.resource["updatedAt"].as_str().unwrap_or(""))
                .to_owned(),
        ))
    });
    let mut identities = BTreeSet::new();
    entries.retain(|entry| {
        let logical = entry.resource["logicalPath"].as_str().unwrap_or("");
        if logical.starts_with("codex/summaries/") {
            let thread = summary_thread(&entry.text);
            if covered.contains(logical.rsplit('/').next().unwrap_or(""))
                || thread
                    .as_ref()
                    .is_some_and(|id| covered_threads.contains(id))
            {
                return false;
            }
            if let Some(thread) = thread {
                if !identities.insert(format!("thread:{thread}")) {
                    return false;
                }
            }
        }
        let normalized = paragraphs(&entry.text)
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        identities.insert(format!(
            "content:{}:{}",
            entry.resource["memory"]["scope"],
            digest(normalized.as_bytes())
        ))
    });
    entries
}

// indexer::source_memory_index: the files it writes and the index text.
// Writes, local-edit capture and caching are left out; paths and text are kept.
fn source_memory_index(
    project: &Value,
    all: &[Value],
    blobs: &HashMap<String, Vec<u8>>,
) -> Result<(Vec<(PathBuf, String)>, String)> {
    let raw = project["path"].as_str().ok_or("Missing path")?;
    let root = Path::new(raw);
    let directory = root.join(".orka/memory");
    // SELECT value FROM resources WHERE project=? AND kind='memory' AND deleted=0 ORDER BY id
    let mut resources: Vec<Value> = all
        .iter()
        .filter(|r| r["kind"] == "memory" && r["deleted"] == false)
        .cloned()
        .collect();
    resources.sort_by(|a, b| a["resourceId"].as_str().cmp(&b["resourceId"].as_str()));
    let canonical_text: HashMap<String, String> = catalog(all, blobs, project)
        .into_iter()
        .filter_map(|entry| {
            entry.resource["resourceId"]
                .as_str()
                .map(|id| (id.to_owned(), entry.text))
        })
        .collect();
    let superseded = resources
        .iter()
        .flat_map(|r| {
            r["memory"]["supersedes"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    let mut text=String::from("# Shared project knowledge\n\nUse these as scoped reference facts. Keep personal learning in your native memory. Submit changes through Orka; local drafts are private.\n\n");
    let mut written = Vec::new();
    for r in resources {
        if !matches(project, &r) || r["access"]["mode"] == "hidden" {
            continue;
        }
        if project["governed"] == true && (protected(&r) || superseded.contains(&r["resourceId"])) {
            continue;
        }
        let id = r["resourceId"].as_str().ok_or("Missing resource")?;
        let target = if project["governed"] == true {
            directory.join("resources").join(id).join("content.md")
        } else {
            directory.join(safe_relative(
                r["logicalPath"].as_str().ok_or("Missing memory path")?,
            )?)
        };
        let file = r["files"]
            .as_array()
            .and_then(|v| v.first())
            .ok_or("Missing memory file")?;
        let hash = file["hash"].as_str().ok_or("Missing hash")?;
        written.push((target.clone(), hash.to_owned()));
        let Some(content) = canonical_text.get(id) else {
            continue;
        };
        text.push_str(&format!(
            "## {} [{}]\nScope: {} | Author: {} | Resource: {}\nFile: {}\n{}\n\n",
            r["title"].as_str().unwrap_or("Knowledge"),
            r["memory"]["provider"]
                .as_str()
                .or(r["source"].as_str())
                .unwrap_or("shared"),
            r["memory"]["scope"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("project"),
            r["updatedBy"].as_str().unwrap_or("unknown"),
            id,
            target.display(),
            preview(content)
        ));
    }
    Ok((written, text))
}

// sync::project_memory. The Claude branch writes into Claude Code's own memory
// folder outside the checkout, shown here as "<claude memory>".
fn project_memory(project: &Value, resource: &Value) -> Result<(PathBuf, PathBuf)> {
    let root = PathBuf::from(project["path"].as_str().ok_or("Connect a folder")?);
    let logical = resource["logicalPath"]
        .as_str()
        .ok_or("Missing logical path")?;
    if project["governed"] == true && !protected(resource) {
        return Ok((
            root.clone(),
            root.join(".orka/memory/resources")
                .join(resource["resourceId"].as_str().ok_or("Missing resource")?)
                .join("content.md"),
        ));
    }
    let path = if resource["source"] == "shared" {
        root.join(safe_relative(
            logical
                .strip_prefix("instructions/")
                .ok_or("Invalid instruction path")?,
        )?)
    } else if resource["source"] == "claude" {
        let memory = PathBuf::from("<claude memory>");
        return Ok((
            memory.clone(),
            memory.join(safe_relative(
                logical
                    .strip_prefix("claude/")
                    .ok_or("Invalid memory path")?,
            )?),
        ));
    } else {
        root.join(".orka/memory").join(safe_relative(logical)?)
    };
    Ok((root, path))
}

// plans::SOURCES
const SOURCES: [&str; 5] = ["codex", "claude", "pi", "opencode", "antigravity"];

// plans::unknown_source
pub(crate) fn unknown_source(resource: &Value) -> bool {
    resource["deleted"] != true
        && resource["source"]
            .as_str()
            .is_some_and(|source| !SOURCES.contains(&source))
}

// plans::project_directory with no plansDirectory setting present
pub fn plans_project_directory(root: &Path, source: &str) -> Result<PathBuf> {
    if source == "codex" {
        return Ok(root.join(".codex/plans"));
    }
    if source != "claude" {
        return Err("Unknown plan source".into());
    }
    Ok(root.join(".claude/plans"))
}

// plans::destination
pub fn plans_destination(root: &Path, resource: &Value) -> Result<PathBuf> {
    let source = resource["source"].as_str().ok_or("Missing plan source")?;
    let logical = resource["logicalPath"]
        .as_str()
        .ok_or("Missing plan path")?;
    if let Some(relative) = logical
        .strip_prefix(&format!("{source}/files/"))
        .filter(|_| matches!(source, "codex" | "claude"))
    {
        return Ok(plans_project_directory(root, source)?.join(safe_relative(relative)?));
    }
    Ok(root.join(".orka/plans").join(safe_relative(logical)?))
}

// The destinations sync::materialize_install picks for a first install of a
// current item, with no local binding or edits. packages::install leaves out
// a skill's operating-system metadata.
fn materialize(project: &Value, resource: &Value) -> Result<Vec<(PathBuf, Value)>> {
    if !matches(project, resource) {
        return Ok(vec![]);
    }
    let kind = resource["kind"].as_str().unwrap_or("");
    if !matches!(kind, "memory" | "skill" | "session" | "plan")
        || (kind == "plan" && unknown_source(resource))
    {
        return Ok(vec![]);
    }
    if resource["access"]["mode"] == "hidden" {
        return Err("Resource access denied; local files preserved".into());
    }
    // A governed instruction file or skill waits for review (skills install
    // automatically through automatic_skill_binding when no local copy exists).
    if project["governed"] == true && protected(resource) && kind != "skill" {
        return Ok(vec![]);
    }
    if resource["deleted"] == true || kind == "session" {
        return Ok(vec![]);
    }
    let root = PathBuf::from(project["path"].as_str().ok_or("Connect a folder")?);
    let files = resource["files"].as_array().ok_or("Missing files")?;
    if kind == "skill" {
        let name = safe_relative(resource["logicalPath"].as_str().ok_or("Missing path")?)?;
        if name.components().count() != 1 {
            return Err("Skill must have a single folder name".into());
        }
        let paths = vec![
            root.join(".agents/skills").join(&name),
            root.join(".claude/skills").join(&name),
        ];
        let mut written = Vec::new();
        for path in paths {
            for file in files.iter().filter(|file| {
                !file["path"]
                    .as_str()
                    .is_some_and(orka_core::paths::is_os_metadata)
            }) {
                written.push((
                    path.join(safe_relative(file["path"].as_str().ok_or("Missing path")?)?),
                    file.clone(),
                ));
            }
        }
        return Ok(written);
    }
    if kind == "plan" {
        let path = plans_destination(&root, resource)?;
        return Ok(vec![(path, files[0].clone())]);
    }
    let (_, path) = project_memory(project, resource)?;
    Ok(vec![(path, files[0].clone())])
}

// context_sharing::publication_id (new promotion: no earlier drafts)
pub fn publication_id(project: &str, resource: &Value) -> Result<String> {
    let original = resource["resourceId"].as_str().ok_or("Missing resource")?;
    if resource["kind"] == "memory" && resource["source"] != "shared" {
        return Ok(Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!(
                "selected-memory:{}:{}",
                json!(project),
                resource["resourceId"]
            )
            .as_bytes(),
        )
        .to_string());
    }
    Ok(original.to_owned())
}

// context_sharing::publication_resource
pub fn publication_resource(project: &str, resource: &Value) -> Result<Value> {
    let id = publication_id(project, resource)?;
    let mut resource = resource.clone();
    if resource["kind"] == "memory" && resource["source"] != "shared" {
        resource["memory"] = json!({"topic":resource["title"].as_str().unwrap_or("Shared memory").chars().take(160).collect::<String>(),"scope":"","provider":resource["source"],"supersedes":[]});
        resource["resourceId"] = json!(id);
        if let Some(sources) = resource["contextSources"].as_array_mut() {
            sources.retain(|source| source != &id);
        }
        resource["source"] = json!("shared");
        resource["logicalPath"] = json!(format!("knowledge/{id}.md"));
    }
    Ok(resource)
}

// db::payload_hash without a legacy review
fn payload_hash(change: &Value, require_approval: bool) -> String {
    if require_approval {
        digest(
            json!(["submit-for-approval", change])
                .to_string()
                .as_bytes(),
        )
    } else {
        digest(change.to_string().as_bytes())
    }
}

fn file(path: &str, text: &str, executable: bool) -> Value {
    json!({"path":path,"hash":digest(text.as_bytes()),"size":text.len(),"executable":executable})
}

const PROJECT: &str = "6f1c2b8e-1d2a-4c3b-9e8f-0a1b2c3d4e5f";
const SOURCE: &str = "a3b2c1d0-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const OTHER_SOURCE: &str = "b4c3d2e1-6f70-4b8c-9dae-1f2a3b4c5d6e";

struct Item {
    resource: Value,
    texts: Vec<String>,
}

fn item(mut resource: Value, files: &[(&str, &str, bool)]) -> Item {
    resource["projectId"] = json!(PROJECT);
    resource["files"] = json!(files
        .iter()
        .map(|(path, text, executable)| file(path, text, *executable))
        .collect::<Vec<_>>());
    if resource.get("deleted").is_none() {
        resource["deleted"] = json!(false);
    }
    Item {
        resource,
        texts: files
            .iter()
            .map(|(_, text, _)| (*text).to_owned())
            .collect(),
    }
}

fn scenario() -> Vec<Item> {
    let k0 = "1a000000-0000-4000-8000-000000000000";
    let k1 = "1a000000-0000-4000-8000-000000000001";
    vec![
        item(
            json!({"resourceId":k1,"kind":"memory","source":"shared","logicalPath":format!("knowledge/{k1}.md"),"title":"Package manager","sourceId":SOURCE,"revision":3,"updatedAt":"2026-12-01T10:00:00Z","updatedBy":"Ada","memory":{"topic":"Package manager","scope":"","provider":"claude","supersedes":[k0]},"access":{"mode":"publish"}}),
            &[("content.md", "Use pnpm, not npm.\n", false)],
        ),
        item(
            json!({"resourceId":k0,"kind":"memory","source":"shared","logicalPath":format!("knowledge/{k0}.md"),"title":"Old package manager","sourceId":SOURCE,"revision":1,"updatedAt":"2026-11-01T10:00:00Z","updatedBy":"Ada","memory":{"topic":"Old package manager","scope":"","provider":"manual","supersedes":[]},"access":{"mode":"publish"}}),
            &[("content.md", "Use npm.\n", false)],
        ),
        item(
            json!({"resourceId":"2b000000-0000-4000-8000-000000000001","kind":"memory","source":"claude","logicalPath":"claude/notes.md","title":"notes.md","sourceId":SOURCE,"revision":2,"updatedAt":"2026-12-02T09:00:00Z","updatedBy":"Grace","access":{"mode":"publish"}}),
            &[(
                "content.md",
                "# Notes\n\nThe API listens on port 8080.\n",
                false,
            )],
        ),
        item(
            json!({"resourceId":"2b000000-0000-4000-8000-000000000002","kind":"memory","source":"claude","logicalPath":"claude/topics/web.md","title":"topics/web.md","sourceId":SOURCE,"revision":1,"updatedAt":"2026-12-03T09:00:00Z","updatedBy":"Grace","access":{"mode":"publish"}}),
            &[("content.md", "The  API listens on PORT 8080.\n", false)],
        ),
        item(
            json!({"resourceId":"2b000000-0000-4000-8000-000000000003","kind":"memory","source":"claude","logicalPath":"claude/old.md","title":"old.md","sourceId":SOURCE,"revision":4,"deleted":true,"updatedAt":"2026-12-04T09:00:00Z"}),
            &[],
        ),
        item(
            json!({"resourceId":"2b000000-0000-4000-8000-000000000004","kind":"memory","source":"claude","logicalPath":"claude/hidden.md","title":"hidden.md","sourceId":SOURCE,"revision":1,"access":{"mode":"hidden"}}),
            &[("content.md", "Hidden.\n", false)],
        ),
        item(
            json!({"resourceId":"2b000000-0000-4000-8000-000000000005","kind":"memory","source":"claude","logicalPath":"claude/other.md","title":"other.md","sourceId":OTHER_SOURCE,"revision":1}),
            &[("content.md", "Another repository.\n", false)],
        ),
        item(
            json!({"resourceId":"2b000000-0000-4000-8000-000000000006","kind":"memory","source":"shared","logicalPath":"knowledge/2b000000-0000-4000-8000-000000000006.md","title":"Project wide","revision":1,"memory":{"topic":"Project wide","scope":"","provider":"manual","supersedes":[]}}),
            &[("content.md", "Applies to every repository.\n", false)],
        ),
        item(
            json!({"resourceId":"3c000000-0000-4000-8000-000000000001","kind":"memory","source":"shared","logicalPath":"instructions/AGENTS.md","title":"AGENTS.md","sourceId":SOURCE,"revision":2,"updatedAt":"2026-11-20T00:00:00Z","updatedBy":"Ada","access":{"mode":"publish"}}),
            &[(
                "content.md",
                "# Agents\n\nRun `cargo test` before you push.\n",
                false,
            )],
        ),
        item(
            json!({"resourceId":"3c000000-0000-4000-8000-000000000002","kind":"memory","source":"shared","logicalPath":"instructions/docs/CLAUDE.md","title":"docs/CLAUDE.md","sourceId":SOURCE,"revision":1,"updatedAt":"2026-11-21T00:00:00Z","access":{"mode":"publish"}}),
            &[("content.md", "Docs use sentence case.\n", false)],
        ),
        item(
            json!({"resourceId":"4d000000-0000-4000-8000-000000000001","kind":"skill","source":"shared","logicalPath":"review","title":"review","sourceId":SOURCE,"revision":5,"access":{"mode":"publish"}}),
            &[
                (
                    "SKILL.md",
                    "---\nname: review\ndescription: Review a change\n---\nRead the diff first.\n",
                    false,
                ),
                ("scripts/check.sh", "#!/bin/sh\nexit 0\n", true),
            ],
        ),
        item(
            json!({"resourceId":"5e000000-0000-4000-8000-000000000001","kind":"plan","source":"codex","logicalPath":"codex/files/ship.md","title":"Ship it","sourceId":SOURCE,"revision":1,"access":{"mode":"publish"}}),
            &[("content.md", "# Ship it\n\n1. Tag the release.\n", false)],
        ),
        item(
            json!({"resourceId":"5e000000-0000-4000-8000-000000000002","kind":"plan","source":"claude","logicalPath":"claude/files/design/web.md","title":"API design","sourceId":SOURCE,"revision":1,"access":{"mode":"publish"}}),
            &[("content.md", "# API design\n\nKeep v2 stable.\n", false)],
        ),
        // Plans from assistants without a plan folder in the project, and from
        // one this version doesn't know.
        item(
            json!({"resourceId":"5e000000-0000-4000-8000-000000000003","kind":"plan","source":"pi","logicalPath":"pi/plans/release.md","title":"Release","sourceId":SOURCE,"revision":1,"access":{"mode":"publish"}}),
            &[(
                "content.md",
                "# Release

Ship on Tuesday.
",
                false,
            )],
        ),
        item(
            json!({"resourceId":"5e000000-0000-4000-8000-000000000004","kind":"plan","source":"opencode","logicalPath":"opencode/files/plans/migration.md","title":"Migration","sourceId":SOURCE,"revision":1,"access":{"mode":"publish"}}),
            &[(
                "content.md",
                "# Migration

Move the tables first.
",
                false,
            )],
        ),
        item(
            json!({"resourceId":"5e000000-0000-4000-8000-000000000005","kind":"plan","source":"cursor","logicalPath":"cursor/files/idea.md","title":"Idea","sourceId":SOURCE,"revision":1,"access":{"mode":"publish"}}),
            &[(
                "content.md",
                "# Idea

Later.
",
                false,
            )],
        ),
        item(
            json!({"resourceId":"6f000000-0000-4000-8000-000000000001","kind":"session","source":"codex","logicalPath":"codex/sessions/0b8a3c34-6b62-4a7f-9b52-7c1f44b6c2a1","title":"A session","sourceId":SOURCE,"revision":1,"access":{"mode":"publish"}}),
            &[("session.jsonl", "{}\n", false)],
        ),
    ]
}

fn layout(items: &[Item], governed: bool) -> Result<Value> {
    let root = "/checkout";
    let project = json!({"id":PROJECT,"path":root,"sourceId":SOURCE,"governed":governed});
    let all: Vec<Value> = items.iter().map(|item| item.resource.clone()).collect();
    let mut blobs = HashMap::new();
    for item in items {
        for text in &item.texts {
            blobs.insert(digest(text.as_bytes()), text.as_bytes().to_vec());
        }
    }
    let mut files = serde_json::Map::new();
    let mut outside = serde_json::Map::new();
    for resource in &all {
        let written = match materialize(&project, resource) {
            Ok(written) => written,
            // Shared knowledge has no place in the checkout except the memory folder.
            Err(error) if error == "Invalid instruction path" => vec![],
            Err(error) if error.starts_with("Resource access denied") => vec![],
            Err(error) => return Err(error),
        };
        for (path, file) in written {
            let hash = json!(file["hash"]);
            match path.strip_prefix(root) {
                Ok(relative) => files.insert(relative.display().to_string(), hash),
                Err(_) => outside.insert(path.display().to_string(), hash),
            };
        }
    }
    let (memory, index) = source_memory_index(&project, &all, &blobs)?;
    for (path, hash) in memory {
        let relative = path.strip_prefix(root).map_err(|e| e.to_string())?;
        files.insert(relative.display().to_string(), json!(hash));
    }
    Ok(
        json!({"root":root,"governed":governed,"files":files,"outsideCheckout":outside,"index":index}),
    )
}

fn share_cases() -> Result<Value> {
    let account = "4e7d2c1b-0a9f-4e8d-b7c6-a5f4e3d2c1b0";
    let service = "https://api.tryorka.ai";
    let device = "9c8b7a6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d";
    let project = json!({"id":PROJECT,"sourceId":SOURCE});
    // (kind, source, logical, title, files, existing revision, exposed sources)
    type Case<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a str,
        Vec<(&'a str, &'a str, bool)>,
        Option<u64>,
        Vec<&'a str>,
    );
    // What governance::prepare_context records as exposedSources for a
    // session at the checkout root once pull-scenario.json has synced: the
    // current memories of the source in scope, without the superseded one,
    // then the instruction files on the way to the root and the skill.
    let exposed = vec![
        "1a000000-0000-4000-8000-000000000001",
        "2b000000-0000-4000-8000-000000000001",
        "2b000000-0000-4000-8000-000000000002",
        "3c000000-0000-4000-8000-000000000001",
        "4d000000-0000-4000-8000-000000000001",
    ];
    let cases: Vec<Case> = vec![
        (
            "memory",
            "claude",
            "claude/deploys.md",
            "deploys.md",
            vec![("content.md", "Deploys go out on Tuesdays.\n", false)],
            None,
            vec![],
        ),
        (
            "memory",
            "shared",
            "instructions/AGENTS.md",
            "AGENTS.md",
            vec![(
                "content.md",
                "# Agents\n\nRun `cargo test` before you push.\nKeep commits small.\n",
                false,
            )],
            Some(2),
            vec![],
        ),
        (
            "skill",
            "shared",
            "review",
            "review",
            vec![
                (
                    "SKILL.md",
                    "---\nname: review\ndescription: Review a change\n---\nRead the diff first.\n",
                    false,
                ),
                ("scripts/check.sh", "#!/bin/sh\nexit 0\n", true),
            ],
            None,
            vec![],
        ),
        (
            "plan",
            "codex",
            "codex/files/ship.md",
            "Ship it",
            vec![(
                "content.md",
                "# Ship it\n\n1. Tag the release.\n2. Announce it.\n",
                false,
            )],
            None,
            vec![],
        ),
        (
            "plan",
            "claude",
            "claude/files/next.md",
            "Next",
            vec![(
                "content.md",
                "# Next\n\nUse the package manager the team settled on.\n",
                false,
            )],
            None,
            exposed,
        ),
    ];
    let mut out = Vec::new();
    for (kind, source, logical, title, files, existing, exposed) in cases {
        let contents: serde_json::Map<String, Value> = files
            .iter()
            .map(|(p, t, _)| ((*p).to_owned(), json!(t)))
            .collect();
        let files: Vec<Value> = files.iter().map(|(p, t, x)| file(p, t, *x)).collect();
        // indexer::collect, catalog-only branch. The ID comes from
        // indexer::scoped_resource_id: an existing item keeps its ID; the
        // existing item here was created with the same formula.
        let id = resource_id(&project, kind, logical)?;
        let mut resource = json!({"resourceId":id,"kind":kind,"source":source,"logicalPath":logical,"title":title,"files":files,"deleted":false});
        // sources::scope
        if project["sourceId"].is_string() {
            resource["sourceId"] = project["sourceId"].clone();
        }
        // indexer::scanned_sources: no planSources, as no session wrote the
        // plan on this machine, then the exposedSources.
        resource["contextSources"] = json!(exposed);
        let local = resource.clone();
        // selective_sharing::preview_from_local_with_progress
        let resource = publication_resource(PROJECT, &resource)?;
        let base = json!(existing.unwrap_or(0));
        let change_id = Uuid::new_v5(&Uuid::NAMESPACE_URL, json!({"account":account,"service":service,"project":project["id"],"resource":resource,"base":base}).to_string().as_bytes()).to_string();
        let change = json!({"version":2,"id":change_id,"projectId":project["id"],"deviceId":device,"baseRevision":base,"resource":resource});
        out.push(json!({
            "local": local,
            "contents": contents,
            "existingRevision": existing,
            "exposedSources": exposed,
            "resource": resource,
            "changeId": change_id,
            "change": change.to_string(),
            "payloadHash": payload_hash(&change, false),
            "approvalPayloadHash": payload_hash(&change, true),
        }));
    }
    Ok(
        json!({"account":account,"service":service,"device":device,"projectId":PROJECT,"sourceId":SOURCE,"cases":out}),
    )
}

fn main() -> Result<()> {
    let out = PathBuf::from(std::env::args().nth(1).ok_or("Pass an output folder")?);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let items = scenario();
    let mut blobs = serde_json::Map::new();
    for item in &items {
        for text in &item.texts {
            blobs.insert(digest(text.as_bytes()), json!(text));
        }
    }
    let scenario = json!({
        "projectId": PROJECT,
        "sourceId": SOURCE,
        "resources": items.iter().map(|item| item.resource.clone()).collect::<Vec<_>>(),
        "blobs": blobs,
    });
    let write = |name: &str, value: &Value| -> Result<()> {
        let mut text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
        text.push('\n');
        std::fs::write(out.join(name), text).map_err(|e| e.to_string())
    };
    write("pull-scenario.json", &scenario)?;
    write(
        "pull-layout.json",
        &json!({
            "generatedFrom": "Copies of the desktop app's sync::materialize_install destinations, sync::project_memory, plans::destination, plans::unknown_source, indexer::source_memory_index and memory_context::catalog at 40be9eb, run on pull-scenario.json. Paths are relative to the checkout; the index's File: lines are absolute under /checkout.",
            "ungoverned": layout(&items, false)?,
            "governed": layout(&items, true)?,
        }),
    )?;
    let mut share = share_cases()?;
    share["generatedFrom"] = json!("Copies of the desktop app's indexer::collect (catalog-only) and indexer::scanned_sources, sources::resource_id, context_sharing::publication_resource, the change in selective_sharing::preview_from_local_with_progress and db::payload_hash at 40be9eb. exposedSources is what governance::prepare_context records at the checkout root after pull-scenario.json syncs.");
    write("share-payload.json", &share)?;
    Ok(())
}
