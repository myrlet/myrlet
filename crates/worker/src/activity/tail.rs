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
/// replaying the accepted prefix. Until it is readable the original checkpoint is preserved.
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
    /// A nonzero restart offset cannot be used until the matching parser is restored.
    replay_pending: Option<Vec<PendingCorrelation>>,
}

impl ActivityTailer {
    pub fn new(kind: HarnessKind, checkpoint: ActivityCheckpoint) -> Self {
        let replay_pending = (checkpoint.offset != 0).then_some(checkpoint.pending);
        Self {
            kind,
            parser: ActivityParser::with_facts(kind, checkpoint.facts),
            seq_by_key: HashMap::new(),
            open: HashMap::new(),
            offset: checkpoint.offset,
            oversized_scan: None,
            next_seq: checkpoint.next_seq,
            finalized: false,
            replay_pending,
        }
    }

    /// Candidate checkpoint covering everything read so far; persist only after all read entries
    /// have been accepted.
    pub fn checkpoint(&self) -> ActivityCheckpoint {
        if let Some(pending) = &self.replay_pending {
            return ActivityCheckpoint {
                offset: self.offset,
                next_seq: self.next_seq,
                pending: pending.clone(),
                facts: self.parser.facts().clone(),
            };
        }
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
    /// A failed attempt leaves the checkpoint intact for the next poll.
    pub fn absorb_accepted(&mut self, events_path: &Path) -> bool {
        if self.replay_pending.is_none() {
            return true;
        }
        // Build a replacement incrementally. A short or unreadable prefix must leave
        // the durable facts and pending correlations intact.
        let mut replay = Self::new(self.kind, ActivityCheckpoint::fresh());
        while replay.offset < self.offset {
            let before = replay.offset;
            let chunk = match read_new_lines(
                events_path,
                &mut replay.offset,
                &mut replay.oversized_scan,
                self.offset,
            ) {
                Ok(chunk) => chunk,
                Err(error) => {
                    tracing::warn!(%error, path = %events_path.display(), "accepted prefix could not be re-read");
                    return false;
                }
            };
            if replay.offset == before && !chunk.more {
                tracing::warn!(path = %events_path.display(), "incomplete accepted Activity prefix");
                return false;
            }
            replay.apply_chunk(chunk, false);
        }
        self.parser = replay.parser;
        self.seq_by_key = replay.seq_by_key;
        self.open = replay.open;
        self.next_seq = self.next_seq.max(replay.next_seq);
        self.replay_pending = None;
        true
    }

    /// No new report or checkpoint may supersede the original evidence while this is true.
    pub fn replay_pending(&self) -> bool {
        self.replay_pending.is_some()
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

    fn apply_chunk(&mut self, chunk: ReadChunk, emit: bool) -> ActivityBatch {
        let mut batch = ActivityBatch::default();
        let mut events = Vec::new();
        if chunk.omitted {
            events.push(Projected::Item(omitted_record_event()));
        }
        if let Some(text) = chunk.text {
            for line in text.lines() {
                events.extend(self.parser.push_line(line));
            }
        }
        self.assign(events, &mut batch, emit);
        self.fill_state(batch)
    }

    fn poll_chunk(&mut self, events_path: &Path) -> (ActivityBatch, bool) {
        if !self.absorb_accepted(events_path) {
            return (self.fill_state(ActivityBatch::default()), true);
        }
        match read_new_lines(
            events_path,
            &mut self.offset,
            &mut self.oversized_scan,
            u64::MAX,
        ) {
            Ok(chunk) => {
                if chunk.omitted {
                    tracing::warn!(path = %events_path.display(), offset = self.offset, "oversized events.jsonl record omitted");
                }
                let more = chunk.more;
                (self.apply_chunk(chunk, true), more)
            }
            Err(error) => {
                // A failed final read has not established EOF. Retry on the existing poll.
                tracing::warn!(path = %events_path.display(), %error, "events.jsonl read failed");
                (self.fill_state(ActivityBatch::default()), true)
            }
        }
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
    end: u64,
) -> std::io::Result<ReadChunk> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && *offset == 0
                && oversized_scan.is_none() =>
        {
            return Ok(ReadChunk::default());
        }
        Err(error) => return Err(error),
    };
    let start = oversized_scan.unwrap_or(*offset);
    // Fail before replaying a large known-short prefix on every retry.
    let required = if end == u64::MAX { start } else { end };
    if required > 0 && file.metadata()?.len() < required {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(POLL_READ_LIMIT.min(end.saturating_sub(start)))
        .read_to_end(&mut bytes)?;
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
