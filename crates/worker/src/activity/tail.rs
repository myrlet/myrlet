//! Incremental Activity capture from a Task's `events.jsonl`.
//!
//! The adapter captures the Harness's stdout into the Task directory, so a Worker crash
//! never breaks the Harness. This tailer reads only complete new lines past the **persisted**
//! byte offset and turns them into an ordered Activity timeline: `seq` is assigned in order of
//! first observation starting at `0`. An event with a correlation key updates one logical item,
//! so a start, a progress heartbeat and a completion keep the same `seq`; an item still open
//! when handling ends is re-emitted as `incomplete`. The exact raw bytes, including an
//! unterminated final line, are preserved separately in the Task archive.
//!
//! The tailer keeps parser state and never re-uploads. Reading advances the in-memory offset as
//! soon as complete lines are seen; that offset is only a candidate checkpoint. Persist it only
//! after all read entries have been accepted, so a failed upload is retried from the same place.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use protocol::{ActivityItem, ActivityKind, ActivityStatus};

use super::{message_event, ActivityEvent, Projected, RunFacts};
use crate::harness::ActivityParser;
use crate::HarnessKind;

/// One poll's worth of newly observed Activity plus the state to persist after upload.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActivityBatch {
    /// Items to upsert by `(taskId, seq)`.
    pub items: Vec<ActivityItem>,
    /// The latest Summary text observed (once handling ends).
    pub summary: Option<String>,
    /// Highest `seq` this batch teaches the Hub about.
    pub last_seq: Option<u64>,
    /// Byte offset to persist once the Hub accepts the batch.
    pub offset: u64,
    /// Next `seq` to assign.
    pub next_seq: u64,
    /// Whether handling ended and the Summary / open items were finalized.
    pub ended: bool,
}

impl ActivityBatch {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.summary.is_none()
    }
}

/// Durable Activity checkpoint for one Task, persisted in `task.json` after every accepted
/// upload.
///
/// The byte offset alone is not enough to resume: sequence numbers must never be reused (the
/// Hub upserts by `(taskId, seq)`), a logical item whose start was acknowledged still needs its
/// later completion paired to the same seq, and the run facts already uploaded must not be lost
/// when the file prefix is never re-read. Correlation state is rebuilt deterministically by
/// replaying the accepted prefix; `pending` records the open keys and their sequence numbers as
/// a fallback.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityCheckpoint {
    /// Bytes of `events.jsonl` the Hub has accepted.
    pub offset: u64,
    /// The next free sequence number (monotonic; never reused).
    pub next_seq: u64,
    /// Logical items started but not yet completed, with the seq they already hold.
    pub pending: Vec<PendingCorrelation>,
    /// Run facts observed so far (model, session, usage).
    pub facts: RunFacts,
}

/// One started-but-unpaired logical item, so a completion after a restart lands on its seq.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingCorrelation {
    pub key: String,
    pub seq: u64,
    pub kind: ActivityKind,
}

impl ActivityCheckpoint {
    /// The checkpoint of a Task that has not uploaded anything yet.
    pub fn fresh() -> Self {
        Self {
            offset: 0,
            next_seq: 0,
            pending: Vec::new(),
            facts: RunFacts::default(),
        }
    }
}

struct OpenItem {
    seq: u64,
    event: ActivityEvent,
}

pub struct ActivityTailer {
    kind: HarnessKind,
    parser: ActivityParser,
    /// Correlation key → the `seq` first assigned to it.
    seq_by_key: HashMap<String, u64>,
    /// Logical items started but not yet completed, keyed by their correlation key.
    open: HashMap<String, OpenItem>,
    offset: u64,
    // Scan past an oversized record without checkpointing a partial line.
    oversized_scan: Option<u64>,
    next_seq: u64,
    finalized: bool,
}

impl ActivityTailer {
    pub fn new(kind: HarnessKind, checkpoint: ActivityCheckpoint) -> Self {
        let seq_by_key = checkpoint
            .pending
            .iter()
            .map(|pending| (pending.key.clone(), pending.seq))
            .collect();
        Self {
            kind,
            parser: ActivityParser::with_facts(kind, checkpoint.facts),
            seq_by_key,
            open: HashMap::new(),
            offset: checkpoint.offset,
            oversized_scan: None,
            next_seq: checkpoint.next_seq,
            finalized: false,
        }
    }

    /// Candidate checkpoint covering everything read so far; persist only after all read entries
    /// have been accepted.
    pub fn checkpoint(&self) -> ActivityCheckpoint {
        let mut pending: Vec<_> = self
            .open
            .iter()
            .map(|(key, item)| PendingCorrelation {
                key: key.clone(),
                seq: item.seq,
                kind: item.event.kind,
            })
            .collect();
        pending.sort_by_key(|entry| entry.seq);
        ActivityCheckpoint {
            offset: self.offset,
            next_seq: self.next_seq,
            pending,
            facts: self.parser.facts().clone(),
        }
    }

    /// Fold lines the Hub already accepted into the parser without emitting them, rebuilding
    /// the correlation state for a stream that was partially uploaded before this process
    /// started. Re-reading them recreates the same `seq → key` mapping deterministically, so a
    /// later completion updates the accepted row instead of creating a duplicate.
    pub fn absorb_accepted(&mut self, events_path: &Path) {
        if self.offset == 0 {
            return;
        }
        // Only the acknowledged prefix is read, never the whole file: `events.jsonl` grows
        // for the Harness's entire run and recovery runs at startup.
        let mut bytes = Vec::new();
        match std::fs::File::open(events_path)
            .and_then(|file| file.take(self.offset).read_to_end(&mut bytes))
        {
            Ok(read) => {
                if (read as u64) < self.offset {
                    tracing::warn!(
                        path = %events_path.display(),
                        accepted = self.offset,
                        read,
                        "events.jsonl is shorter than the accepted offset; correlation state \
                         is only partially rebuilt"
                    );
                    return;
                }
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %events_path.display(),
                    accepted = self.offset,
                    "accepted prefix could not be re-read; correlation state and cumulative \
                     usage may be lost"
                );
                return;
            }
        }
        let complete = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |i| i + 1);
        // Replay from a fresh parser so the accepted prefix recomputes run facts (including
        // cumulative usage) exactly once, instead of adding them to the persisted totals.
        self.parser = ActivityParser::new(self.kind);
        let mut events = Vec::new();
        for line in bytes[..complete].split_inclusive(|byte| *byte == b'\n') {
            if line.len() as u64 > POLL_READ_LIMIT {
                events.push(Projected::Item(omitted_record_event()));
                continue;
            }
            let text = String::from_utf8_lossy(line);
            events.extend(self.parser.push_line(text.trim_end_matches(['\r', '\n'])));
        }
        // Replay assigns sequence numbers from zero, exactly as the live run did, so the
        // rebuilt mapping matches what the Hub already stored.
        let persisted_next = self.next_seq;
        self.seq_by_key.clear();
        self.open.clear();
        self.next_seq = 0;
        let mut scratch = ActivityBatch::default();
        self.assign(events, &mut scratch, false);
        self.next_seq = self.next_seq.max(persisted_next);
    }

    /// Run-time facts observed so far (model, session, usage).
    pub fn facts(&self) -> &RunFacts {
        self.parser.facts()
    }

    /// Read one bounded chunk of complete lines. A trailing partial line is deferred.
    /// The candidate checkpoint is persisted only after the resulting upload is accepted.
    pub fn poll(&mut self, events_path: &Path) -> ActivityBatch {
        self.poll_chunk(events_path).0
    }

    fn poll_chunk(&mut self, events_path: &Path) -> (ActivityBatch, bool) {
        let mut batch = ActivityBatch::default();
        let more = match read_new_lines(events_path, &mut self.offset, &mut self.oversized_scan) {
            Ok(chunk) => {
                let mut events = Vec::new();
                if chunk.omitted {
                    tracing::warn!(
                        path = %events_path.display(),
                        offset = self.offset,
                        "oversized events.jsonl record omitted"
                    );
                    events.push(Projected::Item(omitted_record_event()));
                }
                if let Some(text) = chunk.text {
                    for line in text.lines() {
                        events.extend(self.parser.push_line(line));
                    }
                }
                self.assign(events, &mut batch, true);
                chunk.more
            }
            Err(error) => {
                tracing::warn!(
                    path = %events_path.display(),
                    %error,
                    "events.jsonl read failed; no new Activity was observed this poll"
                );
                false
            }
        };
        (self.fill_state(batch), more)
    }

    /// Drain one chunk of the ended stream. Finalize the Summary and open items only once
    /// there are no more complete events to read. Call again while `ended` is false.
    pub fn finish(&mut self, events_path: &Path) -> ActivityBatch {
        if self.finalized {
            return self.fill_state(ActivityBatch {
                ended: true,
                ..ActivityBatch::default()
            });
        }
        let (mut batch, more) = self.poll_chunk(events_path);
        if more {
            return batch;
        }
        self.finalized = true;
        let tail = self.parser.finish();
        self.assign(tail, &mut batch, true);
        self.finalize_open(&mut batch);
        batch.ended = true;
        self.fill_state(batch)
    }

    /// Re-emit every still-open item as `incomplete`, preserving its seq, payload and order.
    fn finalize_open(&mut self, batch: &mut ActivityBatch) {
        let mut open: Vec<(u64, ActivityEvent)> = self
            .open
            .drain()
            .map(|(_, item)| (item.seq, item.event))
            .collect();
        open.sort_by_key(|(seq, _)| *seq);
        for (seq, event) in open {
            self.emit(event.into_incomplete(), seq, batch);
        }
    }

    /// Assign `seq` values and update correlation state for a batch of parsed events.
    ///
    /// With `emit == false` the events are only folded into the correlation maps, which is how
    /// an accepted prefix is replayed on restart.
    fn assign(&mut self, events: Vec<Projected>, batch: &mut ActivityBatch, emit: bool) {
        let mut positions: HashMap<u64, usize> = HashMap::new();
        for projected in events {
            match projected {
                Projected::Summary(text) => {
                    if emit {
                        batch.summary = Some(text);
                    }
                }
                Projected::Item(event) => {
                    let seq = match &event.key {
                        Some(key) => match self.seq_by_key.get(key) {
                            Some(seq) => *seq,
                            None => {
                                let seq = self.take_seq();
                                self.seq_by_key.insert(key.clone(), seq);
                                seq
                            }
                        },
                        None => self.take_seq(),
                    };
                    self.track_open(&event, seq);
                    if emit {
                        let item = to_item(event, seq, &self.seq_by_key);
                        match positions.get(&seq) {
                            Some(index) => batch.items[*index] = item,
                            None => {
                                positions.insert(seq, batch.items.len());
                                batch.items.push(item);
                            }
                        }
                        batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
                    }
                }
            }
        }
    }

    fn track_open(&mut self, event: &ActivityEvent, seq: u64) {
        let Some(key) = event.key.clone() else {
            // A keyless running item cannot be paired later; finalize it under a synthetic key
            // so an interrupted one-shot still becomes incomplete.
            if event.status == Some(ActivityStatus::Running) {
                self.open.insert(
                    format!("@seq:{seq}"),
                    OpenItem {
                        seq,
                        event: event.clone(),
                    },
                );
            }
            return;
        };
        match event.status {
            Some(ActivityStatus::Running) => {
                self.open.insert(
                    key,
                    OpenItem {
                        seq,
                        event: event.clone(),
                    },
                );
            }
            Some(ActivityStatus::Completed) | Some(ActivityStatus::Incomplete) => {
                self.open.remove(&key);
            }
            None => {}
        }
    }

    /// Emit one already-numbered item, coalescing a repeated `seq` within this batch.
    fn emit(&self, event: ActivityEvent, seq: u64, batch: &mut ActivityBatch) {
        let item = to_item(event, seq, &self.seq_by_key);
        if let Some(existing) = batch.items.iter_mut().find(|item| item.seq == seq) {
            *existing = item;
        } else {
            batch.items.push(item);
            batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
        }
    }

    fn fill_state(&self, mut batch: ActivityBatch) -> ActivityBatch {
        batch.offset = self.offset;
        batch.next_seq = self.next_seq;
        batch
    }

    fn take_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }
}

/// Convert a parsed event and its assigned sequence into the canonical wire item.
fn to_item(event: ActivityEvent, seq: u64, seq_by_key: &HashMap<String, u64>) -> ActivityItem {
    let parent_seq = event
        .parent_key
        .as_ref()
        .and_then(|key| seq_by_key.get(key).copied());
    ActivityItem {
        seq,
        kind: event.kind,
        data: event.data,
        source_type: event.source_type,
        source_subtype: event.source_subtype,
        source_id: event.source_id,
        parent_seq,
        timestamp_ms: event.timestamp_ms,
    }
}

/// The explicit, diagnosable item replacing a stream record larger than the read chunk.
fn omitted_record_event() -> ActivityEvent {
    let mut event = message_event(
        None,
        protocol::MessageRole::System,
        "[record omitted by Worker: exceeds the 4 MiB event read limit]".to_owned(),
    );
    event.source_type = Some("worker".to_owned());
    event.source_subtype = Some("oversized_record".to_owned());
    event
}

/// Maximum bytes one poll may read, so a large or continuously growing file never turns a
/// single reconciliation tick into an unbounded read.
const POLL_READ_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Debug, Default)]
struct ReadChunk {
    text: Option<String>,
    more: bool,
    omitted: bool,
}

/// Read at most one chunk, advancing the candidate offset only past complete lines.
/// If a raw line exceeds the chunk, scan it incrementally without buffering it. Keep the
/// checkpoint at the start of that line until its newline is found, so a restart can
/// reproduce the omission and sequence number.
fn read_new_lines(
    path: &Path,
    offset: &mut u64,
    oversized_scan: &mut Option<u64>,
) -> std::io::Result<ReadChunk> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ReadChunk::default());
        }
        Err(error) => return Err(error),
    };
    let start = oversized_scan.unwrap_or(*offset);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(POLL_READ_LIMIT).read_to_end(&mut bytes)?;
    let full = bytes.len() as u64 == POLL_READ_LIMIT;

    if oversized_scan.is_some() {
        if let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') {
            *offset = start + newline as u64 + 1;
            *oversized_scan = None;
            return Ok(ReadChunk {
                more: true,
                omitted: true,
                ..ReadChunk::default()
            });
        }
        *oversized_scan = Some(start + bytes.len() as u64);
        return Ok(ReadChunk {
            more: full,
            ..ReadChunk::default()
        });
    }

    if let Some(newline) = bytes.iter().rposition(|byte| *byte == b'\n') {
        let complete = &bytes[..=newline];
        *offset += complete.len() as u64;
        return Ok(ReadChunk {
            text: Some(String::from_utf8_lossy(complete).into_owned()),
            more: full,
            omitted: false,
        });
    }
    if full {
        *oversized_scan = Some(start + bytes.len() as u64);
    }
    Ok(ReadChunk {
        more: full,
        ..ReadChunk::default()
    })
}

#[cfg(test)]
mod tests;
