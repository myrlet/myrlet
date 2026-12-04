//! Incremental Activity capture from a Task's `events.jsonl`.
//!
//! The adapter captures the Harness's stdout into the Task directory, so a Worker crash
//! never breaks the Harness. This tailer reads only complete new lines past the **persisted**
//! byte offset and turns them into an ordered Activity timeline: `seq` is assigned in order
//! of first appearance starting at `0`, then `message`, `toolCall`, `error`, and
//! `notification` items. A `toolCall` is upserted by `seq` (`running` at start, replaced at
//! end), and any call still unpaired when handling ends becomes `unknown`. The exact raw
//! bytes, including an unterminated final line, are preserved separately in the Task archive.
//!
//! The tailer keeps parser state and never re-uploads. Reading advances the in-memory offset as
//! soon as complete lines are seen; that offset is only a candidate checkpoint. Persist it only
//! after all read entries have been accepted, so a failed upload is retried from the same place.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use myrlet_protocol::{ActivityItem, ActivityKind, ActivityStatus};

use super::{Activity, ActivityParser, RunFacts};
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
    /// Whether handling ended and the Summary / unpaired calls were finalized.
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
/// Hub upserts by `(taskId, seq)`), a tool call whose start was acknowledged still needs its
/// later completion paired to the same seq, and the run facts already uploaded must not be
/// lost when the file prefix is never re-read. All three are therefore checkpointed here.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityCheckpoint {
    /// Bytes of `events.jsonl` the Hub has accepted.
    pub offset: u64,
    /// The next free sequence number (monotonic; never reused).
    pub next_seq: u64,
    /// Tool calls started but not yet completed: `key`, `seq`, `name`, `input`.
    pub pending: Vec<PendingToolCall>,
    /// Run facts observed so far (model, session, usage).
    pub facts: RunFacts,
}

/// One started-but-unpaired tool call, so a completion after a restart lands on its seq.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingToolCall {
    pub key: String,
    pub seq: u64,
    pub name: String,
    pub input: Option<String>,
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

/// Stateful tailer for one Task's `events.jsonl`, seeded from `task.json` so a restarted
/// Worker resumes exactly where the Hub left off.
pub struct ActivityTailer {
    parser: ActivityParser,
    /// `key` → `(seq, name, input)` for tool calls started but not yet paired.
    pending: HashMap<String, (u64, String, Option<String>)>,
    offset: u64,
    // Scan past an oversized record without checkpointing a partial line.
    oversized_scan: Option<u64>,
    next_seq: u64,
    finalized: bool,
}

impl ActivityTailer {
    pub fn new(kind: HarnessKind, checkpoint: ActivityCheckpoint) -> Self {
        Self {
            parser: ActivityParser::with_facts(kind, checkpoint.facts),
            pending: checkpoint
                .pending
                .into_iter()
                .map(|call| (call.key, (call.seq, call.name, call.input)))
                .collect(),
            offset: checkpoint.offset,
            oversized_scan: None,
            next_seq: checkpoint.next_seq,
            finalized: false,
        }
    }

    /// Candidate checkpoint covering everything read so far; persist only after all read entries
    /// have been accepted.
    pub fn checkpoint(&self) -> ActivityCheckpoint {
        ActivityCheckpoint {
            offset: self.offset,
            next_seq: self.next_seq,
            pending: self
                .pending
                .iter()
                .map(|(key, (seq, name, input))| PendingToolCall {
                    key: key.clone(),
                    seq: *seq,
                    name: name.clone(),
                    input: input.clone(),
                })
                .collect(),
            facts: self.parser.facts().clone(),
        }
    }

    /// Fold lines the Hub already accepted into the parser without emitting them, so the
    /// checkpoint works for a stream that was partially uploaded before this process started.
    /// Re-reading them rebuilds the parser's incremental state (e.g. Claude usage totals)
    /// without ever re-uploading: the checkpoint keeps their sequence numbers.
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
                        "events.jsonl is shorter than the accepted offset; parser state is partial"
                    );
                }
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    path = %events_path.display(),
                    accepted = self.offset,
                    "accepted prefix could not be re-read; continuing without the parser state \
                     it would rebuild (cumulative usage and earlier tool pairing may be lost)"
                );
                return;
            }
        }
        let complete = bytes
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |i| i + 1);
        for line in bytes[..complete].split_inclusive(|byte| *byte == b'\n') {
            // Oversized raw records were omitted, not parsed, during live capture.
            if line.len() as u64 <= POLL_READ_LIMIT {
                let text = String::from_utf8_lossy(line);
                let _ = self.parser.push_line(text.trim_end_matches(['\r', '\n']));
            }
        }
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
                if chunk.omitted {
                    tracing::warn!(
                        path = %events_path.display(),
                        offset = self.offset,
                        "oversized events.jsonl record omitted"
                    );
                    self.absorb(
                        vec![Activity::Message {
                            text: "[record omitted by Worker: exceeds the 4 MiB event read limit]"
                                .to_owned(),
                        }],
                        &mut batch,
                    );
                }
                if let Some(text) = chunk.text {
                    for line in text.lines() {
                        let activities = self.parser.push_line(line);
                        self.absorb(activities, &mut batch);
                    }
                }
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

    /// Drain one chunk of the ended stream. Finalize the Summary and unpaired calls only
    /// once there are no more complete events to read. Call again while `ended` is false.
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
        self.absorb(tail, &mut batch);
        let pending: Vec<_> = self.pending.drain().map(|(_, value)| value).collect();
        for (seq, name, input) in pending {
            batch.items.push(tool_item(
                seq,
                name,
                input,
                None,
                None,
                ActivityStatus::Unknown,
            ));
            batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
        }
        batch.ended = true;
        self.fill_state(batch)
    }

    fn absorb(&mut self, activities: Vec<Activity>, batch: &mut ActivityBatch) {
        for activity in activities {
            match activity {
                Activity::Summary { text } => batch.summary = Some(text),
                Activity::Message { text } => {
                    let seq = self.take_seq();
                    batch.items.push(ActivityItem {
                        seq,
                        kind: ActivityKind::Message,
                        text: Some(text),
                        name: None,
                        input: None,
                        output: None,
                        is_error: None,
                        status: None,
                    });
                    batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
                }
                Activity::Error { text } => {
                    let seq = self.take_seq();
                    batch.items.push(text_item(seq, ActivityKind::Error, text));
                    batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
                }
                Activity::Notification { text } => {
                    let seq = self.take_seq();
                    batch
                        .items
                        .push(text_item(seq, ActivityKind::Notification, text));
                    batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
                }
                Activity::ToolCall(call) => {
                    let input = tool_input(&call.input);
                    let status = call.status;
                    let seq = match self.pending.remove(&call.key) {
                        Some((seq, _, _)) => seq,
                        None => {
                            let seq = self.take_seq();
                            if call.status == ActivityStatus::Running {
                                self.pending
                                    .insert(call.key, (seq, call.name.clone(), input.clone()));
                            }
                            seq
                        }
                    };
                    batch.items.push(tool_item(
                        seq,
                        call.name,
                        input,
                        call.output,
                        call.is_error,
                        status,
                    ));
                    batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
                }
            }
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

fn tool_item(
    seq: u64,
    name: String,
    input: Option<String>,
    output: Option<String>,
    is_error: Option<bool>,
    status: ActivityStatus,
) -> ActivityItem {
    ActivityItem {
        seq,
        kind: ActivityKind::ToolCall,
        text: None,
        name: Some(name),
        input,
        output,
        is_error,
        status: Some(status),
    }
}

/// A text-only `message`, `error`, or `notification` item.
fn text_item(seq: u64, kind: ActivityKind, text: String) -> ActivityItem {
    ActivityItem {
        seq,
        kind,
        text: Some(text),
        name: None,
        input: None,
        output: None,
        is_error: None,
        status: None,
    }
}

/// Serialize a tool input value for the wire; a JSON `null` stays absent.
fn tool_input(value: &serde_json::Value) -> Option<String> {
    (!value.is_null()).then(|| value.to_string())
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
