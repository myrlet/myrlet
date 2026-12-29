//! Tailer construction, cursor/parser lifecycle, and poll/finish driving.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use super::checkpoint::{
    ActivityCheckpoint, PendingCorrelation, RoundToolMetricEntry, TerminalCorrelation,
    MAX_CORRELATION_ENTRIES,
};
use super::payload::omitted_record_event;
use super::reader::{self, ReadChunk};
use super::{ActivityBatch, ActivityTailer, ItemIdentity, OpenItem};
use crate::activity::{ActivityParser, RoundToolMetrics, RunFacts};
use crate::HarnessKind;

impl ActivityTailer {
    pub fn new(kind: HarnessKind, checkpoint: ActivityCheckpoint) -> Self {
        let mut tailer = Self {
            kind,
            parser: ActivityParser::new(kind),
            seq_by_key: HashMap::new(),
            open: HashMap::new(),
            open_order: BTreeMap::new(),
            omitted_pending_correlations: 0,
            terminal: HashSet::new(),
            terminal_order: VecDeque::new(),
            omitted_terminal_correlations: 0,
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
            omitted_pending_correlations,
            terminal: terminal_entries,
            omitted_terminal_correlations,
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
        let mut open_order = BTreeMap::new();
        let mut pending = pending;
        pending.sort_by_key(|entry| entry.item.seq);
        let pending_overflow = pending.len().saturating_sub(MAX_CORRELATION_ENTRIES);
        let omitted_pending_correlations = omitted_pending_correlations
            .saturating_add(u64::try_from(pending_overflow).unwrap_or(u64::MAX));
        for pending in pending.into_iter().skip(pending_overflow) {
            let identity = ItemIdentity {
                seq: pending.item.seq,
                round_number: pending.item.round_number,
            };
            seq_by_key.insert(pending.key.clone(), identity);
            open_order.insert(pending.item.seq, pending.key.clone());
            open.insert(pending.key, OpenItem { item: pending.item });
        }
        let mut terminal = HashSet::new();
        let mut terminal_order = VecDeque::new();
        let mut terminal_entries = terminal_entries;
        terminal_entries.sort_by_key(|entry| entry.seq);
        let terminal_overflow = terminal_entries
            .len()
            .saturating_sub(MAX_CORRELATION_ENTRIES);
        let omitted_terminal_correlations = omitted_terminal_correlations
            .saturating_add(u64::try_from(terminal_overflow).unwrap_or(u64::MAX));
        for tombstone in terminal_entries.into_iter().skip(terminal_overflow) {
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
            terminal_order.push_back(tombstone.key.clone());
            terminal.insert(tombstone.key);
        }
        self.parser = if restored {
            ActivityParser::restored_with(self.kind, facts, parser_state.as_ref())
        } else {
            ActivityParser::new(self.kind)
        };
        self.seq_by_key = seq_by_key;
        self.open = open;
        self.open_order = open_order;
        self.omitted_pending_correlations = omitted_pending_correlations;
        self.terminal = terminal;
        self.terminal_order = terminal_order;
        self.omitted_terminal_correlations = omitted_terminal_correlations;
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
    pub fn with_task_id(mut self, task_id: protocol::TaskId) -> Self {
        self.task_id = Some(task_id);
        self
    }

    /// Consume immutable Round boundaries published by the serialized driver.
    pub fn with_boundaries(mut self, boundaries: Arc<super::RoundBoundaryStore>) -> Self {
        self.shared_boundaries = Some(boundaries);
        self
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
            omitted_pending_correlations: self.omitted_pending_correlations,
            terminal,
            omitted_terminal_correlations: self.omitted_terminal_correlations,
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

    /// Run-time facts observed so far (model, session, turn identity).
    pub fn facts(&self) -> &RunFacts {
        self.parser.facts()
    }

    /// Read one bounded chunk of complete lines. A trailing partial line is deferred.
    ///
    /// Activity reads the native stream on its own and never waits for a lifecycle boundary; it
    /// snapshots whatever immutable collectors the driver has already published before parsing.
    pub fn poll(&mut self, events_path: &Path) -> ActivityBatch {
        self.sync_boundaries();
        self.poll_chunk(events_path, u64::MAX).0
    }

    fn apply_chunk(&mut self, chunk: ReadChunk) -> ActivityBatch {
        let mut batch = ActivityBatch::default();
        let mut events: Vec<(crate::activity::ActivityEvent, u64)> = Vec::new();
        if let Some(end) = chunk.oversized_end {
            events.push((omitted_record_event(), end));
        }
        if let Some(text) = chunk.text {
            for (line, line_end) in text.split_terminator('\n').zip(chunk.line_ends) {
                for event in self.parser.push_line(line) {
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

    fn fill_state(&self, mut batch: ActivityBatch) -> ActivityBatch {
        batch.offset = self.offset;
        batch.next_seq = self.next_seq;
        batch
    }

    pub(super) fn take_seq(&mut self) -> Option<u64> {
        let seq = self.next_seq;
        self.next_seq = seq.checked_add(1)?;
        Some(seq)
    }
}
