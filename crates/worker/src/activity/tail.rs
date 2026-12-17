//! Incremental Activity capture from a Task's `events.jsonl`.
//!
//! The adapter captures the Harness's stdout into the Task directory, so a Worker crash
//! never breaks the Harness. This tailer reads only complete new lines past the **persisted**
//! byte offset and turns them into an ordered Activity timeline: `seq` is assigned in order of
//! first observation starting at `0`. An event with a correlation key updates one logical item,
//! so a start, a progress heartbeat and a completion keep the same `seq`; an item still open
//! when handling ends is re-emitted as `incomplete`.
//!
//! Activity remains one Task-global timeline on its own cursor. Optional Round provenance
//! comes from immutable collectors the serialized execution driver creates at the actual
//! Round boundary; Activity consumes them one way and never asks the driver or Lifecycle to
//! wait. A logical item keeps the attribution bound at its first observation, and an item
//! whose origin cannot be proven stays unattributed.
//!
//! The tailer keeps parser state and never re-uploads. Reading advances the in-memory offset as
//! soon as complete lines are seen; that offset is only a candidate checkpoint. Persist it only
//! after all read entries have been accepted, so a failed upload is retried from the same place.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use protocol::{ActivityData, ActivityItem, ActivityStatus, TaskId, MAX_OUTPUT_TEXT_BYTES};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use super::{message_event, ActivityEvent, ActivityParser, RunFacts};
use crate::HarnessKind;

/// One immutable Round boundary the serialized driver observed in `events.jsonl`.
///
/// The driver creates it with the bound `task_id`, `round_number`, and `start_offset` when it
/// opens the Round, and closes it with `end_offset` when the Round settles. Later observations
/// consume it one way for provenance only; no Activity read or failure feeds back into Round
/// or Lifecycle handling.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityRoundCollector {
    pub task_id: TaskId,
    pub round_number: u32,
    pub start_offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_offset: Option<u64>,
}

impl ActivityRoundCollector {
    fn covers(&self, offset: u64) -> bool {
        offset > self.start_offset && self.end_offset.is_none_or(|end| offset <= end)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RoundBoundaryUpdate {
    Begin(ActivityRoundCollector),
    Settle {
        task_id: TaskId,
        round_number: u32,
        end_offset: u64,
    },
}

/// One-way boundary publication from the driver to Activity.
///
/// The driver only pushes immutable updates into a lock-free unbounded channel; it never takes
/// a lock or waits for Activity. The receive-side mutex is touched only when the Activity
/// tailer drains queued updates, so a slow or failed Activity poll cannot block `begin`/`settle`.
/// Durable recovery reads the same boundary offsets from the Task's lifecycle Round record
/// instead of depending on Activity uploads.
#[derive(Debug)]
pub struct RoundBoundaryStore {
    updates: UnboundedSender<RoundBoundaryUpdate>,
    received: Mutex<UnboundedReceiver<RoundBoundaryUpdate>>,
}

impl RoundBoundaryStore {
    pub fn new() -> Self {
        let (updates, received) = mpsc::unbounded_channel();
        Self {
            updates,
            received: Mutex::new(received),
        }
    }

    /// Bind one immutable collector for a Round at its observed start offset.
    pub fn begin(&self, task_id: TaskId, round_number: u32, start_offset: u64) {
        if round_number == 0 {
            return;
        }
        let _ = self
            .updates
            .send(RoundBoundaryUpdate::Begin(ActivityRoundCollector {
                task_id,
                round_number,
                start_offset,
                end_offset: None,
            }));
    }

    /// Close an existing collector at the Round's observed settlement offset.
    pub fn settle(&self, task_id: &TaskId, round_number: u32, end_offset: u64) {
        let _ = self.updates.send(RoundBoundaryUpdate::Settle {
            task_id: task_id.clone(),
            round_number,
            end_offset,
        });
    }

    /// Drain queued updates without touching any lock the driver uses.
    fn drain_updates(&self) -> Vec<RoundBoundaryUpdate> {
        let mut received = self.received.lock().unwrap_or_else(PoisonError::into_inner);
        let mut updates = Vec::new();
        while let Ok(update) = received.try_recv() {
            updates.push(update);
        }
        updates
    }
}

impl Default for RoundBoundaryStore {
    fn default() -> Self {
        Self::new()
    }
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
    /// Whether every byte before a requested boundary was actually consumed. A lifecycle
    /// boundary remains authoritative even when this is false; only observed evidence
    /// (a Round's final output and Usage) is withheld.
    pub reached: bool,
}

impl ActivityBatch {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// A display checkpoint. Restart resumes from the observed offset with the last run facts and
/// the outstanding open items, including their last observed wire payload. Never replay
/// historical bytes.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityCheckpoint {
    /// Bytes of `events.jsonl` the tailer has parsed.
    pub offset: u64,
    /// The next free sequence number (monotonic; never reused).
    pub next_seq: u64,
    /// Logical items started but not yet completed, with the seq, payload and optional Round
    /// attribution they already hold.
    pub pending: Vec<PendingCorrelation>,
    /// Minimal tombstones for terminal correlation keys with a native `sourceId`: only the
    /// key and assigned `seq`, so late duplicates after restart cannot allocate another row or
    /// rewrite the terminal one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminal: Vec<TerminalCorrelation>,
    /// Run facts observed so far (model, session). Usage is not an Activity concern.
    pub facts: RunFacts,
    /// Immutable Round collectors persisted with their observed byte intervals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rounds: Vec<ActivityRoundCollector>,
}

/// One started-but-unpaired logical item with its last observed wire payload, so a
/// completion or a restart finalization keeps its seq, attribution and prior evidence.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingCorrelation {
    pub key: String,
    pub item: ActivityItem,
}

/// One completed or interrupted correlation key retained after its item is terminal.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalCorrelation {
    pub key: String,
    pub seq: u64,
}

impl ActivityCheckpoint {
    /// The checkpoint of a Task that has not uploaded anything yet.
    pub fn fresh() -> Self {
        Self {
            offset: 0,
            next_seq: 0,
            pending: Vec::new(),
            terminal: Vec::new(),
            facts: RunFacts::default(),
            rounds: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ItemIdentity {
    seq: u64,
    round_number: Option<u32>,
}

struct OpenItem {
    item: ActivityItem,
}

pub struct ActivityTailer {
    parser: ActivityParser,
    /// Correlation key → the `seq` and optional Round bound at first observation.
    seq_by_key: HashMap<String, ItemIdentity>,
    /// Logical items started but not yet completed, keyed by their correlation key.
    open: HashMap<String, OpenItem>,
    /// Correlation keys whose item already reached a terminal state (completed or incomplete).
    terminal: HashSet<String>,
    /// Immutable Round collectors from the execution boundary, persisted in the checkpoint.
    round_collectors: Vec<ActivityRoundCollector>,
    /// The Task this tailer belongs to, when bound; collectors for another Task are ignored.
    task_id: Option<TaskId>,
    /// Optional live boundary store published by the serialized driver.
    shared_boundaries: Option<Arc<RoundBoundaryStore>>,
    offset: u64,
    // Scan past an oversized record without checkpointing a partial line.
    oversized_scan: Option<u64>,
    next_seq: u64,
    finalized: bool,
}

impl ActivityTailer {
    pub fn new(kind: HarnessKind, checkpoint: ActivityCheckpoint) -> Self {
        let restored = checkpoint.offset > 0
            || checkpoint.next_seq > 0
            || !checkpoint.pending.is_empty()
            || !checkpoint.terminal.is_empty()
            || checkpoint.facts != RunFacts::default();
        let mut seq_by_key = HashMap::new();
        let mut open = HashMap::new();
        for pending in checkpoint.pending {
            let identity = ItemIdentity {
                seq: pending.item.seq,
                round_number: pending.item.round_number,
            };
            seq_by_key.insert(pending.key.clone(), identity);
            open.insert(pending.key, OpenItem { item: pending.item });
        }
        let mut terminal = HashSet::new();
        for tombstone in checkpoint.terminal {
            if open.contains_key(&tombstone.key) {
                continue;
            }
            seq_by_key.insert(
                tombstone.key.clone(),
                ItemIdentity {
                    seq: tombstone.seq,
                    round_number: None,
                },
            );
            terminal.insert(tombstone.key);
        }
        let parser = if restored {
            ActivityParser::restored(kind, checkpoint.facts)
        } else {
            ActivityParser::new(kind)
        };
        Self {
            parser,
            seq_by_key,
            open,
            terminal,
            round_collectors: checkpoint.rounds,
            task_id: None,
            shared_boundaries: None,
            offset: checkpoint.offset,
            oversized_scan: None,
            next_seq: checkpoint.next_seq,
            finalized: false,
        }
    }

    /// Bind this tailer to its Task so only collectors bound to that Task can attribute items.
    pub fn with_task_id(mut self, task_id: TaskId) -> Self {
        self.task_id = Some(task_id);
        self
    }

    /// Consume immutable Round boundaries published by the serialized driver.
    pub fn with_boundaries(mut self, boundaries: Arc<RoundBoundaryStore>) -> Self {
        self.shared_boundaries = Some(boundaries);
        self
    }

    /// Merge one immutable collector without ever revising an observed start or attribution.
    fn merge_collector(&mut self, collector: ActivityRoundCollector) {
        if collector.round_number == 0 {
            return;
        }
        if self
            .task_id
            .as_ref()
            .is_some_and(|task_id| *task_id != collector.task_id)
        {
            return;
        }
        if let Some(existing) = self.round_collectors.iter_mut().find(|stored| {
            stored.round_number == collector.round_number && stored.task_id == collector.task_id
        }) {
            if existing.end_offset.is_none() {
                existing.end_offset = collector.end_offset;
            }
        } else {
            self.round_collectors.push(collector);
        }
    }

    /// Merge incoming collectors without ever revising an observed start or attribution.
    pub fn sync_collectors(&mut self, incoming: Vec<ActivityRoundCollector>) {
        for collector in incoming {
            self.merge_collector(collector);
        }
        self.round_collectors
            .sort_by_key(|collector| (collector.start_offset, collector.round_number));
    }

    fn close_collector(&mut self, task_id: &TaskId, round_number: u32, end_offset: u64) {
        if self.task_id.as_ref().is_some_and(|bound| bound != task_id) {
            return;
        }
        if let Some(collector) = self.round_collectors.iter_mut().find(|collector| {
            collector.task_id == *task_id && collector.round_number == round_number
        }) {
            if collector.end_offset.is_none() {
                collector.end_offset = Some(end_offset.max(collector.start_offset));
            }
        }
    }

    fn sync_boundaries(&mut self) {
        if let Some(boundaries) = &self.shared_boundaries {
            let updates = boundaries.drain_updates();
            if !updates.is_empty() {
                for update in updates {
                    match update {
                        RoundBoundaryUpdate::Begin(collector) => self.merge_collector(collector),
                        RoundBoundaryUpdate::Settle {
                            task_id,
                            round_number,
                            end_offset,
                        } => self.close_collector(&task_id, round_number, end_offset),
                    }
                }
                self.round_collectors
                    .sort_by_key(|collector| (collector.start_offset, collector.round_number));
            }
        }
    }

    /// The immutable collector covering a line's observed end offset, bound to this Task.
    fn round_at(&self, offset: u64) -> Option<u32> {
        self.round_collectors
            .iter()
            .rev()
            .find(|collector| {
                self.task_id
                    .as_ref()
                    .is_none_or(|task_id| *task_id == collector.task_id)
                    && collector.covers(offset)
            })
            .map(|collector| collector.round_number)
    }

    /// Candidate checkpoint covering everything read so far; persist only after all read entries
    /// have been accepted.
    pub fn checkpoint(&self) -> ActivityCheckpoint {
        let mut pending: Vec<_> = self
            .open
            .iter()
            .map(|(key, open)| PendingCorrelation {
                key: key.clone(),
                item: open.item.clone(),
            })
            .collect();
        pending.sort_by_key(|entry| entry.item.seq);
        let mut terminal: Vec<_> = self
            .terminal
            .iter()
            .filter_map(|key| {
                self.seq_by_key
                    .get(key)
                    .map(|identity| TerminalCorrelation {
                        key: key.clone(),
                        seq: identity.seq,
                    })
            })
            .collect();
        terminal.sort_by_key(|entry| entry.seq);
        ActivityCheckpoint {
            offset: self.offset,
            next_seq: self.next_seq,
            pending,
            terminal,
            facts: self.parser.facts().clone(),
            rounds: self.round_collectors.clone(),
        }
    }

    /// Run-time facts observed so far (model, session, turn identity).
    pub fn facts(&self) -> &RunFacts {
        self.parser.facts()
    }

    /// Read one bounded chunk of complete lines. A trailing partial line is deferred.
    ///
    /// Read one bounded chunk of complete lines. Activity reads the native stream on its own
    /// and never waits for a lifecycle boundary; it snapshots whatever immutable collectors the
    /// driver has already published before parsing.
    pub fn poll(&mut self, events_path: &Path) -> ActivityBatch {
        self.sync_boundaries();
        self.poll_chunk(events_path, u64::MAX).0
    }

    fn apply_chunk(&mut self, chunk: ReadChunk) -> ActivityBatch {
        let mut batch = ActivityBatch::default();
        let mut events: Vec<(ActivityEvent, u64)> = Vec::new();
        if let Some(end) = chunk.oversized_end {
            events.push((omitted_record_event(), end));
        }
        if let Some(text) = chunk.text {
            let mut line_end = chunk.base;
            let mut raw_lengths = chunk.line_lengths.into_iter();
            for line in text.split_inclusive('\n') {
                // Offsets are raw `events.jsonl` bytes. Lossy UTF-8 decoding can expand an
                // invalid byte to a 3-byte U+FFFD, so never derive the next offset from the
                // decoded string's length.
                let raw_length = raw_lengths.next().unwrap_or(line.len() as u64);
                line_end = line_end.saturating_add(raw_length);
                for event in self.parser.push_line(line.trim_end_matches('\n')) {
                    events.push((event, line_end));
                }
            }
        }
        self.assign(events, &mut batch);
        self.fill_state(batch)
    }

    fn poll_chunk(&mut self, events_path: &Path, end: u64) -> (ActivityBatch, bool) {
        match read_new_lines(events_path, &mut self.offset, &mut self.oversized_scan, end) {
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
        self.sync_boundaries();
        let (mut batch, more) = self.poll_chunk(events_path, u64::MAX);
        if more {
            return batch;
        }
        self.finalized = true;
        self.parser.finish();
        self.finalize_open(&mut batch);
        batch.ended = true;
        self.fill_state(batch)
    }

    /// Re-emit every still-open item as `incomplete`, preserving its seq, payload, Round
    /// attribution and order. Restored open items carry the checkpointed payload, so this is
    /// the same finalization a non-restarted tailer produces.
    fn finalize_open(&mut self, batch: &mut ActivityBatch) {
        let mut open = Vec::with_capacity(self.open.len());
        for (key, item) in std::mem::take(&mut self.open) {
            if item.item.source_id.is_some() && self.seq_by_key.contains_key(&key) {
                self.terminal.insert(key);
            }
            open.push(item.item);
        }
        open.sort_by_key(|item| item.seq);
        for mut item in open {
            mark_incomplete(&mut item);
            if let Some(existing) = batch.items.iter_mut().find(|stored| stored.seq == item.seq) {
                *existing = item;
            } else {
                let seq = item.seq;
                batch.items.push(item);
                batch.last_seq = Some(batch.last_seq.map_or(seq, |stored| stored.max(seq)));
            }
        }
    }

    /// Assign `seq` values and update correlation state for parsed events.
    fn assign(&mut self, events: Vec<(ActivityEvent, u64)>, batch: &mut ActivityBatch) {
        let mut positions: HashMap<u64, usize> = HashMap::new();
        for (mut event, offset) in events {
            if let Some(key) = event.key.as_deref() {
                // A late progress/start/completion observation must never reopen, duplicate,
                // or overwrite a key that already reached a terminal state (completed or
                // incomplete), including after a checkpoint restore.
                if self.terminal.contains(key) {
                    continue;
                }
                if event.status == Some(ActivityStatus::Running)
                    && self.seq_by_key.contains_key(key)
                    && !self.open.contains_key(key)
                {
                    continue;
                }
                if let Some(open) = self.open.get(key) {
                    merge_missing_payload(&open.item.data, &mut event.data);
                }
            }
            let identity = match &event.key {
                Some(key) => match self.seq_by_key.get(key) {
                    Some(identity) => *identity,
                    None => {
                        let identity = ItemIdentity {
                            seq: self.take_seq(),
                            round_number: self.round_at(offset),
                        };
                        self.seq_by_key.insert(key.clone(), identity);
                        identity
                    }
                },
                None => ItemIdentity {
                    seq: self.take_seq(),
                    round_number: self.round_at(offset),
                },
            };
            let seq = identity.seq;
            let round_number = identity.round_number;
            let key = event.key.clone();
            let status = event.status;
            let item = self.to_item(event, seq, round_number);
            self.track_open(key, status, &item);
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

    fn track_open(
        &mut self,
        key: Option<String>,
        status: Option<ActivityStatus>,
        item: &ActivityItem,
    ) {
        let Some(key) = key else {
            // A keyless running item cannot be paired later; finalize it under a synthetic key
            // so an interrupted one-shot still becomes incomplete.
            if status == Some(ActivityStatus::Running) {
                self.open.insert(
                    format!("@seq:{}", item.seq),
                    OpenItem { item: item.clone() },
                );
            }
            return;
        };
        match status {
            Some(ActivityStatus::Running) => {
                self.open.insert(key, OpenItem { item: item.clone() });
            }
            Some(ActivityStatus::Completed) | Some(ActivityStatus::Incomplete) => {
                self.open.remove(&key);
                // Only native-ID correlations are stable across restarts. Positional fallback
                // keys (such as Pi messages without a native id) can legitimately repeat.
                if item.source_id.is_some() && self.seq_by_key.contains_key(&key) {
                    self.terminal.insert(key);
                }
            }
            None => {}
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

    /// Convert a parsed event and its assigned sequence into the canonical wire item, with
    /// the optional Round attribution bound for its logical identity.
    fn to_item(&self, event: ActivityEvent, seq: u64, round_number: Option<u32>) -> ActivityItem {
        let parent_seq = event
            .parent_key
            .as_ref()
            .and_then(|key| self.seq_by_key.get(key).map(|identity| identity.seq));
        ActivityItem {
            seq,
            data: event.data,
            round_number,
            source_type: event.source_type,
            source_subtype: event.source_subtype,
            source_id: event.source_id,
            parent_seq,
            timestamp_ms: event.timestamp_ms,
            received_at_ms: None,
        }
    }
}

/// Mark a restored or interrupted item incomplete without changing its retained payload.
fn mark_incomplete(item: &mut ActivityItem) {
    match &mut item.data {
        ActivityData::Message(data) => data.status = ActivityStatus::Incomplete,
        ActivityData::Reasoning(data) => data.status = ActivityStatus::Incomplete,
        ActivityData::ToolCall(data) => data.status = ActivityStatus::Incomplete,
        ActivityData::BackgroundTask(data) => data.status = ActivityStatus::Incomplete,
        _ => {}
    }
}

/// Keep prior observed display-safe payload fields when a later observation (for example a
/// completion after restart, whose parser state was not persisted) omits them.
fn merge_missing_payload(previous: &ActivityData, current: &mut ActivityData) {
    match (previous, current) {
        (ActivityData::Message(previous), ActivityData::Message(current)) => {
            if current.text.trim().is_empty() && !previous.text.trim().is_empty() {
                current.text = previous.text.clone();
            }
            if current.is_synthetic.is_none() {
                current.is_synthetic = previous.is_synthetic;
            }
        }
        (ActivityData::Reasoning(previous), ActivityData::Reasoning(current)) => {
            if current.text.is_none() {
                current.text = previous.text.clone();
            }
            if current.display_summary.is_none() {
                current.display_summary = previous.display_summary.clone();
            }
            if current.duration_ms.is_none() {
                current.duration_ms = previous.duration_ms;
            }
            if current.estimated_tokens.is_none() {
                current.estimated_tokens = previous.estimated_tokens;
            }
        }
        (ActivityData::ToolCall(previous), ActivityData::ToolCall(current)) => {
            if placeholder_tool_name(&current.name) {
                current.name = previous.name.clone();
            }
            if current.input.is_none() {
                current.input = previous.input.clone();
            }
            if current.output.is_none() {
                current.output = previous.output.clone();
            }
            if current.progress.is_none() {
                current.progress = previous.progress.clone();
            }
            if current.duration_ms.is_none() {
                current.duration_ms = previous.duration_ms;
            }
            if current.is_error.is_none() {
                current.is_error = previous.is_error;
            }
        }
        (ActivityData::BackgroundTask(previous), ActivityData::BackgroundTask(current)) => {
            if current.task_id.is_empty() || current.task_id == "unknown" {
                current.task_id = previous.task_id.clone();
            }
            if current.description.is_none() {
                current.description = previous.description.clone();
            }
            if current.reported_status.is_none() {
                current.reported_status = previous.reported_status.clone();
            }
            if current.summary.is_none() {
                current.summary = previous.summary.clone();
            }
            if current.duration_ms.is_none() {
                current.duration_ms = previous.duration_ms;
            }
        }
        _ => {}
    }
}

fn placeholder_tool_name(name: &str) -> bool {
    matches!(name, "" | "unknown" | "mcp_tool_call" | "web_search")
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

/// Only a complete UTF-8 output inside the reporting limit can be a process Round Result.
pub fn process_output(path: &Path) -> Option<String> {
    let mut text = String::new();
    let file = crate::private_file::open_private_readonly(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    file.take(MAX_OUTPUT_TEXT_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= MAX_OUTPUT_TEXT_BYTES && !text.trim().is_empty()).then_some(text)
}

/// Maximum bytes one poll may read, so a large or continuously growing file never turns a
/// single reconciliation tick into an unbounded read.
const POLL_READ_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Debug, Default)]
struct ReadChunk {
    text: Option<String>,
    /// Raw byte length of each complete line in `text`, including its trailing newline.
    line_lengths: Vec<u64>,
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
        let mut line_lengths = Vec::new();
        let mut line_start = 0usize;
        for (index, byte) in complete.iter().enumerate() {
            if *byte == b'\n' {
                line_lengths.push((index - line_start + 1) as u64);
                line_start = index + 1;
            }
        }
        *offset += complete.len() as u64;
        return Ok(ReadChunk {
            text: Some(String::from_utf8_lossy(complete).into_owned()),
            line_lengths,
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

/// Persist the Activity checkpoint beside the Task record. Lifecycle never writes this file.
pub fn save_activity_checkpoint(
    path: &std::path::Path,
    checkpoint: &ActivityCheckpoint,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(checkpoint).map_err(|error| error.to_string())?;
    protocol::write_private_file_atomic(path, &bytes).map_err(|error| error.to_string())
}

/// Load an Activity checkpoint. A missing or corrupt file starts empty; it does not affect
/// lifecycle recovery.
pub fn load_activity_checkpoint(path: &std::path::Path) -> ActivityCheckpoint {
    let Ok(bytes) = std::fs::read(path) else {
        return ActivityCheckpoint::fresh();
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|_| ActivityCheckpoint::fresh())
}
