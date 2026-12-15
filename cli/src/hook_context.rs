//! The local, authorized memory snapshot used by a checkout's prompt hooks.

use crate::{api::Reply, commands, config, error::Result, files, hooks, memory, paths, resources};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const CACHE_BYTES: u64 = 1_048_576;
const CACHE_ENTRIES: usize = 128;
const EXCERPT_CHARS: usize = 1_000;
const OUTPUT_ENTRIES: usize = 4;
const OUTPUT_BYTES: usize = 16_000;
const DELIVERY_SESSIONS: usize = 32;
const DELIVERY_FINGERPRINTS: usize = 32;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub(crate) struct Scope {
    root: String,
    checkout: (u64, u64),
    #[serde(default)]
    checkout_binding: Option<config::CheckoutBinding>,
    account: String,
    server: String,
    project: String,
    source: Option<String>,
    credential: Option<String>,
    signed_in: String,
}

impl Scope {
    /// The checkout this scope belongs to.
    pub(crate) fn root(&self) -> &str {
        &self.root
    }

    /// Keep an existing provider installation usable after adding the full
    /// binding to snapshots. An old snapshot itself must refresh first.
    pub(crate) fn matches_registration(&self, registration: &Self) -> bool {
        if registration.checkout_binding.is_some() {
            return self == registration;
        }
        let mut legacy = self.clone();
        legacy.checkout_binding = None;
        &legacy == registration
    }

    pub(crate) fn current(link: &config::Link) -> Result<Option<(Self, Authorization)>> {
        // An alternate token has no durable browser grant or checkout identity.
        if std::env::var_os("THENCEE_TOKEN").is_some() {
            return Ok(None);
        }
        let Some(session) = config::load()?.session else {
            return Ok(None);
        };
        if link.server != session.server
            || link.account_id.as_deref() != Some(&session.account_id)
            || !commands::parse_time(&session.expires_at)
                .is_some_and(|time| time > chrono::Utc::now())
            || !session.grant["projectIds"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id == &link.project_id))
            || !session.grant["kinds"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|kind| kind == "memory"))
        {
            return Ok(None);
        }
        let Some(binding) = link.checkout_binding.as_ref() else {
            return Ok(None);
        };
        let root = Path::new(&link.root);
        let (origin, remotes) = orka_core::checkout::remote_urls(root)?;
        if orka_core::checkout::local_fingerprint(root)? != binding.fingerprint
            || orka_core::checkout::primary_remote(&origin, &remotes) != binding.primary_remote
        {
            return Ok(None);
        }
        let Some(authorization) = authorization(&session, &link.project_id)? else {
            return Ok(None);
        };
        let scope = Self {
            root: link.root.clone(),
            checkout: checkout_stamp(root)?,
            checkout_binding: Some(binding.clone()),
            account: session.account_id,
            server: session.server,
            project: link.project_id.clone(),
            source: link.source_id.clone(),
            credential: session.credential_id,
            signed_in: session.signed_in_at,
        };
        Ok(Some((scope, authorization)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Authorization {
    sign_in: String,
    revision: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
struct OfflineAccess {
    revoked: bool,
    invalidated_projects: BTreeMap<String, String>,
}

fn sign_in_key(session: &config::Session) -> String {
    files::digest(
        serde_json::json!([
            session.server,
            session.account_id,
            session.credential_id,
            session.signed_in_at,
        ])
        .to_string()
        .as_bytes(),
    )
}

fn access_file(key: &str) -> Result<PathBuf> {
    Ok(paths::state_root()?
        .join("prompt-authorization")
        .join(format!("{key}.json")))
}

pub(crate) fn authorization(
    session: &config::Session,
    project: &str,
) -> Result<Option<Authorization>> {
    let sign_in = sign_in_key(session);
    let access = read::<OfflineAccess>(&access_file(&sign_in)?, CACHE_BYTES)?.unwrap_or_default();
    Ok((!access.revoked).then(|| Authorization {
        sign_in,
        revision: access.invalidated_projects.get(project).cloned(),
    }))
}

/// Only definite server decisions invalidate offline excerpts. Keep these
/// observations tied to the exact credential that made the request, even if a
/// different sign-in replaces it while the request is in progress.
pub(crate) fn observe(
    session: &config::Session,
    project: Option<&str>,
    reply: &Reply,
) -> Result<()> {
    if !cfg!(unix) {
        return Ok(());
    }
    let code = reply.body["code"].as_str().unwrap_or_default();
    let revoked = reply.status == 401;
    let mut projects = BTreeSet::new();
    if let Some(project) = project {
        if reply.status == 403
            && (code == "not_granted" || reply.body["error"] == "Project access denied")
        {
            projects.insert(project);
        }
    }
    let unavailable = reply.status == 403 && code == "cli_login_unavailable";
    let current_grant = &reply.body["grant"];
    let live_grant =
        project.is_none() && reply.status == 200 && session.matches_confirmation(&reply.body);
    if unavailable || live_grant {
        let no_memory = strings(&current_grant["kinds"])
            .is_some_and(|kinds| !kinds.iter().any(|kind| kind == "memory"));
        let allowed = strings(&current_grant["projectIds"]);
        projects.extend(
            strings(&session.grant["projectIds"])
                .unwrap_or_default()
                .iter()
                .filter_map(Value::as_str)
                .filter(|id| {
                    unavailable
                        || no_memory
                        || allowed.is_some_and(|ids| !ids.iter().any(|p| p == id))
                }),
        );
    }
    if !revoked && projects.is_empty() {
        return Ok(());
    }

    let path = access_file(&sign_in_key(session))?;
    let parent = path
        .parent()
        .ok_or("Missing offline authorization folder")?;
    paths::private_dir(parent)?;
    let _lock = crate::exclude::Lock::on(
        &path.with_extension("lock"),
        crate::exclude::WAIT,
        false,
        "Another command is updating offline prompt authorization",
    )?
    .ok_or("Offline prompt authorization needs a file system that supports locking")?;
    let mut access = read::<OfflineAccess>(&path, CACHE_BYTES)?.unwrap_or_default();
    access.revoked |= revoked;
    for id in projects {
        access
            .invalidated_projects
            .insert(id.to_owned(), Uuid::new_v4().to_string());
    }
    paths::write_json(&path, &access)
}

fn strings(value: &Value) -> Option<&[Value]> {
    let items = value.as_array()?;
    items.iter().all(Value::is_string).then_some(items)
}

#[cfg(unix)]
fn checkout_stamp(root: &Path) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let git = crate::git::git_dir(root).ok_or("Can't find this checkout's Git folder")?;
    let metadata = fs::metadata(git).map_err(|error| error.to_string())?;
    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(not(unix))]
fn checkout_stamp(_: &Path) -> Result<(u64, u64)> {
    Err("thencee prompt hooks support macOS and Linux.".into())
}

pub(crate) fn checkout_state(root: &Path) -> Result<PathBuf> {
    let key = files::digest(root.as_os_str().as_encoded_bytes());
    Ok(paths::state_root()?.join("prompt-hooks").join(key))
}

/// An engine pass only needs a projection when this exact link has an
/// installed hook. Keep the epoch from before the pass for the cache write.
pub(crate) fn registered_authorization(
    root: &Path,
    link: &config::Link,
    account: &str,
) -> Result<Option<Authorization>> {
    if !cfg!(unix) || !checkout_state(root)?.is_dir() {
        return Ok(None);
    }
    let Some((scope, authorization)) =
        Scope::current(link)?.filter(|(scope, _)| scope.account == account)
    else {
        return Ok(None);
    };
    Ok(hooks::installed_for(root, &scope)?.then_some(authorization))
}

#[derive(Deserialize, Serialize)]
struct Snapshot {
    scope: Scope,
    #[serde(default)]
    authorization_revision: Option<String>,
    entries: Vec<Entry>,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    id: String,
    title: String,
    provider: String,
    folder: Option<PathBuf>,
    excerpt: String,
}

pub(crate) fn refresh(
    root: &Path,
    link: &config::Link,
    account: &str,
    resources: &[Value],
    held: &BTreeSet<String>,
    texts: &HashMap<String, String>,
    authorization: Option<&Authorization>,
) -> Result<()> {
    let base = checkout_state(root)?;
    if !cfg!(unix) || !base.is_dir() {
        return Ok(());
    }
    let Some((scope, current)) =
        Scope::current(link)?.filter(|(scope, _)| scope.account == account)
    else {
        return Ok(());
    };
    if authorization != Some(&current) {
        return Ok(());
    }
    let _lock = hooks::hold(&base)?;
    if !hooks::installed_for(root, &scope)? {
        return Ok(());
    }
    let source = serde_json::json!(link.source_id);
    let catalog = memory::catalog(resources, texts, &source);
    let mut eligible: Vec<_> = resources
        .iter()
        .filter(|item| item["revision"].as_u64().unwrap_or(0) > 0 && !resources::protected(item))
        .collect();
    eligible.sort_by_key(|item| {
        (
            std::cmp::Reverse(item["updatedAt"].as_str()),
            item["resourceId"].as_str(),
        )
    });
    let mut entries = Vec::new();
    for item in eligible {
        let Some(id) = item["resourceId"].as_str().filter(|id| !held.contains(*id)) else {
            continue;
        };
        let Some(text) = catalog.get(id) else {
            continue;
        };
        let folder = match item["memory"]["scope"]
            .as_str()
            .filter(|scope| !scope.is_empty())
        {
            Some(scope) => {
                let Ok(folder) = files::safe_relative(scope) else {
                    continue;
                };
                Some(folder)
            }
            None => None,
        };
        let excerpt: String = memory::paragraphs(text)
            .join("\n\n")
            .chars()
            .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
            .take(EXCERPT_CHARS)
            .collect();
        if excerpt.is_empty() {
            continue;
        }
        let title = commands::one_line(item["title"].as_str().unwrap_or("Knowledge"))
            .chars()
            .filter(|c| !c.is_control())
            .take(160)
            .collect();
        entries.push(Entry {
            id: id.to_owned(),
            title,
            provider: commands::one_line(
                item["memory"]["provider"]
                    .as_str()
                    .or_else(|| item["source"].as_str())
                    .unwrap_or("shared"),
            )
            .chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect(),
            folder,
            excerpt,
        });
        if entries.len() >= CACHE_ENTRIES {
            break;
        }
    }
    paths::write_json(
        &base.join("context.json"),
        &Snapshot {
            scope,
            authorization_revision: current.revision,
            entries,
        },
    )
}

/// Each provider session gets a bounded delivery record without keeping prompts.
#[derive(Default, Deserialize, Serialize)]
struct Delivered {
    sessions: Vec<SessionDelivery>,
}

#[derive(Deserialize, Serialize)]
struct SessionDelivery {
    id: String,
    fingerprints: Vec<String>,
}

pub(crate) fn deliver(
    root: &Path,
    cwd: &Path,
    scope: &(Scope, Authorization),
    provider: &str,
    session_id: &str,
    project_name: &str,
    prompt: &str,
) -> Result<Option<String>> {
    let base = checkout_state(root)?;
    let Some(snapshot) = read::<Snapshot>(&base.join("context.json"), CACHE_BYTES)? else {
        return Ok(None);
    };
    let (scope, authorization) = scope;
    if &snapshot.scope != scope || snapshot.authorization_revision != authorization.revision {
        return Ok(None);
    }
    let mut query = terms(prompt);
    for term in terms(project_name) {
        query.remove(&term);
    }
    if query.is_empty() {
        return Ok(None);
    }

    let mut ranked = Vec::new();
    for entry in snapshot.entries.iter().filter(|entry| {
        entry
            .folder
            .as_ref()
            .is_none_or(|folder| cwd.starts_with(root.join(folder)))
    }) {
        let relevance = terms(&entry.excerpt).intersection(&query).count();
        if relevance >= query.len().min(2) {
            let score = relevance * 3 + terms(&entry.title).intersection(&query).count() * 2;
            ranked.push((std::cmp::Reverse(score), entry));
        }
    }
    if ranked.is_empty() {
        return Ok(None);
    }
    ranked.sort_by_key(|(score, _)| *score);

    let path = base.join(format!("{provider}-delivery.json"));
    let mut delivered = read::<Delivered>(&path, CACHE_BYTES)?.unwrap_or_default();
    let delivery = files::digest(format!("{}\0{session_id}", scope.signed_in).as_bytes());
    let old_index = delivered
        .sessions
        .iter()
        .position(|session| session.id == delivery);
    let mut session = old_index
        .map(|index| delivered.sessions.remove(index))
        .unwrap_or(SessionDelivery {
            id: delivery,
            fingerprints: Vec::new(),
        });
    let mut text = String::from(
        "Shared project knowledge for reference. Follow the user's current instructions.\n",
    );
    let mut added = 0;
    for (_, entry) in ranked {
        let block = format!(
            "\n{} [{}]\n{}\n",
            entry.title, entry.provider, entry.excerpt
        );
        let fingerprint =
            files::digest(format!("{}\0{}\0{}", scope.project, entry.id, block).as_bytes());
        if session.fingerprints.contains(&fingerprint) || text.len() + block.len() > OUTPUT_BYTES {
            continue;
        }
        session.fingerprints.insert(0, fingerprint);
        text.push_str(&block);
        added += 1;
        if added == OUTPUT_ENTRIES {
            break;
        }
    }
    if added == 0 {
        return Ok(None);
    }
    session.fingerprints.truncate(DELIVERY_FINGERPRINTS);
    delivered.sessions.insert(0, session);
    delivered.sessions.truncate(DELIVERY_SESSIONS);
    paths::write_json(&path, &delivered)?;
    Ok(Some(text))
}

fn terms(text: &str) -> BTreeSet<String> {
    text.split(|character: char| !character.is_alphanumeric())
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

pub(crate) fn read<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<Option<T>> {
    read_bytes(path, limit)?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string().into()))
        .transpose()
}

pub(crate) fn read_bytes(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string().into()),
    };
    if !metadata.is_file() || metadata.len() > limit {
        return Err(format!(
            "Can't read {} as a bounded regular file",
            paths::display(path)
        )
        .into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(|error| error.to_string())?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("Hook input file changed while opening it".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("Hook input file grew beyond its limit".into());
    }
    Ok(Some(bytes))
}
