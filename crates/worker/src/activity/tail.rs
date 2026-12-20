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

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use protocol::{ActivityItem, ActivityStatus, TaskId};

use super::{ActivityEvent, ActivityParser, RoundToolMetrics, RunFacts};
use crate::HarnessKind;

mod boundaries;
mod checkpoint;
mod payload;
mod reader;

pub use boundaries::RoundBoundaryStore;
pub use checkpoint::{
    load_activity_checkpoint, save_activity_checkpoint, ActivityCheckpoint, ActivityRoundCollector,
    PendingCorrelation, RoundToolMetricEntry, TerminalCorrelation,
};
pub use reader::process_output;

use boundaries::RoundBoundaryUpdate;
use payload::{mark_incomplete, merge_missing_payload, omitted_record_event};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ItemIdentity {
    seq: u64,
    round_number: Option<u32>,
}

struct OpenItem {
    item: ActivityItem,
}

pub struct ActivityTailer {
    kind: HarnessKind,
    parser: ActivityParser,
    /// Correlation key → the `seq` and optional Round bound at first observation.
    seq_by_key: HashMap<String, ItemIdentity>,
    /// Logical items started but not yet completed, keyed by their correlation key.
    open: HashMap<String, OpenItem>,
    /// Correlation keys whose item already reached a terminal state (completed or incomplete).
    terminal: HashSet<String>,
    /// Immutable Round collectors from the execution boundary, persisted in the checkpoint.
    round_collectors: Vec<ActivityRoundCollector>,
    /// Completed tool-call counters per Round, from `toolCall` status transitions.
    tool_metrics: BTreeMap<u32, RoundToolMetrics>,
    /// Rounds whose observed byte range was not completely available for tool metrics.
    incomplete_tool_rounds: HashSet<u32>,
    /// Bytes before this offset predate tool-metric tracking and cannot be reconstructed.
    untracked_tool_before: Option<u64>,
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

/// A completion arriving after a checkpoint restore can lack the parser's in-memory start
/// time. The open item kept its first-observation start timestamp; use it only when the
/// completion carries a strictly later native timestamp, so no false zero-duration is made.
fn fill_restored_tool_duration(previous_item: &ActivityItem, event: &mut ActivityEvent) {
    let (protocol::ActivityData::ToolCall(previous), protocol::ActivityData::ToolCall(current)) =
        (&previous_item.data, &mut event.data)
    else {
        return;
    };
    let _ = previous;
    if current.status != ActivityStatus::Completed || current.duration_ms.is_some() {
        return;
    }
    let Some(started_ms) = previous_item.timestamp_ms else {
        return;
    };
    let Some(completed_ms) = event.timestamp_ms else {
        return;
    };
    if completed_ms > started_ms {
        current.duration_ms = Some((completed_ms - started_ms) as u64);
    }
}

impl ActivityTailer {
    pub fn new(kind: HarnessKind, checkpoint: ActivityCheckpoint) -> Self {
        let mut tailer = Self {
            kind,
            parser: ActivityParser::new(kind),
            seq_by_key: HashMap::new(),
            open: HashMap::new(),
            terminal: HashSet::new(),
            round_collectors: Vec::new(),
            tool_metrics: BTreeMap::new(),
            incomplete_tool_rounds: HashSet::new(),
            untracked_tool_before: None,
            task_id: None,
            shared_boundaries: None,
            offset: 0,
            oversized_scan: None,
            next_seq: 0,
            finalized: false,
        };
        tailer.rewind_to(checkpoint);
        tailer
    }

    /// Discard uncommitted in-memory parse progress by restoring an earlier checkpoint,
    /// keeping the Task binding and one-way boundary channel intact.
    pub fn rewind_to(&mut self, checkpoint: ActivityCheckpoint) {
        let ActivityCheckpoint {
            offset,
            next_seq,
            pending,
            terminal: terminal_entries,
            facts,
            parser_state,
            rounds,
            tool_metrics,
            incomplete_tool_rounds,
            tool_metrics_tracked,
        } = checkpoint;
        let restored = offset > 0
            || next_seq > 0
            || !pending.is_empty()
            || !terminal_entries.is_empty()
            || facts != RunFacts::default();
        let mut seq_by_key = HashMap::new();
        let mut open = HashMap::new();
        for pending in pending {
            let identity = ItemIdentity {
                seq: pending.item.seq,
                round_number: pending.item.round_number,
            };
            seq_by_key.insert(pending.key.clone(), identity);
            open.insert(pending.key, OpenItem { item: pending.item });
        }
        let mut terminal = HashSet::new();
        for tombstone in terminal_entries {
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
        self.parser = if restored {
            ActivityParser::restored_with(self.kind, facts, parser_state.as_ref())
        } else {
            ActivityParser::new(self.kind)
        };
        self.seq_by_key = seq_by_key;
        self.open = open;
        self.terminal = terminal;
        self.round_collectors = rounds;
        self.tool_metrics = tool_metrics
            .into_iter()
            .map(|entry| {
                (
                    entry.round_number,
                    RoundToolMetrics {
                        duration_ms: entry.duration_ms,
                        call_count: entry.call_count,
                        error_count: entry.error_count,
                    },
                )
            })
            .collect();
        self.incomplete_tool_rounds = incomplete_tool_rounds.into_iter().collect();
        // A checkpoint written before tool tracking cannot reconstruct earlier bytes.
        self.untracked_tool_before = (!tool_metrics_tracked && offset > 0).then_some(offset);
        if let Some(before) = self.untracked_tool_before {
            for collector in &self.round_collectors {
                if collector.start_offset < before {
                    self.incomplete_tool_rounds.insert(collector.round_number);
                }
            }
        }
        self.offset = offset;
        self.oversized_scan = None;
        self.next_seq = next_seq;
        self.finalized = false;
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
            if self
                .untracked_tool_before
                .is_some_and(|before| collector.start_offset < before)
                || collector.start_offset < self.offset
            {
                self.incomplete_tool_rounds.insert(collector.round_number);
            }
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
                let closed_end = end_offset.max(collector.start_offset);
                collector.end_offset = Some(closed_end);
                if self.offset > closed_end {
                    self.incomplete_tool_rounds.insert(round_number);
                }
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
            parser_state: self.parser.state(),
            rounds: self.round_collectors.clone(),
            tool_metrics: self
                .tool_metrics
                .iter()
                .map(|(round_number, metrics)| RoundToolMetricEntry {
                    round_number: *round_number,
                    duration_ms: metrics.duration_ms,
                    call_count: metrics.call_count,
                    error_count: metrics.error_count,
                })
                .collect(),
            incomplete_tool_rounds: {
                let mut rounds: Vec<u32> = self.incomplete_tool_rounds.iter().copied().collect();
                rounds.sort_unstable();
                rounds
            },
            tool_metrics_tracked: true,
        }
    }

    /// Tool-call metrics for every closed Round whose observed byte range has been fully
    /// parsed. A closed Round with no completed tool call reports an observed zero.
    pub fn settled_tool_metrics(&mut self) -> Vec<(u32, RoundToolMetrics)> {
        self.sync_boundaries();
        let mut out = Vec::new();
        for collector in &self.round_collectors {
            if self
                .task_id
                .as_ref()
                .is_some_and(|task_id| *task_id != collector.task_id)
            {
                continue;
            }
            let Some(end_offset) = collector.end_offset else {
                continue;
            };
            if self.offset < end_offset
                || self
                    .incomplete_tool_rounds
                    .contains(&collector.round_number)
            {
                continue;
            }
            out.push((
                collector.round_number,
                self.tool_metrics
                    .get(&collector.round_number)
                    .copied()
                    .unwrap_or_default(),
            ));
        }
        out.sort_by_key(|(round_number, _)| *round_number);
        out
    }

    /// Record a completed tool-call item against the immutable Round provenance assigned
    /// when its logical item was first observed. Unknown native duration contributes zero
    /// duration but still counts; provenance is never re-derived at completion time.
    /// Mark every Round whose observed byte range overlaps `[start, end)` as having
    /// incomplete tool observation (for example a record omitted for size).
    fn mark_incomplete_span(&mut self, start: u64, end: u64) {
        let rounds: Vec<u32> = self
            .round_collectors
            .iter()
            .filter(|collector| {
                end > collector.start_offset
                    && collector.end_offset.is_none_or(|closed| start < closed)
            })
            .map(|collector| collector.round_number)
            .collect();
        self.incomplete_tool_rounds.extend(rounds);
    }

    fn record_completed_tool(&mut self, round_number: u32, data: &protocol::ToolCallData) {
        let entry = self.tool_metrics.entry(round_number).or_default();
        entry.call_count = entry.call_count.saturating_add(1);
        if data.is_error == Some(true) {
            entry.error_count = entry.error_count.saturating_add(1);
        }
        if let Some(duration_ms) = data.duration_ms {
            entry.duration_ms = entry.duration_ms.saturating_add(duration_ms);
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

    fn apply_chunk(&mut self, chunk: reader::ReadChunk) -> ActivityBatch {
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
        let record_start = self.oversized_scan.unwrap_or(self.offset);
        match reader::read_new_lines(events_path, &mut self.offset, &mut self.oversized_scan, end) {
            Ok(chunk) => {
                if let Some(oversized_end) = chunk.oversized_end {
                    self.mark_incomplete_span(record_start, oversized_end);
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
                    fill_restored_tool_duration(&open.item, &mut event);
                    merge_missing_payload(&open.item.data, &mut event.data);
                    // A completion after restart keeps the logical item's first observed
                    // display timestamp; duration above still uses the completion timestamp.
                    if matches!(event.data, protocol::ActivityData::ToolCall(_))
                        && event.status == Some(ActivityStatus::Completed)
                    {
                        event.timestamp_ms = open.item.timestamp_ms.or(event.timestamp_ms);
                    }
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
            if let protocol::ActivityData::ToolCall(data) = &item.data {
                if data.status == ActivityStatus::Completed {
                    if let Some(round_number) = item.round_number {
                        self.record_completed_tool(round_number, data);
                    }
                }
            }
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

#[cfg(test)]
mod tests;
