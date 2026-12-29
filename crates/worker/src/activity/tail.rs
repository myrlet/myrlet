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
//!
//! The module is split by responsibility: [`state`] owns the persisted cursor, parser and
//! checkpoint lifecycle, [`sequencer`] assigns `seq` and correlates logical items, [`rounds`]
//! consumes driver-boundary collectors and accumulates per-Round tool metrics, [`reader`]
//! performs bounded raw byte reads, [`payload`] holds merge/finalization helpers, and
//! [`boundaries`]/[`checkpoint`] own the one-way boundary channel and durable DTOs.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use protocol::ActivityItem;
use protocol::TaskId;

use super::{ActivityParser, RoundToolMetrics};
use crate::HarnessKind;

mod boundaries;
mod checkpoint;
mod payload;
mod reader;
mod rounds;
mod sequencer;
mod state;
#[cfg(test)]
mod tests;

pub use boundaries::RoundBoundaryStore;
pub use checkpoint::{
    load_activity_checkpoint, save_activity_checkpoint, ActivityCheckpoint, ActivityRoundCollector,
    PendingCorrelation, RoundToolMetricEntry, TerminalCorrelation,
};
pub use reader::process_output;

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

/// Incremental parser cursor, correlation state, Round provenance and tool metrics for one
/// Task's Activity stream.
pub struct ActivityTailer {
    kind: HarnessKind,
    parser: ActivityParser,
    /// Correlation key → the `seq` and optional Round bound at first observation.
    seq_by_key: HashMap<String, ItemIdentity>,
    /// Logical items started but not yet completed, keyed by their correlation key.
    open: HashMap<String, OpenItem>,
    /// Open correlation keys ordered by their first-observation sequence.
    open_order: BTreeMap<u64, String>,
    /// Open correlation entries omitted after the fixed entry budget was reached.
    omitted_pending_correlations: u64,
    /// Correlation keys whose item already reached a terminal state (completed or incomplete).
    terminal: HashSet<String>,
    /// Terminal correlation keys in completion order for fixed-budget eviction.
    terminal_order: VecDeque<String>,
    /// Terminal correlation tombstones omitted after the fixed entry budget was reached.
    omitted_terminal_correlations: u64,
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
