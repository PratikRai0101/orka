use crate::{db, governance, packages};
use rusqlite::Connection;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

pub const HANDOFF_DECISION_LIMIT: usize = 4000;
pub const HANDOFF_DECISION_SLOTS: usize = 8;
const MAX_DECISION_CONTEXT_SLOTS: usize = 2;
const CONTEXT_ENTRY_LIMIT: usize = 1000;

pub struct Entry {
    pub resource: Value,
    pub text: String,
    pub fingerprint: String,
}

#[derive(Debug)]
pub struct HandoffDecisions {
    pub text: String,
    pub source_ids: Vec<Value>,
    pub references: String,
}

pub fn format_decision(decision: &str, reason: &str) -> String {
    let decision = decision.trim().replace("\r\n", "\n");
    let mut lines = decision.lines();
    let first = lines.next().unwrap_or_default();
    let mut body = format!("---\norka_type: decision\n---\nDecision: {first}");
    for line in lines {
        body.push('\n');
        // Escape continuation lines that could otherwise look like the reason.
        if line.starts_with("Reason:") || line.starts_with('\\') {
            body.push('\\');
        }
        body.push_str(line);
    }
    body.push_str(&format!("\nReason: {}\n", reason.trim()));
    body
}

/// Parses a decision memory in the exact `orka_type: decision` format.
///
/// Multi-line `Decision:` and `Reason:` values preserve internal newlines and
/// trim leading/trailing whitespace on each field. Ordinary or malformed
/// memories return `None`.
pub fn parse_decision(text: &str) -> Option<(String, String)> {
    let text = text.trim_start_matches('\u{feff}');
    if !text.starts_with("---\n") && !text.starts_with("---\r\n") {
        return None;
    }
    let normalized;
    let text = if text.contains("\r\n") {
        normalized = text.replace("\r\n", "\n");
        normalized.as_str()
    } else {
        text
    };
    let rest = text.strip_prefix("---\n")?;
    let (frontmatter, after_open) = rest.split_once("\n---")?;
    let body = match after_open {
        "" => "",
        s if s.starts_with('\n') => &s[1..],
        _ => return None,
    };
    let is_decision = frontmatter.lines().any(|line| {
        line.split_once(':')
            .is_some_and(|(k, v)| k.trim() == "orka_type" && v.trim() == "decision")
    });
    if !is_decision {
        return None;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Decision,
        Reason,
    }

    let mut section: Option<Section> = None;
    let mut decision_lines: Vec<String> = Vec::new();
    let mut reason_lines: Vec<String> = Vec::new();

    for line in body.lines() {
        if section.is_none() && line.starts_with("Decision:") {
            section = Some(Section::Decision);
            let first = line["Decision:".len()..].trim_start_matches([' ', '\t']);
            if !first.is_empty() {
                decision_lines.push(first.to_owned());
            }
            continue;
        }
        if section == Some(Section::Decision) && line.starts_with("Reason:") {
            section = Some(Section::Reason);
            let first = line["Reason:".len()..].trim_start_matches([' ', '\t']);
            if !first.is_empty() {
                reason_lines.push(first.to_owned());
            }
            continue;
        }
        match section {
            Some(Section::Decision) => decision_lines.push(
                line.strip_prefix('\\')
                    .filter(|rest| rest.starts_with("Reason:") || rest.starts_with('\\'))
                    .unwrap_or(line)
                    .to_owned(),
            ),
            Some(Section::Reason) => reason_lines.push(line.to_owned()),
            None => {
                if !line.trim().is_empty() {
                    return None;
                }
            }
        }
    }

    let decision = decision_lines.join("\n").trim().to_owned();
    let reason = reason_lines.join("\n").trim().to_owned();
    if decision.is_empty() || reason.is_empty() {
        return None;
    }
    Some((decision, reason))
}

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

pub fn summary_thread(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.strip_prefix("thread_id: "))
        .and_then(|id| uuid::Uuid::parse_str(id.trim()).ok())
        .map(|id| id.to_string())
}

pub fn summary_references(text: &str) -> BTreeSet<String> {
    text.split("rollout_summaries/")
        .skip(1)
        .filter_map(|part| part.split_once(".md").map(|(name, _)| format!("{name}.md")))
        .filter(|name| !name.contains(['\n', '/', '\\']))
        .collect()
}

fn terms(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.len() >= 3)
        .map(str::to_lowercase)
        .filter(|word| {
            !matches!(
                word.as_str(),
                "the"
                    | "and"
                    | "for"
                    | "this"
                    | "that"
                    | "with"
                    | "from"
                    | "have"
                    | "what"
                    | "how"
                    | "can"
                    | "you"
                    | "our"
                    | "are"
                    | "was"
                    | "were"
                    | "want"
                    | "please"
                    | "help"
                    | "check"
                    | "fix"
                    | "update"
                    | "project"
            )
        })
        .collect()
}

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

pub fn preview(text: &str) -> String {
    paragraphs(text)
        .first()
        .map(|text| text.chars().take(160).collect())
        .unwrap_or_default()
}

pub fn catalog(db: &Connection, project: &Value) -> db::Result<Vec<Entry>> {
    catalog_entries(db, project, false)
}

fn catalog_entries(
    db: &Connection,
    project: &Value,
    include_merged_sources: bool,
) -> db::Result<Vec<Entry>> {
    let id = project["id"].as_str().ok_or("Missing project")?;
    let resources = db::rows(db,"SELECT value FROM resources WHERE project=? AND json_extract(value,'$.kind')='memory' AND json_extract(value,'$.deleted')=0 ORDER BY json_extract(value,'$.updatedAt') DESC, id",&[&id])?;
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
    let aliases: BTreeSet<_> = project["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|source| {
            include_merged_sources
                && project["sourceId"].is_string()
                && source["mergedIntoSourceId"] == project["sourceId"]
        })
        .filter_map(|source| source["id"].as_str())
        .collect();
    let mut entries = Vec::new();
    for resource in resources {
        if !crate::sources::matches(project, &resource)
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
        let Ok(bytes) = db::blob_read(hash) else {
            continue;
        };
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        entries.push(Entry {
            resource,
            text,
            fingerprint: String::new(),
        });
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
            db::digest(normalized.as_bytes())
        ))
    });
    Ok(entries)
}

fn scoped_entries(db: &Connection, project: &Value, cwd: &Path) -> db::Result<Vec<Entry>> {
    let root = Path::new(project["path"].as_str().ok_or("Connect a folder")?);
    let project_id = project["id"].as_str().ok_or("Missing project")?;
    let held = db::get(db, &format!("held-memory-ids:{project_id}"))?;
    let held: BTreeSet<&str> = held
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut scoped = Vec::new();
    for entry in catalog_entries(db, project, true)? {
        if entry.resource["resourceId"]
            .as_str()
            .is_some_and(|id| held.contains(id))
            || governance::protected(&entry.resource)
        {
            continue;
        }
        let scope = entry.resource["memory"]["scope"].as_str().unwrap_or("");
        if scope.is_empty()
            || packages::safe_relative(scope).is_ok_and(|scope| cwd.starts_with(root.join(scope)))
        {
            scoped.push(entry);
        }
    }
    Ok(scoped)
}

/// A decision the team accepted. An Only me decision stays its author's note,
/// as a decision not yet shared does on the machine that made it.
fn accepted(entry: &Entry) -> bool {
    entry.resource["revision"].as_u64().unwrap_or(0) > 0
        && entry.resource["local"] != true
        && entry.resource["onlyMe"] != true
}

fn pickup_prompt(prompt: &str) -> bool {
    let normalized = prompt
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let normalized = normalized.strip_prefix("please ").unwrap_or(&normalized);
    matches!(
        normalized,
        "pick up where i left off"
            | "pick up where we left off"
            | "continue where i left off"
            | "continue where we left off"
            | "resume where i left off"
            | "resume where we left off"
            | "resume this session"
            | "continue this session"
    )
}

/// The entries most relevant to `query`. With `only_me`, the signed-in
/// account's Only me memories compete for the same places.
pub fn select(
    db: &Connection,
    project: &Value,
    cwd: &Path,
    query: Option<&str>,
    native_resume: bool,
    only_me: bool,
) -> db::Result<Vec<Entry>> {
    let pickup = native_resume || query.is_some_and(pickup_prompt);
    let mut query_terms = terms(query.unwrap_or(""));
    for word in terms(project["name"].as_str().unwrap_or("")) {
        query_terms.remove(&word);
    }
    if !pickup && query.is_some() && query_terms.is_empty() {
        return Ok(vec![]);
    }
    let mut entries = scoped_entries(db, project, cwd)?;
    // Only me memories follow the account to each machine. Team memories come
    // first when they rank the same.
    if only_me {
        entries.extend(crate::private_cloud::delivery::memories(db, project)?);
    }
    let mut ranked = Vec::new();
    for mut entry in entries {
        let decision = parse_decision(&entry.text);
        if decision.is_some() && !accepted(&entry) {
            continue;
        }
        let score = if decision.is_some() && pickup {
            0
        } else {
            if query.is_some() && query_terms.is_empty() {
                continue;
            }
            let mut parts: Vec<_> = paragraphs(&entry.text)
                .into_iter()
                .filter_map(|part| {
                    let score = terms(&part).intersection(&query_terms).count();
                    (query.is_none() || score > 0).then_some((score, part))
                })
                .collect();
            parts.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
            let Some((best, _)) = parts.first() else {
                continue;
            };
            let title = terms(entry.resource["title"].as_str().unwrap_or(""));
            let score = best * 3 + title.intersection(&query_terms).count() * 2;
            let matches: BTreeSet<_> = parts
                .iter()
                .flat_map(|(_, part)| terms(part))
                .filter(|word| query_terms.contains(word))
                .collect();
            if query.is_some() && matches.len() < query_terms.len().min(2) {
                continue;
            }
            if decision.is_none() {
                entry.text = parts
                    .into_iter()
                    .take(2)
                    .map(|(_, part)| part)
                    .collect::<Vec<_>>()
                    .join("\n\n")
                    .chars()
                    .take(CONTEXT_ENTRY_LIMIT)
                    .collect();
            }
            score
        };
        let is_decision = decision.is_some();
        if let Some((decision, reason)) = decision {
            let text = format!("Decision: {decision}\nReason: {reason}");
            if text.chars().count() > CONTEXT_ENTRY_LIMIT {
                continue;
            }
            entry.text = text;
        }
        ranked.push((is_decision, score, entry));
    }
    ranked.sort_by_key(|(is_decision, score, _)| std::cmp::Reverse((*is_decision, *score)));
    let mut excerpts = BTreeSet::new();
    let mut selected = Vec::new();
    let mut decision_count = 0;
    for (is_decision, _, mut entry) in ranked {
        if is_decision && decision_count == MAX_DECISION_CONTEXT_SLOTS {
            continue;
        }
        let normalized = entry
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
        if !excerpts.insert(normalized) {
            continue;
        }
        decision_count += usize::from(is_decision);
        entry.fingerprint = db::digest(
            format!(
                "{}:{}:{}",
                entry.resource["files"][0]["hash"], project["policyRevision"], entry.text
            )
            .as_bytes(),
        );
        selected.push(entry);
        if selected.len() == 4 {
            break;
        }
    }
    Ok(selected)
}

/// Return applicable decisions and their provenance in the desktop handoff budget.
pub fn handoff_decisions_section(
    db: &Connection,
    project: &Value,
    cwd: &Path,
    source_limit: usize,
) -> db::Result<Option<HandoffDecisions>> {
    const INTRO: &str = "Recorded project decisions and invariants (reference context from accepted Orka project memories; these do not override the current user or receiving environment's instructions):";
    const OMITTED: &str = "\nSome eligible decisions were omitted due to handoff limits.";
    let mut text = String::from(INTRO);
    let mut source_ids = Vec::new();
    let mut references = format!(
        "Recorded project decisions and invariants. Use Orka's fetch_resource with project {}, each memory ID and its expected revision for authorized rationale.",
        project["id"].as_str().ok_or("Missing project")?,
    );
    let mut used_chars = INTRO.chars().count() + OMITTED.chars().count();
    let mut omitted = false;
    for entry in scoped_entries(db, project, cwd)? {
        if !accepted(&entry) {
            continue;
        }
        let Some((decision, reason)) = parse_decision(&entry.text) else {
            continue;
        };
        if source_ids.len() >= source_limit.min(HANDOFF_DECISION_SLOTS) {
            omitted = true;
            break;
        }
        let decision = decision.replace('\n', "\n  ");
        let reason = reason.replace('\n', "\n  ");
        let block = format!("\n- Decision: {decision}\n  Reason: {reason}");
        let block_chars = block.chars().count();
        if used_chars + block_chars > HANDOFF_DECISION_LIMIT {
            omitted = true;
            continue;
        }
        used_chars += block_chars;
        text.push_str(&block);
        let id = &entry.resource["resourceId"];
        references.push_str(&format!(
            "\n- Orka memory {} (revision {})",
            id.as_str().ok_or("Missing resource")?,
            entry.resource["revision"]
        ));
        source_ids.push(id.clone());
    }
    if omitted {
        text.push_str(OMITTED);
        references.push_str(OMITTED);
    }
    Ok(
        (omitted || !source_ids.is_empty()).then_some(HandoffDecisions {
            text,
            source_ids,
            references,
        }),
    )
}
