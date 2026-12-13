//! Incremental Activity capture from a Task's `events.jsonl`.
//!
//! The adapter captures the Harness's stdout into the Task directory, so a Worker crash
//! never breaks the Harness. This tailer reads only complete new lines past the **persisted**
//! byte offset and turns them into an ordered Activity timeline: `seq` is assigned in order of
//! first observation starting at `0`. An event with a correlation key updates one logical item,
//! so a start, a progress heartbeat and a completion keep the same `seq`; an item still open
//! when handling ends is re-emitted as `incomplete`.
//!
//! **Round attribution is byte-exact and never overruns the serialized boundary.**
//! `safe_offset` is the furthest byte the serialized driver has proven attributable. Ordinary
//! polling reads only up to it, so a line is never attributed before its Round boundary is
//! known; the driver's own `Begin`/`Settle` signals raise it. An item belongs to the Round
//! whose `[startOffset, endOffset)` span contains its line's end offset. The tailer also keeps
//! the latest complete assistant item of each Round, so a settle output is a real observed
//! message, and records the cumulative usage total at each Round's begin, so a Round reports
//! only the usage attributable to it.
//!
//! The tailer keeps parser state and never re-uploads. Reading advances the in-memory offset as
//! soon as complete lines are seen; that offset is only a candidate checkpoint. Persist it only
//! after all read entries have been accepted, so a failed upload is retried from the same place.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use protocol::{ActivityData, ActivityItem, ActivityStatus, MAX_OUTPUT_TEXT_BYTES};

use super::{message_event, ActivityEvent, ActivityParser, Projected, RunFacts, Usage};
use crate::HarnessKind;

/// One Round's byte span inside `events.jsonl`, as the serialized driver observed it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoundSpan {
    pub number: u32,
    pub start_offset: u64,
    /// Byte offset just past the Round's settlement record; absent while the Round is open.
    #[serde(default)]
    pub end_offset: Option<u64>,
}

impl RoundSpan {
    fn contains(&self, offset: u64) -> bool {
        offset >= self.start_offset && self.end_offset.is_none_or(|end| offset < end)
    }
}

/// Also the latest complete assistant item of each Round.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoundAssistant {
    pub round_number: u32,
    pub item: ActivityItem,
}

/// The cumulative native usage total recorded when one Round began.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoundUsage {
    pub round_number: u32,
    pub usage: Usage,
}

/// One poll's worth of newly observed Activity plus the state to persist after upload.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActivityBatch {
    /// Items to upsert by `(taskId, seq)`.
    pub items: Vec<ActivityItem>,
    /// Highest `seq` this batch teaches the Hub about.
    pub last_seq: Option<u64>,
    /// Byte offset to persist once the Hub accepts the batch.
    pub offset: u64,
    /// Next `seq` to assign.
    pub next_seq: u64,
    /// Whether handling ended and open items were finalized.
    pub ended: bool,
}

impl ActivityBatch {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// A display checkpoint. Restart resumes from the observed offset with the last run facts and
/// outstanding identities. Never replay historical bytes.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityCheckpoint {
    /// Bytes of `events.jsonl` the tailer has parsed.
    pub offset: u64,
    /// The furthest byte the serialized driver has proven attributable. Ordinary polling never
    /// reads past it, so no line is attributed before its Round boundary is known.
    #[serde(default)]
    pub safe_offset: u64,
    /// The next free sequence number (monotonic; never reused).
    pub next_seq: u64,
    /// Logical items started but not yet completed, with the seq they already hold.
    pub pending: Vec<PendingCorrelation>,
    /// Run facts observed so far (model, session, usage).
    pub facts: RunFacts,
    /// Round byte spans the serialized driver observed, ordered by number.
    #[serde(default)]
    pub rounds: Vec<RoundSpan>,
    /// The Round whose begin was observed and whose settle is still owed.
    #[serde(default)]
    pub open_round: Option<u32>,
    /// The latest complete assistant item of the open Round only, so a settle output is real
    /// evidence without persisting a growing per-Round list.
    #[serde(default)]
    pub latest_assistant: Option<RoundAssistant>,
    /// The cumulative usage total recorded when the open Round began.
    #[serde(default)]
    pub usage_at_begin: Option<RoundUsage>,
}

/// One started-but-unpaired logical item, so a completion after a restart lands on its seq.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingCorrelation {
    pub key: String,
    pub seq: u64,
}

impl ActivityCheckpoint {
    /// The checkpoint of a Task that has not uploaded anything yet.
    pub fn fresh() -> Self {
        Self {
            offset: 0,
            safe_offset: 0,
            next_seq: 0,
            pending: Vec::new(),
            facts: RunFacts::default(),
            rounds: Vec::new(),
            open_round: None,
            latest_assistant: None,
            usage_at_begin: None,
        }
    }

    /// The Round a line ending at `offset` belongs to.
    pub fn round_at(&self, offset: u64) -> Option<u32> {
        self.rounds
            .iter()
            .rev()
            .find(|round| round.contains(offset))
            .map(|round| round.number)
    }

    /// The latest complete assistant item observed in `round_number`.
    pub fn latest_assistant(&self, round_number: u32) -> Option<&ActivityItem> {
        self.latest_assistant
            .as_ref()
            .filter(|assistant| assistant.round_number == round_number)
            .map(|assistant| &assistant.item)
    }

    /// The usage attributable to `round_number`: the delta between the running total at its
    /// settle and the total recorded at its begin. `None` when the Harness reported none.
    pub fn round_usage(&self, round_number: u32, settled_total: &Usage) -> Option<Usage> {
        let at_begin = self
            .usage_at_begin
            .as_ref()
            .filter(|entry| entry.round_number == round_number)
            .map(|entry| &entry.usage)?;
        let mut delta = Usage::default();
        fn sub(target: &mut Option<u64>, end: Option<u64>, begin: Option<u64>) {
            if let Some(end) = end {
                *target = Some(end.saturating_sub(begin.unwrap_or(0)));
            }
        }
        sub(
            &mut delta.input_tokens,
            settled_total.input_tokens,
            at_begin.input_tokens,
        );
        sub(
            &mut delta.output_tokens,
            settled_total.output_tokens,
            at_begin.output_tokens,
        );
        sub(
            &mut delta.cache_read_tokens,
            settled_total.cache_read_tokens,
            at_begin.cache_read_tokens,
        );
        sub(
            &mut delta.cache_write_tokens,
            settled_total.cache_write_tokens,
            at_begin.cache_write_tokens,
        );
        sub(
            &mut delta.reasoning_tokens,
            settled_total.reasoning_tokens,
            at_begin.reasoning_tokens,
        );
        let reported = delta.input_tokens.is_some()
            || delta.output_tokens.is_some()
            || delta.cache_read_tokens.is_some()
            || delta.cache_write_tokens.is_some()
            || delta.reasoning_tokens.is_some();
        reported.then_some(delta)
    }
}

struct OpenItem {
    seq: u64,
    event: ActivityEvent,
}

pub struct ActivityTailer {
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
    /// The furthest byte the serialized driver has proven attributable.
    safe_offset: u64,
    rounds: Vec<RoundSpan>,
    open_round: Option<u32>,
    latest_assistant: Option<RoundAssistant>,
    usage_at_begin: Option<RoundUsage>,
}

impl ActivityTailer {
    pub fn new(kind: HarnessKind, checkpoint: ActivityCheckpoint) -> Self {
        let seq_by_key = checkpoint
            .pending
            .into_iter()
            .map(|p| (p.key, p.seq))
            .collect();
        Self {
            parser: ActivityParser::with_facts(kind, checkpoint.facts),
            seq_by_key,
            open: HashMap::new(),
            offset: checkpoint.offset,
            oversized_scan: None,
            next_seq: checkpoint.next_seq,
            finalized: false,
            safe_offset: checkpoint.safe_offset.max(checkpoint.offset),
            rounds: checkpoint.rounds,
            open_round: checkpoint.open_round,
            latest_assistant: checkpoint.latest_assistant,
            usage_at_begin: checkpoint.usage_at_begin,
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
            })
            .collect();
        pending.sort_by_key(|entry| entry.seq);
        ActivityCheckpoint {
            offset: self.offset,
            safe_offset: self.safe_offset,
            next_seq: self.next_seq,
            pending,
            facts: self.parser.facts().clone(),
            rounds: self.rounds.clone(),
            open_round: self.open_round,
            latest_assistant: self.latest_assistant.clone(),
            usage_at_begin: self.usage_at_begin.clone(),
        }
    }

    /// Run-time facts observed so far (model, session, usage).
    pub fn facts(&self) -> &RunFacts {
        self.parser.facts()
    }

    /// Observe a Round's begin at its start byte offset, raising the attributable boundary to
    /// it, resetting the single-Round output/counter state to the new Round, and recording the
    /// cumulative usage total. Idempotent for a replayed signal.
    pub fn begin_round(&mut self, number: u32, start_offset: u64) {
        self.safe_offset = self.safe_offset.max(start_offset);
        if !self.rounds.iter().any(|round| round.number == number) {
            self.rounds.push(RoundSpan {
                number,
                start_offset,
                end_offset: None,
            });
        }
        if self
            .usage_at_begin
            .as_ref()
            .is_none_or(|entry| entry.round_number != number)
        {
            self.usage_at_begin = Some(RoundUsage {
                round_number: number,
                usage: self.parser.facts().usage,
            });
            self.latest_assistant = None;
        }
        self.open_round = Some(number);
    }

    /// Close the Round span at its observed end byte offset. The caller drains the bytes up to
    /// this offset first, so every line is attributed and the latest assistant observed before
    /// the span closes.
    pub fn settle_round(&mut self, number: u32, end_offset: u64) {
        self.safe_offset = self.safe_offset.max(end_offset);
        if let Some(round) = self.rounds.iter_mut().find(|round| round.number == number) {
            round.end_offset = Some(end_offset);
        }
        if self.open_round == Some(number) {
            self.open_round = None;
        }
    }

    /// The Round whose begin was observed and whose settle is still owed.
    pub fn open_round(&self) -> Option<u32> {
        self.open_round
    }

    /// Read one bounded chunk of complete lines. A trailing partial line is deferred.
    ///
    /// While a Round is open every later byte belongs to that Round, so reading may continue to
    /// the end of the file. Between Rounds (or before the first Round) reading stops at the last
    /// driver-proven boundary, so a line that may belong to the next Round is never attributed
    /// before that Round's `Begin` names its start offset. Before any Round exists there is
    /// nothing to mis-attribute, so the whole file is read with no Round attribution.
    pub fn poll(&mut self, events_path: &Path) -> ActivityBatch {
        let limit = if self.open_round.is_some() {
            u64::MAX
        } else {
            self.safe_offset
        };
        self.poll_chunk(events_path, limit).0
    }

    /// Drain exactly up to the driver's signal offset, then raise the safe boundary so ordinary
    /// polling may never attribute a later line before its boundary is known.
    pub fn poll_until(&mut self, events_path: &Path, end: u64) -> ActivityBatch {
        let batch = self.poll_chunk(events_path, end).0;
        self.safe_offset = self.safe_offset.max(self.offset);
        batch
    }

    /// The Round a line ending at `offset` belongs to.
    pub fn round_at(&self, offset: u64) -> Option<u32> {
        self.rounds
            .iter()
            .rev()
            .find(|round| round.contains(offset))
            .map(|round| round.number)
    }

    /// The latest complete assistant item observed in `round_number`.
    pub fn latest_assistant(&self, round_number: u32) -> Option<&ActivityItem> {
        self.latest_assistant
            .as_ref()
            .filter(|assistant| assistant.round_number == round_number)
            .map(|assistant| &assistant.item)
    }

    /// The usage attributable to `round_number`, from the current running total.
    pub fn round_usage(&self, round_number: u32) -> Option<Usage> {
        self.checkpoint()
            .round_usage(round_number, &self.parser.facts().usage)
    }

    fn apply_chunk(&mut self, chunk: ReadChunk) -> ActivityBatch {
        let mut batch = ActivityBatch::default();
        let mut events: Vec<(ActivityEvent, u64)> = Vec::new();
        if let Some(end) = chunk.oversized_end {
            events.push((omitted_record_event(), end));
        }
        if let Some(text) = chunk.text {
            let mut line_end = chunk.base;
            for line in text.split_inclusive('\n') {
                line_end = line_end.saturating_add(line.len() as u64);
                for projected in self.parser.push_line(line.trim_end_matches('\n')) {
                    match projected {
                        Projected::Item(event) => events.push((event, line_end)),
                        // `#302` removes the Summary deliverable; the trailing text is not
                        // uploaded. The Round's canonical output is the real observed assistant
                        // item, captured at the settle boundary.
                        Projected::Summary(_) => {}
                    }
                }
            }
        }
        self.assign(events, &mut batch);
        self.fill_state(batch)
    }

    fn poll_chunk(&mut self, events_path: &Path, end: u64) -> (ActivityBatch, bool) {
        match read_new_lines(
            events_path,
            &mut self.offset,
            &mut self.oversized_scan,
            end,
        ) {
            Ok(chunk) => {
                if chunk.oversized_end.is_some() {
                    tracing::warn!(path = %events_path.display(), offset = self.offset, "oversized events.jsonl record omitted");
                }
                let more = chunk.more;
                (self.apply_chunk(chunk), more)
            }
            Err(error) => {
                // A failed final read has not established EOF. Retry on the existing poll.
                tracing::warn!(path = %events_path.display(), %error, "events.jsonl read failed");
                (self.fill_state(ActivityBatch::default()), true)
            }
        }
    }

    /// Drain one chunk of the ended stream. Unpaired calls are finalized only once there are
    /// no more complete events to read. Call again while `ended` is false.
    pub fn finish(&mut self, events_path: &Path) -> ActivityBatch {
        if self.finalized {
            return self.fill_state(ActivityBatch {
                ended: true,
                ..ActivityBatch::default()
            });
        }
        let (mut batch, more) = self.poll_chunk(events_path, u64::MAX);
        if more {
            return batch;
        }
        self.finalized = true;
        let offset = self.offset;
        let tail: Vec<_> = self
            .parser
            .finish()
            .into_iter()
            .filter_map(|projected| match projected {
                Projected::Item(event) => Some((event, offset)),
                Projected::Summary(_) => None,
            })
            .collect();
        self.assign(tail, &mut batch);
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
        let offset = self.offset;
        for (seq, event) in open {
            self.emit(event.into_incomplete(), seq, offset, batch);
        }
    }

    /// Assign `seq` values and update correlation state for parsed events.
    fn assign(&mut self, events: Vec<(ActivityEvent, u64)>, batch: &mut ActivityBatch) {
        let mut positions: HashMap<u64, usize> = HashMap::new();
        for (event, offset) in events {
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
            {
                let item = self.to_item(event, seq, offset);
                self.observe_assistant(&item);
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

    /// Keep the latest complete assistant message of its Round, so a settle output is real.
    fn observe_assistant(&mut self, item: &ActivityItem) {
        let Some(round) = item.round_number else {
            return;
        };
        let ActivityData::Message(message) = &item.data else {
            return;
        };
        if message.role != protocol::MessageRole::Assistant
            || message.status != ActivityStatus::Completed
        {
            return;
        }
        match &mut self.latest_assistant {
            Some(entry) if entry.round_number == round => {
                if item.seq >= entry.item.seq {
                    entry.item = item.clone();
                }
            }
            _ => {
                self.latest_assistant = Some(RoundAssistant {
                    round_number: round,
                    item: item.clone(),
                })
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
    fn emit(&self, event: ActivityEvent, seq: u64, offset: u64, batch: &mut ActivityBatch) {
        let item = self.to_item(event, seq, offset);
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

    /// Convert a parsed event and its assigned sequence into the canonical wire item, with the
    /// Round its byte offset belongs to.
    fn to_item(&self, event: ActivityEvent, seq: u64, offset: u64) -> ActivityItem {
        let parent_seq = event
            .parent_key
            .as_ref()
            .and_then(|key| self.seq_by_key.get(key).copied());
        ActivityItem {
            seq,
            data: event.data,
            round_number: self.round_at(offset),
            source_type: event.source_type,
            source_subtype: event.source_subtype,
            source_id: event.source_id,
            parent_seq,
            timestamp_ms: event.timestamp_ms,
        }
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

/// Bound the canonical final output text the settle report carries, exactly like one ordinary
/// Activity message.
pub fn bounded_output(text: String) -> String {
    super::bounded(text, MAX_OUTPUT_TEXT_BYTES)
}

/// Maximum bytes one poll may read, so a large or continuously growing file never turns a
/// single reconciliation tick into an unbounded read.
const POLL_READ_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Debug, Default)]
struct ReadChunk {
    text: Option<String>,
    /// Byte offset the chunk's first line starts at.
    base: u64,
    more: bool,
    /// Byte offset just past an oversized record's newline, when one was scanned.
    oversized_end: Option<u64>,
}

/// Read at most one chunk, advancing the candidate offset only past complete lines.
/// If a raw line exceeds the chunk, scan it incrementally without buffering it. Keep the
/// checkpoint at the start of that line until its newline is found, so a restart can
/// reproduce the omission and sequence number. `end` bounds the read: no byte at or past it is
/// consumed.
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
    // The safe boundary never extends past a byte the driver has not proven. A short file at
    // `end` means the settlement record has not yet been flushed; retry on the next poll.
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
                base: *offset,
                more: true,
                oversized_end: Some(*offset),
                ..ReadChunk::default()
            });
        }
        *oversized_scan = Some(start + bytes.len() as u64);
        return Ok(ReadChunk {
            base: *offset,
            more: full,
            ..ReadChunk::default()
        });
    }

    if let Some(newline) = bytes.iter().rposition(|byte| *byte == b'\n') {
        let complete = &bytes[..=newline];
        let base = start;
        *offset += complete.len() as u64;
        return Ok(ReadChunk {
            text: Some(String::from_utf8_lossy(complete).into_owned()),
            base,
            more: full,
            oversized_end: None,
        });
    }
    if full {
        *oversized_scan = Some(start + bytes.len() as u64);
    }
    Ok(ReadChunk {
        base: start,
        more: full,
        ..ReadChunk::default()
    })
}

#[cfg(test)]
mod tests;
