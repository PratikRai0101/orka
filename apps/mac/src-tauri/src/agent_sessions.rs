//! Agents whose sessions Orka shares as snapshots, selected or automatic. The
//! agent keeps the original; Orka never writes or deletes its history.
use crate::db::{self, Result};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

pub(crate) const SOURCES: [&str; 3] = ["pi", "opencode", "antigravity"];

pub(crate) fn snapshot_source(source: impl PartialEq<&'static str>) -> bool {
    SOURCES.iter().any(|known| source == *known)
}

pub(crate) fn name(source: &str) -> &'static str {
    match source {
        "pi" => "Pi",
        "opencode" => "OpenCode",
        "antigravity" => "Antigravity",
        _ => "agent",
    }
}

/// Whether Orka reads tool calls from this source's sessions. It reads none
/// from OpenCode or Antigravity, so their copies never include or offer them.
pub(crate) fn reads_tool_calls(source: &str) -> bool {
    !matches!(source, "opencode" | "antigravity")
}

/// The service capability that accepts and validates this source's snapshots.
pub(crate) fn capability(source: &str) -> Option<&'static str> {
    match source {
        "pi" => Some("piSessions"),
        "opencode" => Some("openCodeSessions"),
        "antigravity" => Some("antigravitySessions"),
        _ => None,
    }
}

/// The error a queued snapshot reports while its service is too old. Sync
/// keeps these rows queued instead of failing the rest of the project.
pub(crate) fn service_upgrade(source: &str) -> Option<String> {
    capability(source).map(|_| {
        format!(
            "Update the Thencee service to share {} sessions. The selected snapshot is queued on this Mac.",
            name(source)
        )
    })
}

/// Stored capability errors from before the desktop rename still describe the same state.
pub(crate) fn current_service_upgrade_message(error: &str) -> std::borrow::Cow<'_, str> {
    if let Some(detail) = error.strip_prefix("Update the Orka service to ") {
        format!("Update the Thencee service to {detail}").into()
    } else {
        error.into()
    }
}

/// Whether a queued snapshot's error only asks for a newer service.
pub(crate) fn service_upgrade_error(error: &str) -> bool {
    SOURCES
        .iter()
        .any(|source| service_upgrade(source).is_some_and(|upgrade| upgrade == error))
}

pub(crate) fn supported(source: &str, capabilities: &Value) -> bool {
    capability(source).is_none_or(|key| capabilities[key] == 1)
}

/// Whether the service stores this session as it would be sent. A compact
/// OpenCode or Antigravity transcript also needs `assistantSources`: a service
/// without it answers that upload with a server error, which sync would treat
/// as an outage and hold every project for.
pub(crate) fn accepted(resource: &Value, capabilities: &Value) -> bool {
    accepts(
        resource["source"].as_str().unwrap_or(""),
        crate::team_compact_session::compact(resource),
        capabilities,
    )
}

fn accepts(source: &str, compact: bool, capabilities: &Value) -> bool {
    supported(source, capabilities)
        && (!matches!(source, "opencode" | "antigravity")
            || !compact
            || capabilities["assistantSources"] == 1)
}

/// Whether automatic sharing can send this source's sessions to a service with
/// these capabilities. Pi, OpenCode and Antigravity sessions are shared
/// automatically only as compact transcripts, so only to a service that
/// compacts team sessions; a full snapshot is shared only by hand.
fn automatic(source: &str, capabilities: &Value) -> bool {
    !snapshot_source(source)
        || (capabilities["teamCompactSessions"] == 1 && accepts(source, true, capabilities))
}

/// Whether the service stores a session queued by automatic sharing as sync
/// would send it. One it cannot store is dropped instead of sent: an older
/// service answers it with a server error, which would hold every project.
pub(crate) fn automatic_accepted(resource: &Value, capabilities: &Value) -> bool {
    automatic(resource["source"].as_str().unwrap_or(""), capabilities)
}

const SERVICE: &str = "automaticSessionService";

/// Remember what the service stores, as each sync learns it. A scan cannot ask
/// the service, and it queues an agent's sessions only once the service is
/// known to store them.
pub(crate) fn remember_service(
    db: &rusqlite::Connection,
    origin: &str,
    capabilities: &Value,
) -> Result<()> {
    if !capabilities.is_object() {
        return Ok(());
    }
    let mut stored = json!({});
    for key in SOURCES
        .iter()
        .filter_map(|source| capability(source))
        .chain(["teamCompactSessions", "assistantSources"])
    {
        stored[key] = json!(u8::from(capabilities[key] == 1));
    }
    let service = json!({"origin":origin,"capabilities":stored});
    if db::get(db, SERVICE)? != service {
        db::set(db, SERVICE, &service)?;
    }
    Ok(())
}

/// Whether automatic sharing includes this agent's sessions: only while the
/// configured service was last seen storing them. Until then they stay
/// private and unqueued.
pub(crate) fn shared_automatically(db: &rusqlite::Connection, source: &str) -> Result<bool> {
    let service = db::get(db, SERVICE)?;
    Ok(service["origin"] == db::get(db, "config")?["apiUrl"]
        && automatic(source, &service["capabilities"]))
}

/// The first record of a session file: Pi's session header, or the header Orka
/// writes for an OpenCode or Antigravity mirror.
pub(crate) fn header(path: &Path) -> Value {
    let Ok(file) = fs::File::open(path) else {
        return Value::Null;
    };
    let mut line = String::new();
    if BufReader::new(file.take(1024 * 1024))
        .read_line(&mut line)
        .is_err()
    {
        return Value::Null;
    }
    serde_json::from_str(&line).unwrap_or_default()
}

/// Whether an OpenCode session is a subagent's: OpenCode gives those a
/// parent, and lists only top-level sessions. Pi's subagents keep no session.
pub(crate) fn subagent(source: &str, header: &Value) -> bool {
    source == "opencode" && header["info"]["parentID"].is_string()
}

/// The most `contextSources` the service accepts for one resource
/// (`server/internal/server/permissions.go`); it refuses more with a 400.
pub(crate) const MAX_CONTEXT_SOURCES: usize = 100;

/// Where a Pi, OpenCode or Antigravity session's turns came from.
pub(crate) struct Lineage {
    /// The shared sessions it carries turns from. The service hides it from
    /// anyone who cannot read all of them, as it does for a copy it makes.
    pub(crate) sources: Vec<Value>,
    /// False when part of its history cannot be traced or, when `checks` was
    /// asked for, is a session automatic sharing may not publish. A session not
    /// yet shared is then shared only by hand.
    pub(crate) known: bool,
}

/// The lineage of a session: the shared session a copy or continuation was
/// opened from, the session the agent forked it from, and theirs in turn.
/// `checks` also decides whether automatic sharing may carry each of them,
/// which only an unpublished session's automatic share needs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lineage(
    db: &rusqlite::Connection,
    project: &Value,
    id: &str,
    source: &str,
    logical: &str,
    native_id: &str,
    header: &Value,
    checks: bool,
) -> Result<Lineage> {
    let mut walk = Walk {
        db,
        project,
        checks,
        lineage: Lineage {
            sources: Vec::new(),
            known: true,
        },
        seen: HashSet::from([id.to_owned(), format!("{source}:{native_id}")]),
    };
    walk.session(Some(id), source, Some(logical), native_id, header)?;
    Ok(walk.lineage)
}

struct Walk<'a> {
    db: &'a rusqlite::Connection,
    project: &'a Value,
    checks: bool,
    lineage: Lineage,
    seen: HashSet<String>,
}

impl Walk<'_> {
    fn add(&mut self, id: Value) {
        if !self.lineage.sources.contains(&id) {
            self.lineage.sources.push(id);
        }
    }

    fn cached(&self, id: &str) -> Result<Value> {
        Ok(
            db::rows(self.db, "SELECT value FROM resources WHERE id=?", &[&id])?
                .into_iter()
                .next()
                .unwrap_or(Value::Null),
        )
    }

    /// Something this session carries turns from, as this Mac has it. Once
    /// shared it is named, with what it carries in turn. Unless it is shared
    /// and still live, it must also be one automatic sharing may publish.
    fn carried(&mut self, id: &str, cached: &Value) -> Result<()> {
        let shared = cached["revision"]
            .as_u64()
            .is_some_and(|revision| revision > 0);
        if shared {
            self.add(json!(id));
            for known in cached["contextSources"].as_array().into_iter().flatten() {
                self.add(known.clone());
            }
        }
        let live = shared && cached["deleted"] != true && cached["access"]["mode"] != "hidden";
        let source = cached["source"].as_str().unwrap_or("");
        if self.checks
            && !live
            && !crate::indexer::may_share_automatically(self.db, self.project, id, source)?
        {
            self.lineage.known = false;
        }
        Ok(())
    }

    /// Whether this step is new. A long or circular history is not traced.
    fn visit(&mut self, key: String) -> bool {
        if self.seen.len() > 64 {
            self.lineage.known = false;
            return false;
        }
        self.seen.insert(key)
    }

    fn session(
        &mut self,
        id: Option<&str>,
        source: &str,
        logical: Option<&str>,
        native_id: &str,
        header: &Value,
    ) -> Result<()> {
        // Sources a continuation was opened with, as the session launcher and
        // handoffs record them, named as Codex and Claude sessions name them.
        // A session among them is one this session carries turns from.
        let project = self.project["id"].as_str().ok_or("Missing project")?;
        for known in crate::native::session_sources(self.db, project, native_id)?
            .as_array()
            .into_iter()
            .flatten()
        {
            self.add(known.clone());
            if let Some(id) = known.as_str() {
                let cached = self.cached(id)?;
                if cached["kind"] == "session" {
                    self.carried(id, &cached)?;
                }
            }
        }
        if let Some(id) = id {
            if let Some(parent) = crate::session_forks::info(self.db, id)?["parentId"].as_str() {
                self.resource(parent, None)?;
            }
        }
        // A handoff continues a session at `<agent>/forks/<parent>/...`.
        let parts = logical.unwrap_or("").split('/').collect::<Vec<_>>();
        if parts.len() == 5 && parts[1] == "forks" && uuid::Uuid::parse_str(parts[2]).is_ok() {
            self.resource(parts[2], None)?;
        }
        match source {
            "opencode" => {
                if let Some(parent) = header["info"]["fork"]["sessionID"].as_str() {
                    let path =
                        crate::opencode_sessions::directory()?.join(format!("{parent}.jsonl"));
                    self.native(source, parent, &path)?;
                }
            }
            "pi" => {
                if let Some(parent) = header["parentSession"].as_str() {
                    let path = Path::new(parent);
                    if path.starts_with(crate::pi_sessions::copy_directory()?) {
                        self.lineage.known = false;
                    }
                    let parent = self::header(path);
                    match parent["id"]
                        .as_str()
                        .filter(|_| parent["type"] == "session")
                    {
                        Some(id) => self.native(source, id, path)?,
                        None => self.lineage.known = false,
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// A session the agent forked this one from.
    fn native(&mut self, source: &str, native_id: &str, path: &Path) -> Result<()> {
        if !self.visit(format!("{source}:{native_id}")) {
            return Ok(());
        }
        let project = self.project["id"].as_str().ok_or("Missing project")?;
        let bound = db::rows(
            self.db,
            "SELECT value FROM bindings WHERE project=? AND json_extract(value,'$.nativeId')=? AND json_extract(value,'$.base.source')=?",
            &[&project, &native_id, &source],
        )?;
        if let Some(id) = bound
            .first()
            .and_then(|binding| binding["base"]["resourceId"].as_str())
        {
            return self.resource(id, Some(path));
        }
        let header = self::header(path);
        if header.is_null() {
            self.lineage.known = false;
            return Ok(());
        }
        // A session of this Mac that was never shared, at the path and
        // identity a scan gives it. Only one a scan of this project would
        // share itself may be carried.
        let logical =
            crate::indexer::agent_session_logical(self.db, self.project, source, native_id, path)?;
        let id =
            crate::indexer::agent_session_id(self.db, self.project, source, native_id, &logical)?;
        if self.checks
            && (!self.in_project(source, path)?
                || !crate::indexer::may_share_automatically(self.db, self.project, &id, source)?)
        {
            self.lineage.known = false;
        }
        self.session(Some(&id), source, Some(&logical), native_id, &header)
    }

    /// Whether a session file belongs to this project's connected folder or
    /// its worktrees, as the scan decides it.
    fn in_project(&self, source: &str, path: &Path) -> Result<bool> {
        let Some(root) = self.project["path"]
            .as_str()
            .and_then(|root| Path::new(root).canonicalize().ok())
        else {
            return Ok(false);
        };
        let sources = crate::worktrees::session_sources(self.db, self.project)?;
        let home = crate::worktrees::home()?;
        let scope =
            crate::worktrees::SessionScope::new(self.db, self.project, &root, &sources, &home)?
                .read_only();
        Ok(scope.holds_session(source, path)? == Some(true))
    }

    /// A session resource this one carries turns from.
    fn resource(&mut self, id: &str, path: Option<&Path>) -> Result<()> {
        if !self.visit(id.to_owned()) {
            return Ok(());
        }
        let cached = self.cached(id)?;
        let binding = crate::indexer::binding(self.db, id)?;
        if crate::pi_sessions::is_private_copy(&binding) {
            // A private copy carries the shared session it was opened from.
            self.lineage.known = false;
            if let Some(origin) = binding["piCopyOrigin"].as_str() {
                self.resource(origin, None)?;
            }
            return Ok(());
        }
        if cached.is_null() {
            // Not cached here, so it cannot be named as a source.
            self.lineage.known = false;
            return Ok(());
        }
        self.carried(id, &cached)?;
        // A session of this Mac also carries its own lineage, which a revision
        // shared before Orka recorded it may lack.
        let Some(native_id) = binding["nativeId"].as_str() else {
            return Ok(());
        };
        let source = cached["source"].as_str().unwrap_or("");
        let own = binding["paths"][0].as_str().map(PathBuf::from);
        let path = own.as_deref().or(path);
        let header = path.map(self::header).unwrap_or_default();
        self.session(
            Some(id),
            source,
            cached["logicalPath"].as_str(),
            native_id,
            &header,
        )
    }
}

#[test]
fn snapshot_sources_need_their_service_capability() {
    assert!(snapshot_source("pi") && snapshot_source("opencode") && snapshot_source("antigravity"));
    assert!(!snapshot_source("codex") && !snapshot_source("claude"));
    let pi = serde_json::json!({"piSessions": 1});
    assert!(supported("pi", &pi) && supported("codex", &pi));
    assert!(!supported("opencode", &pi) && !supported("antigravity", &pi));
    assert!(supported(
        "antigravity",
        &serde_json::json!({"antigravitySessions": 1})
    ));
    assert!(supported(
        "opencode",
        &serde_json::json!({"openCodeSessions": 1})
    ));
}

#[test]
fn compact_opencode_and_antigravity_sessions_also_need_assistant_sources() {
    use serde_json::json;
    let sources = json!({"piSessions": 1, "openCodeSessions": 1, "antigravitySessions": 1});
    let mut every = sources.clone();
    every["assistantSources"] = json!(1);
    for source in ["codex", "claude", "pi", "opencode", "antigravity"] {
        let full = json!({"source": source});
        let compact = json!({"source": source, "sessionFormat": "orka-transcript-v1"});
        assert!(accepted(&full, &sources), "{source}");
        assert_eq!(
            accepted(&compact, &sources),
            !matches!(source, "opencode" | "antigravity"),
            "{source}"
        );
        assert!(accepted(&compact, &every), "{source}");
        // `assistantSources` does not replace the source's own capability.
        assert_eq!(
            accepted(&compact, &json!({"assistantSources": 1})),
            !snapshot_source(source),
            "{source}"
        );
    }
}

#[test]
fn automatic_sharing_sends_agent_sessions_only_to_a_service_that_compacts_them() {
    let sends = |source: &str, capabilities: Value| {
        automatic_accepted(&json!({"source": source}), &capabilities)
    };
    for source in ["codex", "claude"] {
        assert!(sends(source, json!({})), "{source}");
    }
    for source in SOURCES {
        let key = capability(source).unwrap();
        let mut own = json!({"assistantSources": 1});
        own[key] = json!(1);
        let mut compact = json!({"teamCompactSessions": 1});
        compact[key] = json!(1);
        let mut every = own.clone();
        every["teamCompactSessions"] = json!(1);
        // A service that keeps only full snapshots gets none automatically.
        assert!(!sends(source, own), "{source}");
        assert_eq!(sends(source, compact), source == "pi", "{source}");
        assert!(sends(source, every), "{source}");
        assert!(!sends(
            source,
            json!({"teamCompactSessions": 1, "assistantSources": 1})
        ));
    }
}
