//! Byte ranges over the original native JSONL. The index stores positions only.
use super::{finish_page, page_bounds, Message, PendingTurn, TranscriptPage, SNAPSHOT_INVALIDATED};
use crate::db::Result;
use crate::local_resources::OversizedTranscriptSource;
use crate::scan_cache::FileStamp;
use crate::{history, pi_sessions, session_redaction::SessionRedactor, session_translation};
use serde_json::Value;
use std::borrow::Cow;
use std::fs::File;
use std::io::{BufRead, BufReader};
#[cfg(not(unix))]
use std::io::{Read, Seek, SeekFrom};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::path::PathBuf;

const MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;
const MAX_MESSAGE_LOCATIONS: usize = 1_000_000;
const MAX_PI_BRANCH_ID_BYTES: usize = 16 * 1024 * 1024;
const OMITTED_RECORD: &str = "\n[One native record exceeds Thencee’s 16 MB preview limit.]\n\n";

#[derive(Clone, Copy)]
struct Location {
    source_offset: u64,
    source_length: u32,
    text_length: u32,
}

#[derive(PartialEq, Eq)]
enum Provider {
    Codex,
    Claude,
    Pi,
}

pub(super) struct OriginalTranscript {
    path: PathBuf,
    stamp: FileStamp,
    input: BufReader<File>,
    native_id: String,
    provider: Provider,
    pi_branch: Option<std::vec::IntoIter<Option<(u64, u32)>>>,
    saw_header: bool,
    next_ordinal: Option<u64>,
    source_offset: u64,
    line: Vec<u8>,
    previous_message: Option<(u64, Message)>,
    turn: PendingTurn<Location>,
    messages: Vec<(u64, Location)>,
    total: u64,
    eof: bool,
}

impl OriginalTranscript {
    pub(super) fn new(source: OversizedTranscriptSource) -> Result<Self> {
        let provider = match source.tool.as_str() {
            "codex" => Provider::Codex,
            "claude" => Provider::Claude,
            "pi" => Provider::Pi,
            _ => return Err("Unsupported local transcript provider".into()),
        };
        Ok(Self {
            path: source.path,
            stamp: source.stamp,
            input: BufReader::with_capacity(64 * 1024, source.file),
            native_id: source.native_id,
            provider,
            pi_branch: None,
            saw_header: false,
            next_ordinal: None,
            source_offset: 0,
            line: Vec::new(),
            previous_message: None,
            turn: PendingTurn::new(),
            messages: Vec::new(),
            total: 0,
            eof: false,
        })
    }

    pub(super) fn revision(&self) -> String {
        let identity = serde_json::json!([self.native_id, self.stamp]);
        crate::db::digest(identity.to_string().as_bytes())
    }

    pub(super) fn handoff_turns(mut self) -> Result<Vec<crate::handoffs::Turn>> {
        use crate::{handoffs, session_presentation};

        self.validate()?;
        while !self.eof {
            self.scan(&|| Ok(()))?;
        }
        if self
            .messages
            .iter()
            .any(|(_, location)| location.source_length == 0)
        {
            return Err("A record is too large to check for conversation text. Open the original session in its assistant.".into());
        }
        let mut turns = Vec::new();
        let mut bytes = 0;
        for index in 0..self.messages.len() {
            let (_, location) = self.messages[index];
            let record = self.read_record_at(location.source_offset, location.source_length)?;
            let Some((role, text)) = session_translation::message(&record)
                .and_then(|(message, _)| session_presentation::readable(message))
            else {
                continue;
            };
            let turn = handoffs::Turn {
                role,
                text,
                tools: Vec::new(),
            };
            bytes += serde_json::to_vec(&turn)
                .map_err(|error| error.to_string())?
                .len()
                + 1;
            if bytes > handoffs::PAYLOAD_LIMIT {
                return Err("This conversation is too large for a browser handoff.".into());
            }
            turns.push(turn);
        }
        self.validate()?;
        Ok(turns)
    }

    fn validate(&self) -> Result<()> {
        let observed = self
            .input
            .get_ref()
            .metadata()
            .ok()
            .and_then(|metadata| FileStamp::from_metadata(&metadata));
        if observed.as_ref() != Some(&self.stamp)
            || FileStamp::of(&self.path).as_ref() != Some(&self.stamp)
        {
            return Err(SNAPSHOT_INVALIDATED.into());
        }
        Ok(())
    }

    pub(super) fn page(
        &mut self,
        offset: Option<u64>,
        budget: usize,
        before: bool,
        check_cancelled: impl Fn() -> Result<()>,
    ) -> Result<TranscriptPage> {
        self.validate()?;
        let result = self.read_page(offset, budget, before, &check_cancelled);
        // Never publish bytes from a page read while the source was modified.
        self.validate()?;
        result
    }

    fn read_page(
        &mut self,
        offset: Option<u64>,
        budget: usize,
        before: bool,
        check_cancelled: &impl Fn() -> Result<()>,
    ) -> Result<TranscriptPage> {
        let through = offset.map_or(u64::MAX, |position| {
            position.saturating_add(if before { 0 } else { budget as u64 })
        });
        if !self.eof && self.total <= through {
            self.previous_message = None;
            while !self.eof && self.total <= through {
                self.scan(check_cancelled)?;
            }
        }
        let (range, backwards) = page_bounds(self.total, offset, budget, before)?;
        let mut bytes = Vec::with_capacity((range.end - range.start) as usize);
        let first = self.messages.partition_point(|(start, location)| {
            start + u64::from(location.text_length) <= range.start
        });
        for index in first..self.messages.len() {
            let (start, location) = self.messages[index];
            if start >= range.end {
                break;
            }
            check_cancelled()?;
            let from = range.start.saturating_sub(start) as usize;
            let until = ((range.end - start) as usize).min(location.text_length as usize);
            if location.source_length == 0 {
                bytes.extend_from_slice(&OMITTED_RECORD.as_bytes()[from..until]);
                continue;
            }
            if !self
                .previous_message
                .as_ref()
                .is_some_and(|(source_offset, _)| *source_offset == location.source_offset)
            {
                self.previous_message = None;
                let record = self.read_record_at(location.source_offset, location.source_length)?;
                let (message, _) = format_record(record).ok_or(SNAPSHOT_INVALIDATED)?;
                self.previous_message = Some((location.source_offset, message));
            }
            let (_, message) = self.previous_message.as_ref().unwrap();
            let parts = message.transcript_parts();
            if parts.iter().map(|part| part.len()).sum::<usize>() != location.text_length as usize {
                return Err(SNAPSHOT_INVALIDATED.into());
            }
            let mut position = 0;
            for part in parts {
                let end = position + part.len();
                if from < end && position < until {
                    bytes.extend_from_slice(
                        &part.as_bytes()[from.saturating_sub(position)..until.min(end) - position],
                    );
                }
                position = end;
            }
        }
        finish_page(
            &bytes,
            range.start,
            backwards,
            self.eof.then_some(self.total),
        )
    }

    fn scan(&mut self, check_cancelled: &impl Fn() -> Result<()>) -> Result<()> {
        if self.provider == Provider::Pi {
            return self.scan_pi(check_cancelled);
        }
        let source_offset = self.source_offset;
        let Some(omitted) = self.next_line(check_cancelled)? else {
            if !self.saw_header {
                return Err("The original transcript has no readable session metadata.".into());
            }
            self.flush_turn();
            self.eof = true;
            return Ok(());
        };
        if omitted {
            if !self.saw_header && self.provider == Provider::Codex {
                return Err(
                    "The original transcript’s session metadata is too large to read.".into(),
                );
            }
            // Keep the omission in order with earlier candidates in this turn.
            self.reserve_location()?;
            let location = Location {
                source_offset,
                source_length: 0,
                text_length: OMITTED_RECORD.len() as u32,
            };
            if let Some(next) = self.turn.record_location(location, None, 0) {
                Self::append(&mut self.messages, &mut self.total, next);
            }
            if let Some(ordinal) = self.next_ordinal {
                self.advance_ordinal(ordinal)?;
            }
            return Ok(());
        }
        if self.line == b"\n" {
            return Ok(());
        }
        let record = parse(&self.line)?;
        self.validate_record(&record)?;
        if self.provider == Provider::Codex && session_translation::starts_turn(&record) {
            self.flush_turn();
        }
        if let Some((message, tier)) = format_record(record) {
            self.reserve_location()?;
            let location = Location {
                source_offset,
                source_length: self.line.len() as u32,
                text_length: text_length(&message),
            };
            let next = if self.provider == Provider::Codex {
                self.turn.record(location, &message, tier)
            } else {
                Some(location)
            };
            if let Some(next) = next {
                Self::append(&mut self.messages, &mut self.total, next);
            }
        }
        Ok(())
    }

    fn scan_pi(&mut self, check_cancelled: &impl Fn() -> Result<()>) -> Result<()> {
        if self.pi_branch.is_none() {
            self.pi_branch = Some(self.index_pi_branch(check_cancelled)?.into_iter());
        }
        let next = self.pi_branch.as_mut().unwrap().flatten().next();
        match next {
            Some((source_offset, source_length)) => {
                let record = self.read_record_at(source_offset, source_length)?;
                if let Some((message, _)) = format_record(record) {
                    let location = Location {
                        source_offset,
                        source_length,
                        text_length: text_length(&message),
                    };
                    Self::append(&mut self.messages, &mut self.total, location);
                }
            }
            None => self.eof = true,
        }
        Ok(())
    }

    fn index_pi_branch(
        &mut self,
        check_cancelled: &impl Fn() -> Result<()>,
    ) -> Result<Vec<Option<(u64, u32)>>> {
        if self.next_line(check_cancelled)? != Some(false) {
            return Err("Missing or unreadable Pi session header".into());
        }
        let header = parse(&self.line)?;
        pi_sessions::validate_branch_header(&header)?;
        if header["id"].as_str() != Some(&self.native_id) {
            return Err(SNAPSHOT_INVALIDATED.into());
        }
        let mut index = pi_sessions::BranchIndex::new(0);
        let mut id_bytes = 0;
        loop {
            let source_offset = self.source_offset;
            let Some(omitted) = self.next_line(check_cancelled)? else {
                break;
            };
            if omitted {
                // A record on an unselected branch can still change the
                // selected leaf. Never show a potentially different branch.
                return Err("A record is too large to identify the active Pi branch. Open the original session in Pi.".into());
            }
            if self.line == b"\n" {
                continue;
            }
            let record = parse(&self.line)?;
            let (id, parent) = pi_sessions::branch_entry(&record)?;
            id_bytes += id.len();
            if id_bytes > MAX_PI_BRANCH_ID_BYTES || index.len() >= MAX_MESSAGE_LOCATIONS {
                return Err("This Pi branch has too many entries to preview in Thencee. Open the original session in Pi.".into());
            }
            let source_length = self.line.len() as u32;
            index.add(
                Cow::Owned(id.to_owned()),
                parent,
                (record["type"] == "message").then_some((source_offset, source_length)),
            )?;
        }
        Ok(index.active_branch())
    }

    fn read_record_at(&mut self, source_offset: u64, source_length: u32) -> Result<Value> {
        self.line.resize(source_length as usize, 0);
        #[cfg(unix)]
        self.input
            .get_ref()
            .read_exact_at(&mut self.line, source_offset)
            .map_err(|error| error.to_string())?;
        #[cfg(not(unix))]
        {
            self.input
                .seek(SeekFrom::Start(source_offset))
                .map_err(|error| error.to_string())?;
            let read = self.input.read_exact(&mut self.line);
            self.input
                .seek(SeekFrom::Start(self.source_offset))
                .map_err(|error| error.to_string())?;
            read.map_err(|error| error.to_string())?;
        }
        parse(&self.line)
    }

    fn next_line(&mut self, check_cancelled: &impl Fn() -> Result<()>) -> Result<Option<bool>> {
        self.line.clear();
        let mut omitted = false;
        while self.source_offset < self.stamp.length {
            check_cancelled()?;
            let chunk = self.input.fill_buf().map_err(|error| error.to_string())?;
            let remaining = self.stamp.length - self.source_offset;
            let chunk = &chunk[..(chunk.len() as u64).min(remaining) as usize];
            if chunk.is_empty() {
                return Err(SNAPSHOT_INVALIDATED.into());
            }
            let newline = memchr::memchr(b'\n', chunk);
            let length = newline.map_or(chunk.len(), |index| index + 1);
            if !omitted && self.line.len() + length <= MAX_RECORD_BYTES {
                self.line.extend_from_slice(&chunk[..length]);
            } else {
                omitted = true;
                self.line.clear();
            }
            self.input.consume(length);
            self.source_offset += length as u64;
            if newline.is_some() {
                return Ok(Some(omitted));
            }
        }
        // Native writers may have left an incomplete final record.
        Ok(None)
    }

    fn validate_record(&mut self, record: &Value) -> Result<()> {
        if self.provider == Provider::Codex {
            if !history::codex_record_shape(record) {
                return Err("Unsupported Codex record shape; original preserved".into());
            }
            if !self.saw_header {
                let header = &record["payload"];
                if record["type"] != "session_meta"
                    || header["id"].as_str() != Some(&self.native_id)
                    || !header["history_base"].is_null()
                {
                    return Err(SNAPSHOT_INVALIDATED.into());
                }
                if header["history_mode"] == "paginated" {
                    self.next_ordinal = Some(0);
                }
            } else if record["type"] == "session_meta" {
                return Err("Unexpected Codex session metadata in the original transcript.".into());
            }
            if let Some(expected) = self.next_ordinal {
                if record["ordinal"].as_u64() != Some(expected) {
                    return Err("Non-contiguous Codex history ordinals".into());
                }
                self.advance_ordinal(expected)?;
            }
        } else if !self.saw_header && record["type"] == "session" {
            return Err(
                "This Claude transcript has a branch format that cannot be previewed in Thencee."
                    .into(),
            );
        } else if !record["type"].is_string()
            || record["sessionId"]
                .as_str()
                .is_some_and(|id| id != self.native_id)
            || (matches!(record["type"].as_str(), Some("user" | "assistant"))
                && !record["message"].is_object())
        {
            return Err("Inconsistent Claude session records; original preserved".into());
        }
        self.saw_header = true;
        Ok(())
    }

    fn advance_ordinal(&mut self, ordinal: u64) -> Result<()> {
        self.next_ordinal = Some(
            ordinal
                .checked_add(1)
                .ok_or("Invalid Codex history ordinal")?,
        );
        Ok(())
    }

    fn reserve_location(&self) -> Result<()> {
        if self.messages.len() + self.turn.messages.len() >= MAX_MESSAGE_LOCATIONS {
            return Err("This transcript has too many messages to preview in Thencee. Open the original session in its provider.".into());
        }
        Ok(())
    }

    fn flush_turn(&mut self) {
        self.turn
            .flush(|location| Self::append(&mut self.messages, &mut self.total, location));
    }

    fn append(messages: &mut Vec<(u64, Location)>, total: &mut u64, location: Location) {
        messages.push((*total, location));
        *total += u64::from(location.text_length);
    }
}

fn text_length(message: &Message) -> u32 {
    message
        .transcript_parts()
        .iter()
        .map(|part| part.len())
        .sum::<usize>() as u32
}

fn parse(line: &[u8]) -> Result<Value> {
    serde_json::from_slice(line)
        .map_err(|_| "Unknown or corrupt native transcript; source preserved".into())
}

fn format_record(mut record: Value) -> Option<(Message, usize)> {
    // Ignore maintenance events before walking their potentially large payloads.
    if !session_translation::is_transcript_candidate(&record) {
        return None;
    }
    SessionRedactor::redact(&mut record);
    session_translation::message(&record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs::{self, OpenOptions};
    use std::io::{BufWriter, Write};
    use std::path::Path;

    fn open(path: &Path, provider: &str) -> OriginalTranscript {
        OriginalTranscript::new(OversizedTranscriptSource {
            path: path.to_path_buf(),
            file: File::open(path).unwrap(),
            stamp: FileStamp::of(path).unwrap(),
            tool: provider.into(),
            native_id: "fixture".into(),
        })
        .unwrap()
    }

    #[test]
    fn oversized_original_streams_past_128_mib_with_utf8_seeking_and_redaction() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.jsonl");
        let header = json!({"type":"session_meta","payload":{"id":"fixture"}});
        let visible = json!({"type":"message","role":"assistant","content":"🌿".repeat(5000)});
        let head = json!({"type":"response_item","payload":visible});
        let duplicate =
            json!({"type":"event_msg","payload":{"type":"item_completed","item":visible}});
        let token = format!("/handoff/{}", "a".repeat(64));
        let foot = json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":format!("Native text after the size limit and a redacted link: {token}")}});
        let padding = crate::native::encode(&[
            json!({"type":"event_msg","payload":{"type":"token_count","padding":"x".repeat(512 * 1024)}}),
        ]);
        let mut file = BufWriter::new(File::create(&path).unwrap());
        file.write_all(&crate::native::encode(&[
            header.clone(),
            head.clone(),
            duplicate.clone(),
        ]))
        .unwrap();
        for _ in 0..=history::MAX_FILE / padding.len() as u64 {
            file.write_all(&padding).unwrap();
        }
        file.write_all(&crate::native::encode(std::slice::from_ref(&foot)))
            .unwrap();
        // A complete record is never inferred from a partial appending write.
        file.write_all(br#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":"partial"}}"#)
            .unwrap();
        file.flush().unwrap();
        assert!(file.get_ref().metadata().unwrap().len() > history::MAX_FILE);
        drop(file);

        let mut originals = [header, head, duplicate, foot];
        originals.iter_mut().for_each(SessionRedactor::redact);
        let expected = crate::native::transcript(&originals);
        let expected = expected.as_str();
        let mut reader = open(&path, "codex");
        let revision = reader.revision();
        assert_eq!(open(&path, "codex").revision(), revision);
        let first = reader.page(Some(0), 16_384, false, || Ok(())).unwrap();
        assert_eq!(first.text, expected[..first.next_offset as usize]);
        assert!(!first.eof);
        assert!(reader.source_offset < history::MAX_FILE);

        let last = reader.page(None, 5_001, false, || Ok(())).unwrap();
        assert_eq!(last.text, expected[last.offset as usize..]);
        assert!(last.text.contains("Native text after the size limit"));
        assert!(last.text.contains("/handoff/[REDACTED]"));
        assert!(!last.text.contains("partial"));
        assert!(last.eof);
        assert!(reader.source_offset > history::MAX_FILE);
        let previous = reader
            .page(Some(last.offset), 8_003, true, || Ok(()))
            .unwrap();
        assert_eq!(previous.next_offset, last.offset);
        assert_eq!(
            previous.text,
            expected[previous.offset as usize..last.offset as usize]
        );
        let forward = reader
            .page(Some(first.next_offset), 16_384, false, || Ok(()))
            .unwrap();
        assert_eq!(forward.text, expected[first.next_offset as usize..]);
        assert!(forward.eof);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);

        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"\n")
            .unwrap();
        assert_eq!(
            reader.page(None, 32, false, || Ok(())).unwrap_err(),
            SNAPSHOT_INVALIDATED
        );
        let mut reopened = open(&path, "codex");
        assert_ne!(reopened.revision(), revision);
        assert!(reopened
            .page(None, 256, false, || Ok(()))
            .unwrap()
            .text
            .contains("partial"));
    }

    #[test]
    fn oversized_original_skips_a_huge_record_and_invalidates_replaced_claude_source() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.jsonl");
        let head = json!({"type":"user","sessionId":"fixture","message":{"role":"user","content":"start"}});
        let tail = json!({"type":"assistant","message":{"role":"assistant","content":"end"}});
        let mut writer = BufWriter::new(File::create(&path).unwrap());
        writer.write_all(br#"{"type":"ignored","data":""#).unwrap();
        let fill = vec![b'x'; 64 * 1024];
        for _ in 0..MAX_RECORD_BYTES / fill.len() {
            writer.write_all(&fill).unwrap();
        }
        writer.write_all(b"\"}\n").unwrap();
        writer
            .write_all(&crate::native::encode(&[head, tail]))
            .unwrap();
        writer.flush().unwrap();
        drop(writer);

        let mut reader = open(&path, "claude");
        let page = reader.page(Some(0), 1_024, false, || Ok(())).unwrap();
        assert!(page.eof);
        assert_eq!(
            page.text,
            format!("{OMITTED_RECORD}## user\n\nstart\n\n## assistant\n\nend\n\n")
        );
        let moved = path.with_extension("old");
        fs::rename(&path, &moved).unwrap();
        fs::copy(moved, &path).unwrap();
        assert_eq!(
            reader.page(Some(0), 32, false, || Ok(())).unwrap_err(),
            SNAPSHOT_INVALIDATED
        );
    }

    #[test]
    fn oversized_original_pi_reader_keeps_only_the_last_persisted_branch() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("session.jsonl");
        let header = json!({"type":"session","version":3,"id":"fixture"});
        let head = json!({"type":"message","id":"start","parentId":null,"message":{"role":"user","content":"first"}});
        let hidden = json!({"type":"message","id":"private","parentId":"start","message":{"role":"assistant","content":"unused branch"}});
        let selected = json!({"type":"message","id":"selected","parentId":"start","message":{"role":"assistant","content":"selected branch"}});
        let padding = "x".repeat(512 * 1024);
        let mut writer = BufWriter::new(File::create(&path).unwrap());
        writer
            .write_all(&crate::native::encode(&[
                header.clone(),
                head.clone(),
                hidden.clone(),
            ]))
            .unwrap();
        for id in 0..=history::MAX_FILE / padding.len() as u64 {
            writeln!(writer, "{}", json!({"type":"custom","id":format!("unused-{id}"),"parentId":"private","data":padding})).unwrap();
        }
        writer
            .write_all(&crate::native::encode(std::slice::from_ref(&selected)))
            .unwrap();
        writer.flush().unwrap();
        assert!(writer.get_ref().metadata().unwrap().len() > history::MAX_FILE);
        drop(writer);

        let expected = crate::native::transcript(&[header, head, hidden, selected]);
        let mut reader = open(&path, "pi");
        let head = reader.page(Some(0), 17, false, || Ok(())).unwrap();
        assert_eq!(head.text, &expected[..17]);
        assert!(!head.eof);
        let tail = reader
            .page(Some(head.next_offset), 128, false, || Ok(()))
            .unwrap();
        assert_eq!(tail.text, &expected[17..]);
        assert!(tail.text.contains("selected branch"));
        assert!(!tail.text.contains("unused branch"));
        assert!(tail.eof);
        assert_eq!(
            reader.page(None, 128, false, || Ok(())).unwrap().text,
            expected
        );
    }
}
