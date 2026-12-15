//! The shared memory index, mirrored from the desktop's `memory_context.rs`
//! (`discoverable`, `paragraphs`, `preview`, `catalog`) and
//! `indexer::source_memory_index`. The CLI writes it under `.thencee/memory/`.

use crate::error::Result;
use crate::files::{digest, safe_relative};
use crate::resources::protected;
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};

pub const MEMORY_DIR: &str = ".thencee/memory";
pub const INDEX_PATH: &str = ".thencee/memory/index.md";

/// Whether a checkout path can hold a project instruction file: discoverable
/// to the app, and not one of thencee's own copies.
pub fn instruction_path(path: &Path) -> bool {
    discoverable(path) && !path.components().any(|part| part.as_os_str() == ".thencee")
}

/// The app's header, with "Orka" renamed to "thencee".
pub const INDEX_HEADER: &str = "# Shared project knowledge\n\nUse these as scoped reference facts. Keep personal learning in your native memory. Submit changes through thencee; local drafts are private.\n\n";

/// Mirrors `memory_context::discoverable`.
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

/// Mirrors `memory_context::paragraphs`.
pub(crate) fn paragraphs(text: &str) -> Vec<String> {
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

/// Mirrors `memory_context::preview`.
pub fn preview(text: &str) -> String {
    paragraphs(text)
        .first()
        .map(|text| text.chars().take(160).collect())
        .unwrap_or_default()
}

/// Mirrors `memory_context::summary_thread`.
fn summary_thread(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.strip_prefix("thread_id: "))
        .and_then(|id| uuid::Uuid::parse_str(id.trim()).ok())
        .map(|id| id.to_string())
}

/// Mirrors `memory_context::summary_references`.
fn summary_references(text: &str) -> BTreeSet<String> {
    text.split("rollout_summaries/")
        .skip(1)
        .filter_map(|part| part.split_once(".md").map(|(name, _)| format!("{name}.md")))
        .filter(|name| !name.contains(['\n', '/', '\\']))
        .collect()
}

/// The memories that aren't deleted, in the order of the app's query
/// `ORDER BY json_extract(value,'$.updatedAt') DESC, id` (SQLite sorts NULL lowest).
fn by_recent_update(resources: &[Value]) -> Vec<&Value> {
    let mut memories: Vec<_> = resources
        .iter()
        .filter(|r| r["kind"] == "memory" && r["deleted"] == false)
        .collect();
    memories.sort_by(|a, b| {
        b["updatedAt"]
            .as_str()
            .cmp(&a["updatedAt"].as_str())
            .then_with(|| a["resourceId"].as_str().cmp(&b["resourceId"].as_str()))
    });
    memories
}

/// Mirrors `memory_context::catalog` for one source: the memories an index
/// lists, with their text, after removing superseded and duplicate entries.
pub fn catalog(
    resources: &[Value],
    texts: &HashMap<String, String>,
    source_id: &Value,
) -> HashMap<String, String> {
    let memories = by_recent_update(resources);
    let superseded: BTreeSet<_> = memories
        .iter()
        .flat_map(|r| {
            r["memory"]["supersedes"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect();
    let mut entries: Vec<(&Value, String)> = Vec::new();
    for resource in memories {
        if &resource["sourceId"] != source_id {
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
        let Some(text) = resource["files"][0]["hash"]
            .as_str()
            .and_then(|hash| texts.get(hash))
        else {
            continue;
        };
        entries.push((resource, text.clone()));
    }
    let covered: BTreeSet<_> = entries
        .iter()
        .filter(|(r, _)| {
            r["logicalPath"]
                .as_str()
                .is_some_and(|p| p.starts_with("codex/entries/"))
        })
        .flat_map(|(_, text)| summary_references(text))
        .collect();
    let covered_threads: BTreeSet<_> = entries
        .iter()
        .filter(|(r, _)| {
            r["logicalPath"]
                .as_str()
                .and_then(|p| p.rsplit('/').next())
                .is_some_and(|name| covered.contains(name))
        })
        .filter_map(|(_, text)| summary_thread(text))
        .collect();
    entries.sort_by_cached_key(|(r, text)| {
        let curated = usize::from(r["memory"].is_object()) * 2
            + usize::from(
                r["logicalPath"]
                    .as_str()
                    .is_some_and(|p| p.starts_with("codex/entries/")),
            );
        std::cmp::Reverse((
            curated,
            text.lines()
                .find_map(|line| line.strip_prefix("updated_at: "))
                .unwrap_or(r["updatedAt"].as_str().unwrap_or(""))
                .to_owned(),
        ))
    });
    let mut identities = BTreeSet::new();
    entries.retain(|(r, text)| {
        let logical = r["logicalPath"].as_str().unwrap_or("");
        if logical.starts_with("codex/summaries/") {
            let thread = summary_thread(text);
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
        let normalized = paragraphs(text)
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        identities.insert(format!(
            "content:{}:{}",
            r["memory"]["scope"],
            digest(normalized.as_bytes())
        ))
    });
    entries
        .into_iter()
        .filter_map(|(r, text)| Some((r["resourceId"].as_str()?.to_owned(), text)))
        .collect()
}

/// Where `indexer::source_memory_index` keeps a memory, relative to the
/// checkout and rooted at `.thencee/memory` instead of `.orka/memory`.
pub fn target(resource: &Value, governed: bool) -> Result<String> {
    if governed {
        let id = resource["resourceId"].as_str().ok_or("Missing resource")?;
        uuid::Uuid::parse_str(id).map_err(|_| "Invalid resource id")?;
        return Ok(format!("{MEMORY_DIR}/resources/{id}/content.md"));
    }
    let logical = resource["logicalPath"]
        .as_str()
        .ok_or("Missing memory path")?;
    safe_relative(logical)?;
    Ok(format!("{MEMORY_DIR}/{logical}"))
}

/// The memories kept in the memory folder for one source, in `ORDER BY id`
/// order. `indexer::source_memory_index` writes every current memory there;
/// in a governed project `sync::project_memory` also places superseded ones
/// there, and instruction files wait for review instead.
pub fn stored<'a>(resources: &'a [Value], source_id: &Value, governed: bool) -> Vec<&'a Value> {
    let mut memories: Vec<_> = resources
        .iter()
        .filter(|r| {
            r["kind"] == "memory"
                && r["deleted"] == false
                && &r["sourceId"] == source_id
                && r["access"]["mode"] != "hidden"
                && !(governed && protected(r))
        })
        .collect();
    memories.sort_by(|a, b| a["resourceId"].as_str().cmp(&b["resourceId"].as_str()));
    memories
}

/// The memories `indexer::source_memory_index` considers for its entries: a
/// governed project leaves out superseded ones.
fn indexed<'a>(resources: &'a [Value], source_id: &Value, governed: bool) -> Vec<&'a Value> {
    let superseded: Vec<&Value> = resources
        .iter()
        .filter(|r| r["kind"] == "memory" && r["deleted"] == false)
        .flat_map(|r| r["memory"]["supersedes"].as_array().into_iter().flatten())
        .collect();
    stored(resources, source_id, governed)
        .into_iter()
        .filter(|r| !(governed && superseded.contains(&&r["resourceId"])))
        .collect()
}

/// Mirrors the index text from `indexer::source_memory_index`. `File:` lines
/// are relative to the checkout so the index stays correct if it moves.
pub fn index(
    resources: &[Value],
    texts: &HashMap<String, String>,
    source_id: &Value,
    governed: bool,
) -> String {
    let listed = catalog(resources, texts, source_id);
    let mut text = String::from(INDEX_HEADER);
    for r in indexed(resources, source_id, governed) {
        let Some(id) = r["resourceId"].as_str() else {
            continue;
        };
        let (Some(content), Ok(path)) = (listed.get(id), target(r, governed)) else {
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
            path,
            preview(content)
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn previews_skip_front_matter_and_metadata() {
        let text = "---\nname: x\n---\n# Title\nthread_id: abc\n\nFirst real paragraph\ncontinues here.\n\nSecond.";
        assert_eq!(preview(text), "First real paragraph\ncontinues here.");
        assert_eq!(preview("# Only a heading"), "Only a heading");
        assert_eq!(preview(&"x".repeat(200)).chars().count(), 160);
    }

    #[test]
    fn catalog_drops_duplicates_and_superseded_memories() {
        let file =
            |hash: &str| json!([{"path":"content.md","hash":hash,"size":1,"executable":false}]);
        let resources = vec![
            json!({"resourceId":"a","kind":"memory","deleted":false,"logicalPath":"knowledge/a.md","files":file("h1"),"updatedAt":"2026-01-02","memory":{"scope":"","supersedes":["c"]}}),
            json!({"resourceId":"b","kind":"memory","deleted":false,"logicalPath":"claude/b.md","files":file("h2"),"updatedAt":"2026-01-01"}),
            json!({"resourceId":"c","kind":"memory","deleted":false,"logicalPath":"claude/c.md","files":file("h3"),"updatedAt":"2026-01-03"}),
            json!({"resourceId":"d","kind":"memory","deleted":false,"logicalPath":"claude/d.md","files":file("h4"),"updatedAt":"2026-01-04"}),
            json!({"resourceId":"e","kind":"memory","deleted":false,"logicalPath":"node_modules/e.md","files":file("h5")}),
        ];
        let texts: HashMap<_, _> = [
            ("h1", "Use pnpm."),
            ("h2", "Same fact"),
            ("h3", "Old"),
            ("h4", "same  FACT"),
            ("h5", "Hidden by path"),
        ]
        .into_iter()
        .map(|(hash, text)| (hash.to_owned(), text.to_owned()))
        .collect();
        let listed = catalog(&resources, &texts, &Value::Null);
        let mut ids: Vec<_> = listed.keys().cloned().collect();
        ids.sort();
        // "d" is newer than "b" with the same normalized text, so "b" is the duplicate.
        assert_eq!(ids, ["a", "d"]);
    }

    #[test]
    fn governed_targets_use_resource_folders() {
        let id = "0b8a3c34-6b62-4a7f-9b52-7c1f44b6c2a1";
        let resource = json!({"resourceId":id,"logicalPath":"claude/notes.md"});
        assert_eq!(
            target(&resource, true).unwrap(),
            format!(".thencee/memory/resources/{id}/content.md")
        );
        assert_eq!(
            target(&resource, false).unwrap(),
            ".thencee/memory/claude/notes.md"
        );
        assert!(target(&json!({"logicalPath":"../escape.md"}), false).is_err());
        assert!(!discoverable(Path::new("node_modules/pkg/AGENTS.md")));
    }
}
