use super::{active_days, filter, modified, Budget, Record};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, ErrorKind, Read},
    path::{Path, PathBuf},
    time::Duration,
};

const CONFIG_LIMIT: u64 = 4_000_000;
const CODEX_SQLITE_LIMIT: usize = 4_000;

#[derive(Default)]
pub(super) struct CodexIndex {
    pub(super) records: Vec<Record>,
    pub(super) seen_ids: BTreeSet<String>,
    pub(super) seen_rollouts: BTreeSet<PathBuf>,
    pub(super) project_roots_by_thread: BTreeMap<String, PathBuf>,
}

/// Parses `[projects."<path>"]` and `[projects.'<path>']` headers from Codex `config.toml`.
pub(super) fn codex_registered_projects(codex_root: &Path, budget: &mut Budget) -> Vec<PathBuf> {
    let path = codex_root.join("config.toml");
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Vec::new(),
        Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            budget.read_error(error.kind());
            return Vec::new();
        }
    }
    if !budget.next() {
        return Vec::new();
    }
    let mut text = String::new();
    let read = fs::File::open(&path)
        .and_then(|file| file.take(CONFIG_LIMIT + 1).read_to_string(&mut text));
    if let Err(error) = read {
        budget.read_error(error.kind());
        return Vec::new();
    }
    if text.len() as u64 > CONFIG_LIMIT {
        budget.truncated = true;
        return Vec::new();
    }
    parse_codex_project_headers(&text)
}

pub(super) fn parse_codex_project_headers(text: &str) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in text.lines() {
        let line = raw.trim();
        let Some(rest) = line.strip_prefix("[projects.") else {
            continue;
        };
        let Some(end) = rest.rfind(']') else {
            continue;
        };
        let inner = rest[..end].trim();
        let parsed = if let Some(quoted) = inner.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        {
            unescape_toml_basic_string(quoted)
        } else {
            inner
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .map(str::to_owned)
        };
        if let Some(value) = parsed.filter(|v| !v.is_empty()) {
            let path = PathBuf::from(value);
            if path.is_absolute() && seen.insert(path.clone()) {
                roots.push(path);
            }
        }
    }
    roots
}

fn unescape_toml_basic_string(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next()? {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    Some(out)
}

fn newest_codex_state_db(codex_root: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(codex_root).ok()?;
    let mut best: Option<(u64, PathBuf)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(version) = name
            .strip_prefix("state_")
            .and_then(|rest| rest.strip_suffix(".sqlite"))
            .and_then(|digits| digits.parse::<u64>().ok())
        else {
            continue;
        };
        let path = entry.path();
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        if best.as_ref().is_none_or(|(best_v, _)| version > *best_v) {
            best = Some((version, path));
        }
    }
    best.map(|(_, path)| path)
}

fn is_codex_subagent_source(source: &str) -> bool {
    let lower = source.to_ascii_lowercase();
    lower.contains("subagent") || lower.contains("guardian_review")
}

pub(super) fn effective_codex_cwd(
    cwd: PathBuf,
    reassigned_root: Option<&Path>,
    home: &Path,
) -> PathBuf {
    let Some(root) = reassigned_root else {
        return cwd;
    };
    if !root.is_absolute() || filter::is_t3_owned_path(root, home) {
        return cwd;
    }
    if filter::is_reassignable_scratch_path(&cwd, home) {
        let resolved = fs::canonicalize(&cwd).unwrap_or_else(|_| cwd.clone());
        if !filter::is_t3_owned_path(&resolved, home) {
            return root.to_path_buf();
        }
    }
    cwd
}

/// Fast read-only Codex SQLite index reader (schema-tolerant across `state_*.sqlite` versions).
pub(super) fn load_codex_index(
    codex_root: &Path,
    imported: &BTreeSet<String>,
    home: &Path,
) -> CodexIndex {
    let mut index = CodexIndex::default();
    let Some(db_path) = newest_codex_state_db(codex_root) else {
        return index;
    };
    let Ok(conn) = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return index;
    };
    let _ = conn.busy_timeout(Duration::from_millis(100));

    let columns: BTreeSet<String> = conn
        .prepare("PRAGMA table_info(threads)")
        .ok()
        .and_then(|mut stmt| {
            stmt.query_map([], |row| row.get::<_, String>(1))
                .ok()
                .map(|rows| rows.filter_map(std::result::Result::ok).collect())
        })
        .unwrap_or_default();
    if !columns.contains("id") || !columns.contains("cwd") {
        return index;
    }

    let has_project_roots = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='project_roots'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .is_ok();
    let mut roots_by_project: BTreeMap<String, PathBuf> = BTreeMap::new();
    if has_project_roots {
        if let Ok(mut stmt) = conn
            .prepare("SELECT project_id, path FROM project_roots ORDER BY project_id, position ASC")
        {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            }) {
                for row in rows.flatten() {
                    let (project_id, path) = row;
                    let trimmed = path.trim();
                    if !trimmed.is_empty() {
                        roots_by_project
                            .entry(project_id)
                            .or_insert_with(|| PathBuf::from(trimmed));
                    }
                }
            }
        }
    }

    let ts_expr = match (
        columns.contains("recency_at_ms"),
        columns.contains("updated_at_ms"),
        columns.contains("updated_at"),
    ) {
        (true, true, true) => {
            "CASE WHEN coalesce(recency_at_ms, 0) > 0 THEN recency_at_ms \
             WHEN coalesce(updated_at_ms, 0) > 0 THEN updated_at_ms \
             ELSE coalesce(updated_at, 0) * 1000 END"
        }
        (false, true, true) => {
            "CASE WHEN coalesce(updated_at_ms, 0) > 0 THEN updated_at_ms \
             ELSE coalesce(updated_at, 0) * 1000 END"
        }
        (false, false, true) => "coalesce(updated_at, 0) * 1000",
        _ => "0",
    };
    let rollout_col = if columns.contains("rollout_path") {
        "rollout_path"
    } else {
        "''"
    };
    let source_col = if columns.contains("source") {
        "source"
    } else {
        "''"
    };
    let thread_source_col = if columns.contains("thread_source") {
        "coalesce(thread_source, '')"
    } else {
        "''"
    };
    let parent_col = if columns.contains("attached_thread_parent_id") {
        "coalesce(attached_thread_parent_id, '')"
    } else {
        "''"
    };
    let remote_col = if columns.contains("git_origin_url") {
        "git_origin_url"
    } else {
        "NULL"
    };
    let project_id_col = if columns.contains("project_id") {
        "project_id"
    } else {
        "NULL"
    };

    let sql = format!(
        "SELECT id, cwd, {ts_expr} AS last_ms, {rollout_col}, {source_col}, \
         {thread_source_col}, {parent_col}, {remote_col}, {project_id_col} \
         FROM threads ORDER BY last_ms DESC LIMIT ?1"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return index;
    };
    let Ok(rows) = stmt.query_map([CODEX_SQLITE_LIMIT as i64], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2).unwrap_or(0),
            row.get::<_, String>(3).unwrap_or_default(),
            row.get::<_, String>(4).unwrap_or_default(),
            row.get::<_, String>(5).unwrap_or_default(),
            row.get::<_, String>(6).unwrap_or_default(),
            row.get::<_, Option<String>>(7).unwrap_or(None),
            row.get::<_, Option<String>>(8).unwrap_or(None),
        ))
    }) else {
        return index;
    };

    for row in rows.flatten() {
        let (id, cwd_str, last_ms, rollout, source, thread_source, parent_id, remote, project_id) =
            row;
        let reassigned = project_id
            .as_deref()
            .and_then(|pid| roots_by_project.get(pid));
        if let Some(root) = reassigned {
            index
                .project_roots_by_thread
                .insert(id.clone(), root.clone());
        }
        index.seen_ids.insert(id.clone());
        if !rollout.is_empty() {
            let rollout_path = PathBuf::from(&rollout);
            index.seen_rollouts.insert(rollout_path.clone());
            if let Ok(canon) = fs::canonicalize(&rollout_path) {
                index.seen_rollouts.insert(canon);
            }
        }
        if imported.contains(&id) {
            continue;
        }
        let is_subagent = (!parent_id.is_empty() && parent_id != id)
            || is_codex_subagent_source(&thread_source)
            || is_codex_subagent_source(&source);
        if is_subagent {
            continue;
        }
        let trimmed = cwd_str.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cwd = effective_codex_cwd(
            PathBuf::from(trimmed),
            reassigned.map(PathBuf::as_path),
            home,
        );
        let last = u64::try_from(last_ms.max(0)).unwrap_or(0);
        index.records.push(Record {
            cwd,
            tool: Some("codex"),
            last,
            sessions: 1,
            days: active_days([last]),
            remote: remote.filter(|value| !value.trim().is_empty()),
            registered: false,
        });
    }
    index
}

fn pi_cwd(path: &Path, budget: &mut Budget) -> Option<PathBuf> {
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return None;
    }
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) => {
            budget.read_error(error.kind());
            return None;
        }
    };
    let mut reader = BufReader::new(file.take(16_384));
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => return None,
        Ok(_) => {}
        Err(error) => {
            budget.read_error(error.kind());
            return None;
        }
    }
    let record: Value = serde_json::from_str(&line).ok()?;
    if record["type"] != "session" {
        return None;
    }
    record["cwd"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Discovers projects from Pi coding agent sessions (`~/.pi/agent/sessions`).
pub(super) fn collect_pi(
    pi_root: &Path,
    copy_root: Option<&Path>,
    budget: &mut Budget,
) -> Vec<Record> {
    let mut records = Vec::new();
    let mut folders = budget.entries(pi_root, true, |entry| {
        entry.file_type().map(|kind| kind.is_dir())
    });
    folders.sort_by_key(|folder| std::cmp::Reverse(modified(&folder.path())));
    for folder in folders {
        if !budget.tick() {
            break;
        }
        let folder_path = folder.path();
        if copy_root.is_some_and(|copies| folder_path == copies || folder_path.starts_with(copies))
        {
            continue;
        }
        let mut files = budget.entries(&folder_path, false, |file| {
            if !file.path().extension().is_some_and(|ext| ext == "jsonl") {
                return Ok(false);
            }
            file.file_type().map(|kind| kind.is_file())
        });
        if files.is_empty() {
            continue;
        }
        files.sort_by_key(|file| std::cmp::Reverse(modified(&file.path())));
        let count = files.len();
        let days = active_days(files.iter().map(|file| modified(&file.path())));
        for file in files {
            if !budget.next() {
                break;
            }
            if let Some(cwd) = pi_cwd(&file.path(), budget) {
                records.push(Record {
                    cwd,
                    tool: Some("pi"),
                    last: modified(&file.path()),
                    sessions: count,
                    days,
                    remote: None,
                    registered: false,
                });
                break;
            }
        }
    }
    records
}
