//! Antigravity keeps each conversation as protobuf steps in its own SQLite
//! file. Orka opens those files read-only, decodes the user inputs, replies and
//! tool calls it understands into JSON records, and mirrors each conversation
//! as one JSONL snapshot the session indexer reads like a file transcript.
//! Mirrors are readable and shareable; they cannot be resumed in Antigravity.
use crate::{
    compat,
    db::{self, Result},
    scan_cache::FileStamp,
};
use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

/// Step types that carry the conversation itself.
const USER_INPUT: i64 = 14;
const PLANNER_RESPONSE: i64 = 15;

/// Orka-owned mirror, one `<conversation id>.jsonl` per conversation.
pub(crate) fn directory() -> Result<PathBuf> {
    Ok(db::root()?.join("antigravity-conversations"))
}

/// The app, CLI and IDE each keep their own data folder and summaries index.
pub(crate) fn homes() -> Result<Vec<(PathBuf, &'static str)>> {
    let gemini = db::home()?.join(".gemini");
    Ok(vec![
        (gemini.join("antigravity"), "app"),
        (gemini.join("antigravity-cli"), "cli"),
        (gemini.join("antigravity-ide"), "ide"),
    ])
}

fn surface(data_dir: &str) -> Option<&'static str> {
    match data_dir {
        "antigravity" => Some("app"),
        "antigravity-cli" => Some("cli"),
        "antigravity-ide" => Some("ide"),
        _ => None,
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut sidecar = path.as_os_str().to_owned();
    sidecar.push(suffix);
    sidecar.into()
}

fn database_stamp(path: &Path) -> Result<Option<FileStamp>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            let stamp = regular_file_stamp(&metadata)?;
            #[cfg(windows)]
            let stamp = stamp_with_identity(stamp, compat::path_identity(path, &metadata))?;
            Ok(Some(stamp))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn regular_file_stamp(metadata: &fs::Metadata) -> Result<FileStamp> {
    FileStamp::from_metadata(metadata)
        .ok_or_else(|| "Antigravity data is not a regular file".into())
}

#[cfg(windows)]
fn stamp_with_identity(
    mut stamp: FileStamp,
    identity: std::io::Result<(u64, u64)>,
) -> Result<FileStamp> {
    (stamp.device, stamp.inode) = identity.map_err(|error| error.to_string())?;
    Ok(stamp)
}

fn open_database_file(source: &Path, stamp: &FileStamp) -> Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(source).map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    let opened = regular_file_stamp(&metadata)?;
    #[cfg(windows)]
    let opened = stamp_with_identity(opened, compat::opened_identity(&file, &metadata))?;
    if &opened != stamp {
        return Err("Antigravity data changed while preparing a read".into());
    }
    Ok(file)
}

fn copy_database_file(source: &Path, destination: &Path, stamp: &FileStamp) -> Result<()> {
    let mut file = open_database_file(source, stamp)?.take(stamp.length.saturating_add(1));
    let mut copy = fs::File::create(destination).map_err(|e| e.to_string())?;
    if std::io::copy(&mut file, &mut copy).map_err(|e| e.to_string())? != stamp.length {
        return Err("Antigravity data changed while preparing a read".into());
    }
    Ok(())
}

fn check_rollback_journal(path: &Path, stamp: &FileStamp) -> Result<()> {
    if stamp.length == 0 {
        return Ok(());
    }
    // SQLite leaves zeroed headers in settled PERSIST journals. A nonzero
    // header can require rollback recovery, so retry after the source settles.
    let mut header = [0; 8];
    open_database_file(path, stamp)?
        .read_exact(&mut header)
        .map_err(|e| e.to_string())?;
    if header != [0; 8] {
        return Err("Antigravity is writing its database; try refreshing again".into());
    }
    Ok(())
}

/// SQLite can create WAL shared-memory files even for read-only connections.
/// Open a private copy so sidecars stay outside the provider store. Discard
/// copies that changed during the read or may require rollback recovery.
fn read_only(path: &Path) -> Result<(tempfile::TempDir, rusqlite::Connection)> {
    let wal = sidecar(path, "-wal");
    let journal = sidecar(path, "-journal");
    let stamp = database_stamp(path)?.ok_or("Antigravity data unavailable")?;
    let wal_stamp = database_stamp(&wal)?;
    let journal_stamp = database_stamp(&journal)?;
    if let Some(journal_stamp) = &journal_stamp {
        check_rollback_journal(&journal, journal_stamp)?;
    }
    #[cfg(windows)]
    let staging = {
        // Keep copies and SQLite sidecars under the Windows user's profile ACL.
        let root = dirs::data_local_dir().ok_or("Application data unavailable")?;
        tempfile::tempdir_in(root)
    };
    #[cfg(not(windows))]
    let staging = tempfile::tempdir();
    let staging = staging.map_err(|error| error.to_string())?;
    compat::set_permissions_owner_rwx(staging.path())?;
    let snapshot = staging.path().join("conversation.db");
    copy_database_file(path, &snapshot, &stamp)?;
    if let Some(wal_stamp) = &wal_stamp {
        copy_database_file(&wal, &sidecar(&snapshot, "-wal"), wal_stamp)?;
    }
    if database_stamp(path)? != Some(stamp)
        || database_stamp(&wal)? != wal_stamp
        || database_stamp(&journal)? != journal_stamp
    {
        return Err("Antigravity data changed while preparing a read".into());
    }

    let db = rusqlite::Connection::open_with_flags(
        // macOS may put this private directory below the /var symlink.
        snapshot.canonicalize().map_err(|e| e.to_string())?,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX
            | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|e| e.to_string())?;
    db.busy_timeout(std::time::Duration::from_millis(250))
        .map_err(|e| e.to_string())?;
    Ok((staging, db))
}

/// Minimal protobuf reader: the length-delimited fields of one message.
/// Returns None when the bytes are not a well-formed message.
fn fields(bytes: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    fn varint(bytes: &[u8], at: &mut usize) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *bytes.get(*at)?;
            *at += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let key = varint(bytes, &mut at)?;
        let (field, wire) = (key >> 3, key & 7);
        if field == 0 {
            return None;
        }
        match wire {
            0 => {
                varint(bytes, &mut at)?;
            }
            1 => at = at.checked_add(8).filter(|end| *end <= bytes.len())?,
            5 => at = at.checked_add(4).filter(|end| *end <= bytes.len())?,
            2 => {
                let len = usize::try_from(varint(bytes, &mut at)?).ok()?;
                let end = at.checked_add(len).filter(|end| *end <= bytes.len())?;
                out.push((field, &bytes[at..end]));
                at = end;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The first length-delimited value at a field path.
fn path<'a>(bytes: &'a [u8], keys: &[u64]) -> Option<&'a [u8]> {
    let (first, rest) = keys.split_first()?;
    let value = fields(bytes)?
        .into_iter()
        .find(|(field, _)| field == first)?
        .1;
    if rest.is_empty() {
        Some(value)
    } else {
        path(value, rest)
    }
}

fn text(bytes: &[u8], keys: &[u64]) -> Option<String> {
    path(bytes, keys)
        .and_then(|value| std::str::from_utf8(value).ok())
        .map(str::to_owned)
        .filter(|value| !value.trim().is_empty())
}

/// One decoded step, or None for steps that are not part of the readable
/// conversation (checkpoints, previews, browser state and so on).
pub(crate) fn step(index: i64, kind: i64, payload: &[u8]) -> Option<Value> {
    let mut record = Map::new();
    record.insert("type".into(), json!("antigravity.step"));
    record.insert("index".into(), json!(index));
    record.insert("stepType".into(), json!(kind));
    match kind {
        USER_INPUT => {
            record.insert("role".into(), json!("user"));
            record.insert("text".into(), json!(text(payload, &[19, 2])?));
        }
        PLANNER_RESPONSE => {
            record.insert("role".into(), json!("assistant"));
            let reply = text(payload, &[20, 1]);
            let thinking = text(payload, &[20, 3]);
            if reply.is_none() && thinking.is_none() {
                return None;
            }
            if let Some(reply) = reply {
                record.insert("text".into(), json!(reply));
            }
            if let Some(thinking) = thinking {
                record.insert("thinking".into(), json!(thinking));
            }
        }
        _ => {
            let name = text(payload, &[5, 4, 2])?;
            record.insert("role".into(), json!("tool"));
            record.insert(
                "tool".into(),
                json!({"name": name, "arguments": text(payload, &[5, 4, 3]).unwrap_or_default()}),
            );
        }
    }
    Some(Value::Object(record))
}

#[derive(Debug, PartialEq)]
pub(crate) struct Conversation {
    pub id: String,
    pub cwd: PathBuf,
    pub surface: &'static str,
    pub title: Option<String>,
    pub file: PathBuf,
}

fn workspace(uris: &str, raw: Option<&[u8]>) -> Option<PathBuf> {
    let listed = serde_json::from_str::<Vec<String>>(uris)
        .ok()
        .and_then(|uris| uris.into_iter().next())
        .or_else(|| raw.and_then(|raw| text(raw, &[9, 1])))?;
    let path = reqwest::Url::parse(&listed).ok()?.to_file_path().ok()?;
    (path.is_absolute()
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir))
    .then_some(path)
}

/// Top-level conversations listed by every Antigravity summaries index. The
/// indexes do not always agree on which surface owns a conversation, so each
/// one is attributed to the data folder that actually holds its step file.
fn conversations(unresolved: &mut HashSet<String>) -> Result<Vec<Conversation>> {
    let homes = homes()?;
    let mut found = HashMap::new();
    for (home, _) in &homes {
        let index = home.join("conversation_summaries.db");
        match fs::symlink_metadata(&index) {
            Ok(meta) if meta.is_file() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            _ => return Err("Antigravity summaries unavailable".into()),
        }
        let (_staging, db) = read_only(&index)?;
        let mut statement = db
            .prepare(
                "SELECT conversation_id,title,workspace_uris,app_data_dir,raw_summary FROM conversation_summaries WHERE COALESCE(parent_conversation_id,'')='' AND COALESCE(nesting_depth,0)=0",
            )
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<Vec<u8>>>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, title, uris, data_dir, raw) = row.map_err(|e| e.to_string())?;
            let Ok(uuid) = uuid::Uuid::parse_str(&id) else {
                continue;
            };
            let id = uuid.hyphenated().to_string();
            if found.contains_key(&id) {
                continue;
            }
            let named = data_dir.as_deref().and_then(surface);
            let owner = homes
                .iter()
                .filter(|(_, surface)| Some(*surface) == named)
                .chain(homes.iter().filter(|(path, _)| path == home))
                .chain(homes.iter())
                .map(|(path, surface)| {
                    (
                        path.join("conversations").join(format!("{id}.db")),
                        *surface,
                    )
                })
                .find(|(file, _)| fs::symlink_metadata(file).is_ok_and(|meta| meta.is_file()));
            let (Some((file, surface)), Some(cwd)) = (
                owner,
                workspace(uris.as_deref().unwrap_or_default(), raw.as_deref()),
            ) else {
                unresolved.insert(id);
                continue;
            };
            let title = title
                .filter(|title| !title.trim().is_empty())
                .or_else(|| raw.as_deref().and_then(|raw| text(raw, &[1])));
            found.insert(
                id.clone(),
                Conversation {
                    id,
                    cwd,
                    surface,
                    title,
                    file,
                },
            );
        }
    }
    let mut conversations: Vec<_> = found.into_values().collect();
    conversations.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(conversations)
}

/// Snapshot records for one conversation, read from its step file.
pub(crate) fn records(conversation: &Conversation) -> Result<Vec<Value>> {
    let (_staging, db) = read_only(&conversation.file)?;
    let mut header = json!({
        "type": "antigravity.conversation",
        "version": 1,
        "id": conversation.id,
        "cwd": conversation.cwd,
        "surface": conversation.surface,
    });
    if let Some(title) = &conversation.title {
        header["title"] = json!(title);
    }
    let mut records = vec![header];
    let mut statement = db
        .prepare("SELECT idx,step_type,step_payload FROM steps ORDER BY idx")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<Vec<u8>>>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (index, kind, payload) = row.map_err(|e| e.to_string())?;
        let Some(payload) = payload else {
            if matches!(kind, USER_INPUT | PLANNER_RESPONSE) {
                return Err("Incomplete Antigravity conversation step".into());
            }
            continue;
        };
        let decoded = fields(&payload).ok_or("Unreadable Antigravity step")?;
        let envelope = match kind {
            USER_INPUT => Some(19),
            PLANNER_RESPONSE => Some(20),
            _ => None,
        };
        if envelope
            .and_then(|key| decoded.iter().find(|(field, _)| *field == key))
            .is_some_and(|(_, content)| fields(content).is_none())
        {
            return Err("Unreadable Antigravity conversation step".into());
        }
        if let Some(record) = step(index, kind, &payload) {
            records.push(record);
        }
    }
    crate::native::session_info("antigravity", &records)?;
    Ok(records)
}

/// Changes whenever Antigravity writes the conversation's step file.
fn fingerprint(file: &Path) -> Value {
    let state = |path: &Path| {
        fs::metadata(path).ok().map(|meta| {
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|time| time.as_nanos().to_string());
            json!([meta.len(), modified])
        })
    };
    json!([state(file), state(&sidecar(file, "-wal"))])
}

fn mirrored_cwd(path: &Path) -> Option<PathBuf> {
    let file = fs::File::open(path).ok()?;
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(file), &mut line).ok()?;
    let header: Value = serde_json::from_str(&line).ok()?;
    crate::native::session_cwd("antigravity", std::slice::from_ref(&header)).ok()
}

fn ensure_directory(directory: &Path) -> Result<()> {
    if let Ok(metadata) = fs::symlink_metadata(directory) {
        if !metadata.is_dir() {
            return Err("Antigravity conversation mirror is not a folder".into());
        }
        #[cfg(windows)]
        if crate::windows_platform::is_reparse_point(&metadata) {
            return Err("Antigravity conversation mirror cannot use a reparse point".into());
        }
    }
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    compat::set_permissions_owner_rwx(directory)
}

/// Bring the mirror up to date for conversations whose workspace `relevant`
/// accepts. Unchanged step files are not decoded again. Conversations that
/// Antigravity no longer lists leave the mirror; a listing failure removes
/// nothing.
pub(crate) fn refresh(db: &rusqlite::Connection, relevant: &dyn Fn(&Path) -> bool) -> Result<()> {
    let mut current = HashSet::new();
    let listed = conversations(&mut current)?;
    if listed.is_empty() && !directory()?.is_dir() {
        return Ok(());
    }
    let directory = directory()?;
    ensure_directory(&directory)?;
    let mut failures = Vec::new();
    for conversation in listed.iter().filter(|c| relevant(&c.cwd)) {
        current.insert(conversation.id.clone());
        let path = directory.join(format!("{}.jsonl", conversation.id));
        let key = format!("antigravityMirror:{}", conversation.id);
        let state = json!({
            "file": fingerprint(&conversation.file),
            "cwd": conversation.cwd,
            "surface": conversation.surface,
            "title": conversation.title,
        });
        if path.is_file() && db::get(db, &key)? == state {
            continue;
        }
        match records(conversation) {
            Ok(records) => {
                db::atomic(&path, &crate::native::encode(&records))?;
                compat::set_permissions_owner_rw(&path)?;
                db::set(db, &key, &state)?;
            }
            Err(error) => failures.push(format!("{}: {error}", conversation.id)),
        }
    }
    for entry in fs::read_dir(&directory).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let Some(id) = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|_| path.extension().is_some_and(|ext| ext == "jsonl"))
        else {
            continue;
        };
        if !current.contains(id) && mirrored_cwd(&path).is_some_and(|cwd| relevant(&cwd)) {
            fs::remove_file(&path).map_err(|e| e.to_string())?;
            db.execute(
                "DELETE FROM meta WHERE key=?",
                [format!("antigravityMirror:{id}")],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Some Antigravity conversations could not be read: {}",
            failures.join("; ")
        ))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn read_only_includes_committed_wal_without_creating_provider_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        let writer_path = dir.path().join("writer.db");
        let writer = rusqlite::Connection::open(&writer_path).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE steps (idx INTEGER); INSERT INTO steps VALUES (7);",
            )
            .unwrap();
        let provider_dir = dir.path().join("provider");
        fs::create_dir(&provider_dir).unwrap();
        let path = provider_dir.join("session.db");
        fs::copy(&writer_path, &path).unwrap();
        let wal = sidecar(&path, "-wal");
        fs::copy(sidecar(&writer_path, "-wal"), &wal).unwrap();
        let before = (fs::read(&path).unwrap(), fs::read(&wal).unwrap());

        let (_staging, reader) = read_only(&path).unwrap();
        let index: i64 = reader
            .query_row("SELECT idx FROM steps", [], |row| row.get(0))
            .unwrap();
        assert_eq!(index, 7);
        assert!(!sidecar(&path, "-shm").exists());
        assert_eq!(before, (fs::read(&path).unwrap(), fs::read(&wal).unwrap()));
    }

    #[test]
    fn read_only_accepts_persistent_rollback_journals_without_changing_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let writer = rusqlite::Connection::open(&path).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode=PERSIST; CREATE TABLE steps (idx INTEGER); INSERT INTO steps VALUES (9);",
            )
            .unwrap();
        drop(writer);
        let journal = sidecar(&path, "-journal");
        let before = fs::read(&journal).unwrap();

        let (_staging, reader) = read_only(&path).unwrap();
        let index: i64 = reader
            .query_row("SELECT idx FROM steps", [], |row| row.get(0))
            .unwrap();
        assert_eq!(index, 9);
        assert_eq!(fs::read(journal).unwrap(), before);
    }

    #[test]
    fn read_only_rejects_a_replaced_source_with_the_same_length_and_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.db");
        let replacement = dir.path().join("replacement.db");
        fs::write(&path, b"first").unwrap();
        let stamp = database_stamp(&path).unwrap().unwrap();

        let mut file = fs::File::create(&replacement).unwrap();
        file.write_all(b"other").unwrap();
        file.set_modified(fs::metadata(&path).unwrap().modified().unwrap())
            .unwrap();
        drop(file);
        fs::remove_file(&path).unwrap();
        fs::rename(&replacement, &path).unwrap();

        assert!(open_database_file(&path, &stamp).is_err());
    }

    fn varint(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return;
            }
            out.push(byte | 0x80);
        }
    }

    /// Encode nested length-delimited fields, with one varint field first so
    /// the reader also skips scalar values.
    pub(crate) fn message(parts: &[(u64, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        varint(1 << 3, &mut out);
        varint(7, &mut out);
        for (field, value) in parts {
            varint((field << 3) | 2, &mut out);
            varint(value.len() as u64, &mut out);
            out.extend_from_slice(value);
        }
        out
    }

    pub(crate) fn user(text: &str) -> Vec<u8> {
        message(&[(19, message(&[(2, text.as_bytes().to_vec())]))])
    }

    pub(crate) fn reply(text: &str, thinking: &str) -> Vec<u8> {
        message(&[(
            20,
            message(&[
                (1, text.as_bytes().to_vec()),
                (3, thinking.as_bytes().to_vec()),
            ]),
        )])
    }

    pub(crate) fn tool(name: &str, arguments: &str) -> Vec<u8> {
        message(&[(
            5,
            message(&[(
                4,
                message(&[
                    (2, name.as_bytes().to_vec()),
                    (3, arguments.as_bytes().to_vec()),
                ]),
            )]),
        )])
    }

    /// Write an Antigravity summaries index the way the app, CLI and IDE do:
    /// one row per conversation naming its workspace and owning data folder.
    pub(crate) fn antigravity_index(
        home: &Path,
        data_dir: &str,
        rows: &[(&str, &str, &Path, &str)],
    ) {
        let folder = home.join(".gemini").join(data_dir);
        fs::create_dir_all(folder.join("conversations")).unwrap();
        let path = folder.join("conversation_summaries.db");
        let _ = fs::remove_file(&path);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE conversation_summaries(conversation_id TEXT PRIMARY KEY NOT NULL, title TEXT, workspace_uris TEXT, parent_conversation_id TEXT, nesting_depth INTEGER, app_data_dir TEXT, raw_summary BLOB NOT NULL)",
        )
        .unwrap();
        for (id, title, cwd, owner) in rows {
            let uri = reqwest::Url::from_file_path(cwd).unwrap().to_string();
            db.execute(
                "INSERT INTO conversation_summaries VALUES(?,?,?,'',0,?,x'')",
                rusqlite::params![id, title, json!([uri]).to_string(), owner],
            )
            .unwrap();
        }
    }

    pub(crate) fn antigravity_steps(
        home: &Path,
        data_dir: &str,
        id: &str,
        steps: &[(i64, Vec<u8>)],
    ) {
        let path = home
            .join(".gemini")
            .join(data_dir)
            .join("conversations")
            .join(format!("{id}.db"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let _ = fs::remove_file(&path);
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE steps(idx INTEGER PRIMARY KEY, step_type INTEGER NOT NULL, step_payload BLOB)",
        )
        .unwrap();
        for (index, (kind, payload)) in steps.iter().enumerate() {
            db.execute(
                "INSERT INTO steps VALUES(?,?,?)",
                rusqlite::params![index as i64, kind, payload],
            )
            .unwrap();
        }
    }

    #[test]
    fn steps_decode_inputs_replies_and_tool_calls() {
        assert_eq!(
            step(0, USER_INPUT, &user("Build it")),
            Some(
                json!({"type":"antigravity.step","index":0,"stepType":14,"role":"user","text":"Build it"})
            )
        );
        assert_eq!(
            step(2, PLANNER_RESPONSE, &reply("Done", "Thinking")),
            Some(
                json!({"type":"antigravity.step","index":2,"stepType":15,"role":"assistant","text":"Done","thinking":"Thinking"})
            )
        );
        assert_eq!(
            step(3, 8, &tool("view_file", "{}")),
            Some(
                json!({"type":"antigravity.step","index":3,"stepType":8,"role":"tool","tool":{"name":"view_file","arguments":"{}"}})
            )
        );
        // Steps without conversation content, and malformed payloads, are skipped.
        assert_eq!(step(4, 23, &message(&[(9, b"checkpoint".to_vec())])), None);
        assert_eq!(step(5, USER_INPUT, &[0x0a, 0x05, b'x']), None);
        assert_eq!(step(6, USER_INPUT, &[]), None);
    }

    #[test]
    fn workspaces_come_from_file_uris() {
        let volume = if cfg!(windows) { "/C:" } else { "" };
        let native_volume = volume.trim_start_matches('/');
        assert_eq!(
            workspace(
                &json!([format!("file://{volume}/Users/me/My%20App")]).to_string(),
                None
            ),
            Some(PathBuf::from(format!("{native_volume}/Users/me/My App")))
        );
        let raw = message(&[(
            9,
            message(&[(1, format!("file://{volume}/work/app").into_bytes())]),
        )]);
        assert_eq!(
            workspace("", Some(&raw)),
            Some(PathBuf::from(format!("{native_volume}/work/app")))
        );
        assert_eq!(workspace(r#"["https://example.com/x"]"#, None), None);
        // URIs resolve to the folder they name.
        assert_eq!(
            workspace(
                &json!([format!("file://{volume}/work/../etc")]).to_string(),
                None
            ),
            Some(PathBuf::from(format!("{native_volume}/etc")))
        );
        assert_eq!(workspace("[]", None), None);
    }
}
