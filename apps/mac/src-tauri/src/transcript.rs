use crate::db::{self, CacheScope, Result};
use crate::session_translation::{self, Message};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
#[cfg(not(unix))]
use std::io::{Seek, SeekFrom};
use std::ops::Range;
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, LazyLock, Mutex,
};
use tokio::sync::Semaphore;

mod original;
use original::OriginalTranscript;

const PAGE_LIMIT: usize = 32 * 1024;
const TAPE_LIMIT: u64 = 512 * 1024 * 1024;
const MAX_READERS: usize = 4;
pub(crate) const PREVIEW_TOO_LARGE: &str = "transcript_preview_too_large";
pub(crate) const SNAPSHOT_INVALIDATED: &str = "transcript_snapshot_invalidated";

fn local_content_revision(resource: &Value, transcript: &OriginalTranscript) -> String {
    let identity = json!([session_snapshot_hash(resource), transcript.revision()]);
    db::digest(identity.to_string().as_bytes())
}

pub(crate) fn original_handoff_turns(
    db: &rusqlite::Connection,
    resource: &Value,
    revision: &str,
) -> Result<Vec<crate::handoffs::Turn>> {
    let source = crate::local_resources::open_oversized_transcript(db, resource)?;
    let transcript = OriginalTranscript::new(source)?;
    if local_content_revision(resource, &transcript) != revision {
        return Err(SNAPSHOT_INVALIDATED.into());
    }
    transcript.handoff_turns()
}

struct Reader {
    scope: CacheScope,
    id: String,
    conflict_id: Option<String>,
    local_original: bool,
    stored: bool,
    catalog_hash: Mutex<String>,
    snapshot_hash: String,
    resource: Value,
    cancelled: AtomicBool,
    data: Mutex<Result<TranscriptData>>,
}

#[derive(Default)]
struct TranscriptData {
    tape: Option<Tape>,
    captured: Option<CapturedSession>,
    original: Option<OriginalTranscript>,
}

type Readers = Vec<(String, Arc<Reader>)>;
static READERS: LazyLock<Mutex<Readers>> = LazyLock::new(|| Mutex::new(Vec::new()));
static PREPARE: Semaphore = Semaphore::const_new(1);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptOpen {
    reader_id: String,
    session_snapshot: Option<SessionSnapshotSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_content_revision: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    removed: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptPage {
    offset: u64,
    text: String,
    next_offset: u64,
    eof: bool,
}

impl Reader {
    fn check_cancelled(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(SNAPSHOT_INVALIDATED.into());
        }
        Ok(())
    }

    fn validate(&self) -> Result<()> {
        self.check_cancelled()?;
        if self.scope != CacheScope::current().map_err(|_| SNAPSHOT_INVALIDATED)? {
            return Err(SNAPSHOT_INVALIDATED.into());
        }
        let db = self.scope.open()?;
        let source = transcript_source(
            &db,
            &self.id,
            self.conflict_id.as_deref(),
            self.local_original,
        )
        .map_err(|_| SNAPSHOT_INVALIDATED)?;
        if source.stored != self.stored {
            return Err(SNAPSHOT_INVALIDATED.into());
        }
        let candidate = source.resource;
        if candidate["kind"] != "session"
            || candidate["deleted"] == true
            || candidate["oversizedLocalSession"].is_object()
                != self.resource["oversizedLocalSession"].is_object()
        {
            return Err(SNAPSHOT_INVALIDATED.into());
        }
        if self.resource["oversizedLocalSession"].is_object()
            && (candidate["paths"] != self.resource["paths"]
                || candidate["nativeId"] != self.resource["nativeId"]
                || candidate["sourceId"] != self.resource["sourceId"])
        {
            return Err(SNAPSHOT_INVALIDATED.into());
        }
        let current_hash = session_snapshot_hash(&candidate);
        let mut catalog_hash = self.catalog_hash.lock().map_err(|_| SNAPSHOT_INVALIDATED)?;
        if current_hash != *catalog_hash {
            if current_hash != self.snapshot_hash {
                return Err(SNAPSHOT_INVALIDATED.into());
            }
            *catalog_hash = current_hash;
        }
        Ok(())
    }

    fn page(&self, offset: Option<u64>, max_bytes: usize, before: bool) -> Result<TranscriptPage> {
        let mut state = self
            .data
            .lock()
            .map_err(|_| "Transcript data is unavailable")?;
        let data = state.as_mut().map_err(|error| error.clone())?;
        if let Some(original) = &mut data.original {
            return original.page(offset, max_bytes, before, || self.check_cancelled());
        }
        let first = offset == Some(0) && !before;
        let within_prefix = !before
            && offset
                .is_some_and(|offset| offset.saturating_add(max_bytes as u64) <= PAGE_LIMIT as u64);
        if let Some(captured) = &mut data.captured {
            if captured.extend(data.tape.as_mut().unwrap(), offset, max_bytes, before, self)? {
                data.captured = None;
            }
        } else if data.tape.is_none()
            || (!within_prefix && data.tape.as_ref().is_some_and(|tape| tape.partial))
        {
            data.tape = None;
            data.tape = Some(prepare(self, first)?);
        }
        data.tape.as_mut().unwrap().page(offset, max_bytes, before)
    }
}

fn registry() -> Result<std::sync::MutexGuard<'static, Readers>> {
    READERS
        .lock()
        .map_err(|_| "Transcript readers are unavailable".into())
}

fn close_reader(id: &str) -> Result<()> {
    let mut readers = registry()?;
    if let Some(index) = readers.iter().position(|(key, _)| key == id) {
        let (_, reader) = readers.remove(index);
        reader.cancelled.store(true, Ordering::Relaxed);
    }
    Ok(())
}

pub(crate) fn close_all() {
    if let Ok(mut readers) = registry() {
        for (_, reader) in readers.drain(..) {
            reader.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

fn transcript_source(
    db: &rusqlite::Connection,
    id: &str,
    conflict_id: Option<&str>,
    local_original: bool,
) -> Result<InspectionSource> {
    if !local_original || conflict_id.is_some() {
        return inspection_source(db, id, conflict_id);
    }
    let resource = crate::local_resources::resource(db, id)?;
    if !resource["oversizedLocalSession"].is_object() {
        return Err("The original transcript changed. Refresh Sessions and reopen it.".into());
    }
    Ok(InspectionSource {
        resource,
        stored: false,
    })
}

fn open_in_scope(
    scope: CacheScope,
    id: String,
    conflict_id: Option<String>,
    local_original: bool,
    open_live: impl FnOnce(&rusqlite::Connection, Value) -> Result<(Value, Result<TranscriptData>)>,
) -> Result<TranscriptOpen> {
    let db = scope.open()?;
    let source = transcript_source(&db, &id, conflict_id.as_deref(), local_original)?;
    let candidate = source.resource;
    if candidate["kind"] != "session" {
        return Err("Not a session".into());
    }
    if candidate["deleted"] == true {
        return Ok(TranscriptOpen {
            reader_id: String::new(),
            session_snapshot: None,
            local_content_revision: None,
            removed: true,
        });
    }
    let candidate_hash = session_snapshot_hash(&candidate);
    let (resource, data) = if source.stored {
        (candidate, Ok(TranscriptData::default()))
    } else {
        open_live(&db, candidate)?
    };
    let snapshot_hash = session_snapshot_hash(&resource);
    let oversized = resource["oversizedLocalSession"].is_object();
    let local_content_revision = data
        .as_ref()
        .ok()
        .and_then(|data| data.original.as_ref())
        .map(|original| local_content_revision(&resource, original));
    let reader = Arc::new(Reader {
        scope,
        id,
        conflict_id: conflict_id.clone(),
        local_original,
        stored: source.stored,
        catalog_hash: Mutex::new(candidate_hash),
        snapshot_hash: snapshot_hash.clone(),
        resource,
        cancelled: AtomicBool::new(false),
        data: Mutex::new(data),
    });
    reader.validate().map_err(|error| {
        if error == SNAPSHOT_INVALIDATED {
            "The session or its access changed. Reopen the transcript.".into()
        } else {
            error
        }
    })?;
    let reader_id = uuid::Uuid::new_v4().to_string();
    let mut readers = registry()?;
    if reader.scope != CacheScope::current()? {
        return Err("The Thencee account or service changed. Reopen the transcript.".into());
    }
    readers.retain(|(_, existing)| {
        if existing.scope == reader.scope {
            true
        } else {
            existing.cancelled.store(true, Ordering::Relaxed);
            false
        }
    });
    if readers.len() >= MAX_READERS {
        let (_, oldest) = readers.remove(0);
        oldest.cancelled.store(true, Ordering::Relaxed);
    }
    readers.push((reader_id.clone(), reader));
    Ok(TranscriptOpen {
        reader_id,
        session_snapshot: (!oversized)
            .then(|| SessionSnapshotSelection::hashed(conflict_id, snapshot_hash)),
        local_content_revision,
        removed: false,
    })
}

fn live_data(
    db: &rusqlite::Connection,
    candidate: &Value,
    format: impl FnOnce(&crate::history::SessionRead) -> Result<Tape>,
) -> Result<(Value, Result<TranscriptData>)> {
    let snapshot = crate::session_forks::reading_resource(db, candidate)?;
    let mut data = Ok(TranscriptData::default());
    if snapshot.is_live() {
        data = match format(&snapshot) {
            Ok(tape) => Ok(TranscriptData {
                tape: Some(tape),
                captured: None,
                original: None,
            }),
            Err(error) if error == PREVIEW_TOO_LARGE => Err(error),
            Err(error) => return Err(error),
        };
    }
    Ok((snapshot.resource, data))
}

pub async fn open_transcript(
    id: String,
    conflict_id: Option<String>,
    local_original: Option<bool>,
) -> Result<TranscriptOpen> {
    let scope = CacheScope::current()?;
    let permit = PREPARE.acquire().await.map_err(|error| error.to_string())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        open_in_scope(
            scope,
            id,
            conflict_id,
            local_original.unwrap_or_default(),
            |db, candidate| {
                if candidate["oversizedLocalSession"].is_object() {
                    let source = crate::local_resources::open_oversized_transcript(db, &candidate)?;
                    return Ok((
                        candidate,
                        Ok(TranscriptData {
                            original: Some(OriginalTranscript::new(source)?),
                            ..TranscriptData::default()
                        }),
                    ));
                }
                if let Some(data) = TranscriptData::capture(db, &candidate) {
                    return Ok((candidate, Ok(data)));
                }
                live_data(db, &candidate, prepare_live)
            },
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
pub(crate) fn has_captured_input(id: &str) -> bool {
    let readers = registry().unwrap();
    let (_, reader) = readers.iter().find(|(key, _)| key == id).unwrap();
    let data = reader.data.lock().unwrap();
    data.as_ref().unwrap().captured.is_some()
}

#[cfg(test)]
pub(crate) fn open_oversized_live_fixture(id: String) -> Result<TranscriptOpen> {
    open_in_scope(CacheScope::current()?, id, None, false, |db, candidate| {
        live_data(db, &candidate, |snapshot| {
            assert!(snapshot.is_live());
            Err(PREVIEW_TOO_LARGE.into())
        })
    })
}

pub async fn read_transcript(
    reader_id: String,
    offset: Option<u64>,
    max_bytes: usize,
    before: Option<bool>,
) -> Result<TranscriptPage> {
    if !(4..=PAGE_LIMIT).contains(&max_bytes) {
        return Err("Transcript pages must be between 4 bytes and 32 KiB".into());
    }
    let reader = registry()?
        .iter()
        .find(|(key, _)| key == &reader_id)
        .map(|(_, reader)| reader.clone())
        .ok_or(SNAPSHOT_INVALIDATED)?;
    let permit = PREPARE.acquire().await.map_err(|error| error.to_string())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let run = || -> Result<TranscriptPage> {
            reader.validate()?;
            let page = reader.page(offset, max_bytes, before.unwrap_or(false));
            reader.validate()?;
            page
        };
        let result = run();
        if result.is_err() {
            close_reader(&reader_id)?;
        }
        result
    })
    .await
    .map_err(|error| error.to_string())?
}

pub fn close_transcript(reader_id: String) -> Result<()> {
    close_reader(&reader_id)
}

type DuplicateKey = (&'static str, [u8; 32]);
struct Candidate<T> {
    location: T,
    key: Option<DuplicateKey>,
    tier: usize,
}

// Store only locations and duplicate keys until higher-tier entries can be resolved.
struct PendingTurn<T> {
    messages: Vec<Candidate<T>>,
    occurrences: HashMap<DuplicateKey, ([usize; 3], [usize; 3])>,
}

impl<T> PendingTurn<T> {
    fn new() -> Self {
        Self {
            messages: Vec::new(),
            occurrences: HashMap::new(),
        }
    }

    fn record(&mut self, location: T, message: &Message, tier: usize) -> Option<T> {
        let key = (!message.text.is_empty())
            .then(|| (message.role, Sha256::digest(message.text.as_bytes()).into()));
        if let Some(key) = key {
            self.occurrences.entry(key).or_default().0[tier] += 1;
        }
        self.record_location(location, key, tier)
    }

    fn record_location(
        &mut self,
        location: T,
        key: Option<DuplicateKey>,
        tier: usize,
    ) -> Option<T> {
        // Base records and entries without a key cannot be suppressed by a
        // later record. Publish them immediately if no earlier entry is undecided.
        if (tier == 0 || key.is_none()) && self.messages.is_empty() {
            Some(location)
        } else {
            self.messages.push(Candidate {
                location,
                key,
                tier,
            });
            None
        }
    }

    fn flush(&mut self, mut append: impl FnMut(T)) {
        for candidate in self.messages.drain(..) {
            if let Some(key) = candidate.key {
                let (count, seen) = self.occurrences.get_mut(&key).unwrap();
                let tier = candidate.tier;
                seen[tier] += 1;
                if tier > 0 && count[..tier].iter().any(|n| *n >= seen[tier]) {
                    continue;
                }
            }
            append(candidate.location);
        }
        self.occurrences.clear();
    }
}

struct TapeBuilder {
    output: BufWriter<File>,
    bytes: u64,
    prefix: Option<usize>,
    segment_bytes: u64,
    turn: PendingTurn<Range<u64>>,
    segment: Vec<Range<u64>>,
    segments: Vec<Vec<Range<u64>>>,
}

impl TapeBuilder {
    fn new(prefix: Option<usize>) -> Result<Self> {
        let file = tempfile::tempfile().map_err(|error| error.to_string())?;
        Ok(Self {
            output: BufWriter::with_capacity(64 * 1024, file),
            bytes: 0,
            prefix,
            segment_bytes: 0,
            turn: PendingTurn::new(),
            segment: Vec::new(),
            segments: Vec::new(),
        })
    }

    fn append(&mut self, message: &Message) -> Result<Range<u64>> {
        let start = self.bytes;
        let mut remaining = self.prefix.unwrap_or(usize::MAX);
        for part in message.transcript_parts() {
            let mut count = part.len().min(remaining);
            while !part.is_char_boundary(count) {
                count -= 1;
            }
            self.bytes += count as u64;
            if self.bytes > TAPE_LIMIT {
                return Err(PREVIEW_TOO_LARGE.into());
            }
            self.output
                .write_all(&part.as_bytes()[..count])
                .map_err(|error| error.to_string())?;
            remaining -= count;
            if count < part.len() {
                break;
            }
        }
        Ok(start..self.bytes)
    }

    fn record(&mut self, record: Option<&Value>) -> Result<()> {
        let Some(record) = record else {
            self.flush_turn();
            self.segments.push(std::mem::take(&mut self.segment));
            self.segment_bytes = 0;
            return Ok(());
        };
        if session_translation::starts_turn(record) {
            self.flush_turn();
        }
        if self
            .prefix
            .is_some_and(|limit| self.segment_bytes >= (limit - 3) as u64)
        {
            return Ok(());
        }
        if let Some((message, tier)) = session_translation::message(record) {
            let range = self.append(&message)?;
            if let Some(range) = self.turn.record(range, &message, tier) {
                self.segment_bytes += range.end - range.start;
                push_range(&mut self.segment, range);
            }
        }
        Ok(())
    }

    fn flush_turn(&mut self) {
        self.turn.flush(|range| {
            self.segment_bytes += range.end - range.start;
            push_range(&mut self.segment, range);
        });
    }

    fn finish(self) -> Result<Tape> {
        let mut total = 0;
        let ranges = self
            .segments
            .into_iter()
            .rev()
            .flatten()
            .map(|range| {
                let start = total;
                total += range.end - range.start;
                (start, range)
            })
            .collect();
        let file = self
            .output
            .into_inner()
            .map_err(|error| error.to_string())?;
        Ok(Tape {
            file,
            total,
            ranges,
            partial: self.prefix.is_some() && total > PAGE_LIMIT as u64,
        })
    }
}

fn push_range(ranges: &mut Vec<Range<u64>>, range: Range<u64>) {
    if let Some(previous) = ranges
        .last_mut()
        .filter(|previous| previous.end == range.start)
    {
        previous.end = range.end;
    } else {
        ranges.push(range);
    }
}

struct Tape {
    file: File,
    total: u64,
    partial: bool,
    ranges: Vec<(u64, Range<u64>)>,
}

impl Tape {
    fn page(&mut self, offset: Option<u64>, budget: usize, before: bool) -> Result<TranscriptPage> {
        let (range, backwards) = page_bounds(self.total, offset, budget, before)?;
        let (start, end) = (range.start, range.end);
        let mut bytes = Vec::with_capacity((end - start) as usize);
        let index = self
            .ranges
            .partition_point(|(logical, range)| logical + (range.end - range.start) <= start);
        for (logical, range) in self.ranges[index..]
            .iter()
            .take_while(|(logical, _)| *logical < end)
        {
            let from = start.saturating_sub(*logical);
            let through = (end - logical).min(range.end - range.start);
            let length = (through - from) as usize;
            let initial = bytes.len();
            bytes.resize(initial + length, 0);
            #[cfg(unix)]
            self.file
                .read_exact_at(&mut bytes[initial..], range.start + from)
                .map_err(|error| error.to_string())?;
            #[cfg(not(unix))]
            {
                // The growing tape shares a cursor with its writer. Put it back
                // even on a failed read so the next append cannot replace data.
                let position = self
                    .file
                    .stream_position()
                    .map_err(|error| error.to_string())?;
                self.file
                    .seek(SeekFrom::Start(range.start + from))
                    .map_err(|error| error.to_string())?;
                let read = self.file.read_exact(&mut bytes[initial..]);
                self.file
                    .seek(SeekFrom::Start(position))
                    .map_err(|error| error.to_string())?;
                read.map_err(|error| error.to_string())?;
            }
        }
        finish_page(&bytes, start, backwards, Some(self.total))
    }
}

fn page_bounds(
    total: u64,
    offset: Option<u64>,
    budget: usize,
    before: bool,
) -> Result<(Range<u64>, bool)> {
    let position = offset.unwrap_or(total);
    if position > total {
        return Err("Transcript offset exceeds the snapshot".into());
    }
    let backwards = before || offset.is_none();
    let range = if backwards {
        position.saturating_sub(budget as u64)..position
    } else {
        position..position.saturating_add(budget as u64).min(total)
    };
    Ok((range, backwards))
}

fn finish_page(
    bytes: &[u8],
    start: u64,
    backwards: bool,
    end_of_transcript: Option<u64>,
) -> Result<TranscriptPage> {
    let skip = if backwards {
        bytes
            .iter()
            .take_while(|byte| *byte & 0b1100_0000 == 0b1000_0000)
            .count()
    } else {
        0
    };
    let text = match std::str::from_utf8(&bytes[skip..]) {
        Ok(text) => text,
        Err(error) if !backwards && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).map_err(|error| error.to_string())?
        }
        Err(_) => return Err("Transcript offset is not at a UTF-8 boundary".into()),
    };
    let offset = start + skip as u64;
    let next_offset = offset + text.len() as u64;
    Ok(TranscriptPage {
        offset,
        text: text.into(),
        next_offset,
        eof: Some(next_offset) == end_of_transcript,
    })
}

fn visit_pi(reader: &Reader, builder: &mut TapeBuilder) -> Result<()> {
    let mut entries = Vec::new();
    let mut ranges = HashMap::new();
    crate::history::visit_stored_transcript(
        &reader.scope,
        &reader.resource,
        || reader.check_cancelled(),
        |record| {
            let Some(record) = record else {
                return Ok(());
            };
            if entries.is_empty() {
                entries.push(record.clone());
                return Ok(());
            }
            let id = record["id"].as_str().ok_or("Missing Pi entry ID")?;
            let parent = record.get("parentId").ok_or("Invalid Pi entry parent")?;
            if record["type"] == "message" {
                if let Some((message, _)) = session_translation::message(record) {
                    ranges.insert(id.to_owned(), builder.append(&message)?);
                }
            }
            entries.push(serde_json::json!({"id":id,"parentId":parent,"type":record["type"]}));
            Ok(())
        },
    )?;
    crate::native::validate_session_import("pi", &entries)?;
    for entry in crate::pi_sessions::branch(&entries)? {
        let id = entry["id"].as_str().unwrap();
        if let Some(range) = ranges.remove(id) {
            push_range(&mut builder.segment, range);
        }
    }
    builder.record(None)
}

struct CapturedSession {
    bytes: Vec<u8>,
    cursor: usize,
    builder: TapeBuilder,
    _budget: tokio::sync::SemaphorePermit<'static>,
}

static CAPTURE_BYTES: Semaphore = Semaphore::const_new(crate::history::MAX_FILE as usize);

impl TranscriptData {
    fn capture(db: &rusqlite::Connection, resource: &Value) -> Option<Self> {
        if resource["nativeSession"] != true
            || !matches!(resource["source"].as_str(), Some("codex" | "claude"))
            || resource["files"].as_array()?.len() != 1
            || resource["files"][0]["path"] != "session.jsonl"
        {
            return None;
        }
        let source = crate::local_resources::unchanged_session_file(db, resource).ok()??;
        let raw_hash = source.raw_hash?;
        let path = source.path;
        let stamp = source.stamp;
        if path.extension().and_then(|extension| extension.to_str()) != Some("jsonl")
            || stamp.length > crate::history::MAX_FILE
        {
            return None;
        }
        let budget = CAPTURE_BYTES.try_acquire_many(stamp.length as u32).ok()?;
        let file = crate::history::session_file(&path).ok()?;
        let current_stamp = || crate::scan_cache::FileStamp::from_metadata(&file.metadata().ok()?);
        if current_stamp().as_ref() != Some(&stamp) {
            return None;
        }
        let mut bytes = vec![0; stamp.length as usize];
        (&file).read_exact(&mut bytes).ok()?;
        if current_stamp().as_ref() != Some(&stamp) || crate::db::digest(&bytes) != raw_hash {
            return None;
        }
        if resource["source"] == "claude" {
            let (_, first) = crate::native::complete_record_iter(&bytes).next()?;
            if first.ok()?["type"] == "session" {
                return None;
            }
        }
        let builder = TapeBuilder::new(None).ok()?;
        let tape = Tape {
            file: builder.output.get_ref().try_clone().ok()?,
            total: 0,
            partial: false,
            ranges: Vec::new(),
        };
        Some(Self {
            tape: Some(tape),
            captured: Some(CapturedSession {
                bytes,
                cursor: 0,
                builder,
                _budget: budget,
            }),
            original: None,
        })
    }
}

impl CapturedSession {
    fn extend(
        &mut self,
        tape: &mut Tape,
        offset: Option<u64>,
        budget: usize,
        before: bool,
        reader: &Reader,
    ) -> Result<bool> {
        let through = offset.map_or(u64::MAX, |offset| {
            offset.saturating_add(if before { 0 } else { budget as u64 })
        });
        if tape.total > through {
            return Ok(false);
        }

        let start = self.cursor;
        let mut records = crate::native::complete_record_iter(&self.bytes[start..]);
        while self.builder.segment_bytes <= through {
            reader.check_cancelled()?;
            let Some((next, record)) = records.next() else {
                self.cursor = self.bytes.len();
                break;
            };
            self.cursor = start + next;
            let mut record = record?;
            crate::session_redaction::SessionRedactor::redact(&mut record);
            self.builder.record(Some(&record))?;
        }
        let eof = self.cursor == self.bytes.len();
        if eof {
            self.builder.flush_turn();
        }
        self.builder
            .output
            .flush()
            .map_err(|error| error.to_string())?;
        for range in self.builder.segment.drain(..) {
            let start = tape.total;
            tape.total += range.end - range.start;
            tape.ranges.push((start, range));
        }
        Ok(eof)
    }
}

fn prepare_live(snapshot: &crate::history::SessionRead) -> Result<Tape> {
    let records = snapshot.records()?;
    let mut builder = TapeBuilder::new(None)?;
    if records
        .first()
        .is_some_and(|record| record["type"] == "session")
    {
        for record in crate::pi_sessions::branch(&records)? {
            if record["type"] == "message" {
                if let Some((message, _)) = session_translation::message(record) {
                    let range = builder.append(&message)?;
                    push_range(&mut builder.segment, range);
                }
            }
        }
    } else {
        for record in records.iter() {
            builder.record(Some(record))?;
        }
    }
    builder.record(None)?;
    builder.finish()
}

pub(crate) fn can_cache_prefix(resource: &Value, records: &[Value]) -> bool {
    if records.len() as u64 > TAPE_LIMIT / (PAGE_LIMIT as u64 + 4) {
        return false;
    }
    match resource["source"].as_str() {
        Some("codex") => true,
        Some("claude") => {
            resource["files"]
                .as_array()
                .is_some_and(|files| files.len() == 1 && files[0]["path"] == "session.jsonl")
                && !records
                    .first()
                    .is_some_and(|record| record["type"] == "session")
        }
        _ => false,
    }
}

pub(crate) fn message_prefix(messages: &[Message]) -> Arc<[u8]> {
    let mut prefix = Vec::new();
    for part in messages.iter().flat_map(Message::transcript_parts) {
        let count = (PAGE_LIMIT + 4 - prefix.len()).min(part.len());
        prefix.extend_from_slice(&part.as_bytes()[..count]);
        if prefix.len() == PAGE_LIMIT + 4 {
            break;
        }
    }
    prefix.into()
}

fn prepare(reader: &Reader, first: bool) -> Result<Tape> {
    if first {
        if let Some(prefix) = cached_transcript_prefix(
            &reader.scope,
            &reader.resource,
            reader.conflict_id.as_deref(),
        )? {
            crate::history::authenticate_transcript_prefix(
                &reader.scope,
                &reader.resource,
                || reader.check_cancelled(),
            )?;
            let mut file = tempfile::tempfile().map_err(|error| error.to_string())?;
            file.write_all(&prefix).map_err(|error| error.to_string())?;
            let total = prefix.len() as u64;
            return Ok(Tape {
                file,
                total,
                partial: prefix.len() > PAGE_LIMIT,
                ranges: vec![(0, 0..total)],
            });
        }
    }
    let prefix = (first && reader.resource["source"] != "pi").then_some(PAGE_LIMIT + 4);
    let mut builder = TapeBuilder::new(prefix)?;
    if reader.resource["source"] == "pi" {
        visit_pi(reader, &mut builder)?;
    } else {
        crate::history::visit_stored_transcript(
            &reader.scope,
            &reader.resource,
            || reader.check_cancelled(),
            |record| builder.record(record),
        )?;
    }
    builder.finish()
}

const CONFLICT_PREVIEW_MISSING: &str = "Conflict changed; refresh before inspecting";

pub(crate) struct InspectionSource {
    pub(crate) resource: Value,
    pub(crate) stored: bool,
}

impl InspectionSource {
    pub(crate) fn read(self, db: &rusqlite::Connection) -> Result<crate::history::SessionRead> {
        if self.stored {
            Ok(crate::history::SessionRead::stored(self.resource))
        } else {
            crate::session_forks::reading_resource(db, &self.resource)
        }
    }
}

pub(crate) fn inspection_source(
    db: &rusqlite::Connection,
    id: &str,
    conflict_id: Option<&str>,
) -> Result<InspectionSource> {
    let resource = match crate::local_resources::resource(db, id) {
        Ok(resource) if resource["deleted"] == true => {
            crate::global_skills::local_skill(db, id)?.unwrap_or(resource)
        }
        Ok(resource) => resource,
        Err(error) => crate::global_skills::local_skill(db, id)?.ok_or(error)?,
    };
    let Some(conflict_id) = conflict_id else {
        if resource["kind"] == "session" {
            let shared = db::rows(db,
                "SELECT r.value FROM resources r WHERE r.id=?1 AND r.project=?2 AND EXISTS (
                    SELECT 1 FROM conflicts WHERE project=r.project AND json_extract(value,'$.resourceId')=r.id)",
                &[&id, &resource["projectId"].as_str()],
            )?.into_iter().next();
            if let Some(shared) = shared {
                return Ok(InspectionSource {
                    resource: shared,
                    stored: true,
                });
            }
        }
        return Ok(InspectionSource {
            resource,
            stored: false,
        });
    };
    let project_id = resource["projectId"].as_str().ok_or("Missing project")?;
    let conflict = db::rows(
        db,
        "SELECT value FROM conflicts WHERE id=? AND project=?",
        &[&conflict_id, &project_id],
    )?
    .into_iter()
    .next()
    .ok_or(CONFLICT_PREVIEW_MISSING)?;
    let candidate = &conflict["candidate"];
    if conflict["resourceId"] != id
        || candidate["resourceId"] != id
        || candidate["projectId"] != project_id
    {
        return Err("Conflict belongs to another resource".into());
    }
    Ok(InspectionSource {
        resource: candidate.clone(),
        stored: true,
    })
}

pub(crate) struct Conversation {
    pub(crate) turns: Vec<crate::session_presentation::Message>,
    transcript_prefix: Option<Arc<[u8]>>,
    pub(crate) session_snapshot: SessionSnapshotSelection,
}

type Conversations = Vec<(db::CacheScope, String, Option<String>, Arc<Conversation>)>;
static CONVERSATIONS: LazyLock<Mutex<Conversations>> = LazyLock::new(|| Mutex::new(Vec::new()));

pub(crate) fn conversation_key(resource: &Value, live: bool) -> String {
    db::digest(
        json!([
            resource["projectId"],
            resource["resourceId"],
            resource["source"],
            resource["files"],
            live,
        ])
        .to_string()
        .as_bytes(),
    )
}

pub(crate) fn cached_conversation(
    scope: &db::CacheScope,
    snapshot: &str,
    conflict: Option<&str>,
) -> Result<Option<Arc<Conversation>>> {
    Ok(CONVERSATIONS
        .lock()
        .map_err(|_| "Conversation cache unavailable")?
        .iter()
        .find(|(s, hash, c, _)| s == scope && hash == snapshot && c.as_deref() == conflict)
        .map(|(_, _, _, value)| Arc::clone(value)))
}

pub(crate) fn cached_transcript_prefix(
    scope: &db::CacheScope,
    resource: &Value,
    conflict: Option<&str>,
) -> Result<Option<Arc<[u8]>>> {
    Ok(
        cached_conversation(scope, &conversation_key(resource, false), conflict)?
            .and_then(|value| value.transcript_prefix.clone()),
    )
}

pub(crate) fn conversation_turns(
    snapshot: &crate::history::SessionRead,
    scope: db::CacheScope,
    conflict: Option<String>,
) -> Result<Arc<Conversation>> {
    let key = conversation_key(&snapshot.resource, snapshot.is_live());
    if let Some(value) = cached_conversation(&scope, &key, conflict.as_deref())? {
        return Ok(value);
    }
    let records = if snapshot.is_live() {
        snapshot.records()?
    } else {
        crate::history::resource_records_with(&snapshot.resource, &scope.blob_reader())?.into()
    };
    let messages = crate::session_translation::messages(&records);
    let prefix = (!snapshot.is_live() && can_cache_prefix(&snapshot.resource, &records))
        .then(|| message_prefix(&messages));
    let value = Arc::new(Conversation {
        turns: crate::session_presentation::readable_turns(messages),
        transcript_prefix: prefix,
        session_snapshot: SessionSnapshotSelection::hashed(
            conflict.clone(),
            session_snapshot_hash(&snapshot.resource),
        ),
    });
    let mut cache = CONVERSATIONS
        .lock()
        .map_err(|_| "Conversation cache unavailable")?;
    if cache.len() >= 6 {
        cache.remove(0);
    }
    cache.push((scope, key, conflict, Arc::clone(&value)));
    Ok(value)
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshotSelection {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) conflict_id: Option<String>,
    #[serde(flatten)]
    version: SessionSnapshotVersion,
}

impl SessionSnapshotSelection {
    pub(crate) fn hashed(conflict_id: Option<String>, snapshot_hash: String) -> Self {
        Self {
            conflict_id,
            version: SessionSnapshotVersion::Hash { snapshot_hash },
        }
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum SessionSnapshotVersion {
    Hash { snapshot_hash: String },
    Reviewed { reviewed: Value },
}

pub(crate) const SESSION_SNAPSHOT_CHANGED: &str = "session_snapshot_changed";

pub(crate) fn session_snapshot_hash(session: &Value) -> String {
    let mut files = session["files"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|file| (file["path"].as_str(), file["hash"].as_str()))
        .collect::<Vec<_>>();
    files.sort_by_key(|file| file.0);
    let snapshot = json!([
        session["projectId"],
        session["resourceId"],
        session["source"],
        files
    ]);
    db::digest(snapshot.to_string().as_bytes())
}

pub(crate) fn validated_session_snapshot(
    db: &rusqlite::Connection,
    id: &str,
    snapshot: &SessionSnapshotSelection,
) -> Result<crate::history::SessionRead> {
    let source = inspection_source(db, id, snapshot.conflict_id.as_deref()).map_err(|error| {
        if error == CONFLICT_PREVIEW_MISSING {
            SESSION_SNAPSHOT_CHANGED.into()
        } else {
            error
        }
    })?;
    let expected = match &snapshot.version {
        SessionSnapshotVersion::Hash { snapshot_hash } => snapshot_hash.clone(),
        SessionSnapshotVersion::Reviewed { reviewed } => {
            if !source.stored || source.resource["deleted"] == true {
                return Err(SESSION_SNAPSHOT_CHANGED.into());
            }
            session_snapshot_hash(reviewed)
        }
    };
    let resource = source.read(db)?;
    if resource.resource["kind"] != "session" {
        return Err("Choose a session version".into());
    }
    if session_snapshot_hash(&resource.resource) != expected {
        return Err(SESSION_SNAPSHOT_CHANGED.into());
    }
    Ok(resource)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stable_claude_head_is_harvested_without_formatting_later_records() {
        let head = json!({"type":"user","message":{"role":"user","content":"🔎".repeat(9_000)}});
        let later = json!({"type":"assistant","message":{"role":"assistant","content":"large tool result".repeat(150_000)}});
        let mut builder = TapeBuilder::new(Some(PAGE_LIMIT + 4)).unwrap();
        builder.record(Some(&head)).unwrap();
        let head_bytes = builder.bytes;
        builder.record(Some(&later)).unwrap();
        assert_eq!(
            builder.bytes, head_bytes,
            "The later record should not be formatted"
        );
        builder.record(None).unwrap();
        let mut tape = builder.finish().unwrap();
        let page = tape.page(Some(0), PAGE_LIMIT, false).unwrap();
        let expected = crate::native::transcript(&[head, later]);
        assert_eq!(page.text, &expected[..page.next_offset as usize]);
        assert!(!page.eof);
    }

    #[test]
    fn formatted_tape_limit_uses_the_download_fallback() {
        let mut builder = TapeBuilder::new(None).unwrap();
        builder.bytes = TAPE_LIMIT;
        let record = json!({"type":"user","message":{"role":"user","content":"last"}});
        assert_eq!(
            builder.record(Some(&record)).unwrap_err(),
            PREVIEW_TOO_LARGE
        );
    }

    #[test]
    fn early_base_outputs_still_count_when_deduplicating_later_records() {
        let visible = json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"repeat"}]});
        let records = [
            json!({"type":"response_item","payload":visible}),
            json!({"type":"event_msg","payload":{"type":"item_completed","item":visible}}),
            json!({"type":"event_msg","payload":{"type":"item_completed","item":visible}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","output":"last"}}),
        ];
        let mut builder = TapeBuilder::new(None).unwrap();
        for record in &records {
            builder.record(Some(record)).unwrap();
        }
        builder.record(None).unwrap();
        let mut tape = builder.finish().unwrap();
        let page = tape.page(Some(0), PAGE_LIMIT, false).unwrap();
        assert_eq!(page.text, crate::native::transcript(&records));
        assert!(page.eof);
    }
}
