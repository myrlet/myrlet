//! Persisted Activity checkpoint DTOs and their JSON file boundary.

use std::io::Read;
use std::path::Path;

use protocol::{ActivityItem, TaskId};

use crate::activity::RunFacts;

/// Maximum serialized Activity checkpoint size accepted on restart.
pub(super) const MAX_CHECKPOINT_BYTES: usize = 4 * 1024 * 1024;
/// Fixed budget for each persisted correlation vector (pending entries and terminal tombstones).
pub(super) const MAX_CORRELATION_ENTRIES: usize = 4096;

fn is_zero(value: &u64) -> bool {
    *value == 0
}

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
    pub(super) fn covers(&self, offset: u64) -> bool {
        offset > self.start_offset && self.end_offset.is_none_or(|end| offset <= end)
    }
}

/// A display checkpoint. Restart resumes from the observed offset with the last run facts and
/// the outstanding open items, including their last observed wire payload or an explicit
/// omitted-item placeholder when the checkpoint budget requires it. Never replay historical
/// bytes.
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
    /// Accepted pending IDs omitted after the fixed correlation entry budget was reached.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted_pending_correlations: u64,
    /// Minimal tombstones for terminal correlation keys with a native `sourceId`: only the
    /// key and assigned `seq`, so late duplicates after restart cannot allocate another row or
    /// rewrite the terminal one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminal: Vec<TerminalCorrelation>,
    /// Accepted terminal IDs omitted after the fixed correlation entry budget was reached.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted_terminal_correlations: u64,
    /// Run facts observed so far (model, session). Usage is not an Activity concern.
    pub facts: RunFacts,
    /// Optional Harness parser phase (ACP load-replay gate and stream identity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parser_state: Option<serde_json::Value>,
    /// Immutable Round collectors persisted with their observed byte intervals.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rounds: Vec<ActivityRoundCollector>,
    /// Per-Round completed tool-call counters accumulated from toolCall Activity events.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_metrics: Vec<RoundToolMetricEntry>,
    /// Rounds whose tool-call observation was incomplete (for example an omitted oversized
    /// record or a checkpoint predating tool metrics); they never report observed zeros.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incomplete_tool_rounds: Vec<u32>,
    /// Whether this checkpoint was written with per-Round tool tracking enabled. Older
    /// checkpoints omit it; a nonzero offset then means earlier bytes were untracked.
    #[serde(default)]
    pub tool_metrics_tracked: bool,
}

/// One Round's persisted tool-call counters. Unknown stays absent; an observed zero stays
/// zero. Only completed tool calls contribute.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoundToolMetricEntry {
    pub round_number: u32,
    pub duration_ms: u64,
    pub call_count: u64,
    pub error_count: u64,
}

/// One started-but-unpaired logical item with its last observed wire payload, so a
/// completion or a restart finalization keeps its seq, attribution and prior evidence.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingCorrelation {
    pub key: String,
    pub item: protocol::ActivityItem,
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
        Self::default()
    }
}

/// Persist the Activity checkpoint beside the Task record. Lifecycle never writes this file.
pub fn save_activity_checkpoint(
    path: &Path,
    checkpoint: &ActivityCheckpoint,
) -> Result<(), String> {
    let bytes = serialize_checkpoint(checkpoint)?;
    protocol::write_private_file_atomic(path, &bytes).map_err(|error| error.to_string())
}

fn serialize_checkpoint(checkpoint: &ActivityCheckpoint) -> Result<Vec<u8>, String> {
    let needs_bounding = checkpoint.pending.len() > MAX_CORRELATION_ENTRIES
        || checkpoint.terminal.len() > MAX_CORRELATION_ENTRIES;
    if !needs_bounding {
        let bytes = serde_json::to_vec(checkpoint).map_err(|error| error.to_string())?;
        if bytes.len() <= MAX_CHECKPOINT_BYTES {
            return Ok(bytes);
        }
    }

    let mut candidate = checkpoint.clone();
    candidate.bound_pending_correlations();
    candidate.bound_terminal_correlations();
    let mut bytes = serde_json::to_vec(&candidate).map_err(|error| error.to_string())?;
    if bytes.len() <= MAX_CHECKPOINT_BYTES {
        return Ok(bytes);
    }

    // Pending payloads are display state; replace the largest ones with the explicit omitted
    // placeholder first, preserving their correlation keys and provenance.
    compact_pending_items(&mut candidate, bytes.len())?;
    bytes = serde_json::to_vec(&candidate).map_err(|error| error.to_string())?;
    if bytes.len() <= MAX_CHECKPOINT_BYTES {
        return Ok(bytes);
    }

    // Tombstones are small and protect accepted IDs from duplicate allocation after restart.
    // Drop the oldest only when compacted pending state still cannot fit, and account for them.
    if !candidate.terminal.is_empty() {
        candidate.terminal.sort_by_key(|entry| entry.seq);
        let excess = bytes.len() - MAX_CHECKPOINT_BYTES;
        let mut reclaimed = 0usize;
        let mut drop_count = 0usize;
        for tombstone in &candidate.terminal {
            reclaimed = reclaimed.saturating_add(
                serde_json::to_vec(tombstone)
                    .map_err(|error| error.to_string())?
                    .len()
                    .saturating_add(1),
            );
            drop_count += 1;
            if reclaimed >= excess {
                break;
            }
        }
        candidate.terminal.drain(..drop_count);
        candidate.omitted_terminal_correlations = candidate
            .omitted_terminal_correlations
            .saturating_add(u64::try_from(drop_count).unwrap_or(u64::MAX));
        bytes = serde_json::to_vec(&candidate).map_err(|error| error.to_string())?;
        if bytes.len() <= MAX_CHECKPOINT_BYTES {
            return Ok(bytes);
        }
    }

    if bytes.len() > MAX_CHECKPOINT_BYTES {
        return Err(format!(
            "Activity checkpoint exceeds {MAX_CHECKPOINT_BYTES} bytes after bounding correlation state ({} bytes)",
            bytes.len()
        ));
    }
    Ok(bytes)
}

fn compact_pending_items(
    checkpoint: &mut ActivityCheckpoint,
    current_bytes: usize,
) -> Result<(), String> {
    struct Compaction {
        index: usize,
        old_bytes: usize,
        new_bytes: usize,
        replacement: ActivityItem,
    }

    let excess = current_bytes.saturating_sub(MAX_CHECKPOINT_BYTES);
    if excess == 0 {
        return Ok(());
    }
    let mut candidates = Vec::new();
    for (index, pending) in checkpoint.pending.iter().enumerate() {
        if pending.item.is_omitted() {
            continue;
        }
        let old_item_bytes = serde_json::to_vec(&pending.item)
            .map_err(|error| error.to_string())?
            .len();
        let replacement = omitted_pending_item(&pending.item, old_item_bytes);
        let old_bytes = serde_json::to_vec(pending)
            .map_err(|error| error.to_string())?
            .len();
        let new_bytes = serde_json::to_vec(&PendingCorrelation {
            key: pending.key.clone(),
            item: replacement.clone(),
        })
        .map_err(|error| error.to_string())?
        .len();
        if new_bytes < old_bytes {
            candidates.push(Compaction {
                index,
                old_bytes,
                new_bytes,
                replacement,
            });
        }
    }
    candidates.sort_by(|left, right| {
        (right.old_bytes - right.new_bytes)
            .cmp(&(left.old_bytes - left.new_bytes))
            .then_with(|| left.index.cmp(&right.index))
    });

    let mut reclaimed = 0usize;
    for compaction in candidates {
        if reclaimed >= excess {
            break;
        }
        reclaimed = reclaimed.saturating_add(compaction.old_bytes - compaction.new_bytes);
        checkpoint.pending[compaction.index].item = compaction.replacement;
    }
    Ok(())
}

fn omitted_pending_item(item: &ActivityItem, omitted_bytes: usize) -> ActivityItem {
    let mut omitted =
        ActivityItem::omitted(item.seq, u64::try_from(omitted_bytes).unwrap_or(u64::MAX));
    omitted.round_number = item.round_number;
    omitted.source_type = item.source_type.clone();
    omitted.source_subtype = item.source_subtype.clone();
    omitted.source_id = item.source_id.clone();
    omitted.parent_seq = item.parent_seq;
    omitted.timestamp_ms = item.timestamp_ms;
    omitted.received_at_ms = item.received_at_ms;
    omitted
}

impl ActivityCheckpoint {
    fn bound_pending_correlations(&mut self) {
        if self.pending.len() <= MAX_CORRELATION_ENTRIES {
            return;
        }
        self.pending.sort_by_key(|entry| entry.item.seq);
        let drop_count = self.pending.len() - MAX_CORRELATION_ENTRIES;
        self.pending.drain(..drop_count);
        self.omitted_pending_correlations = self
            .omitted_pending_correlations
            .saturating_add(u64::try_from(drop_count).unwrap_or(u64::MAX));
    }

    fn bound_terminal_correlations(&mut self) {
        if self.terminal.len() <= MAX_CORRELATION_ENTRIES {
            return;
        }
        self.terminal.sort_by_key(|entry| entry.seq);
        let drop_count = self.terminal.len() - MAX_CORRELATION_ENTRIES;
        self.terminal.drain(..drop_count);
        self.omitted_terminal_correlations = self
            .omitted_terminal_correlations
            .saturating_add(u64::try_from(drop_count).unwrap_or(u64::MAX));
    }
}

/// Load an Activity checkpoint. A missing file starts empty; an unreadable or corrupt file
/// is rejected explicitly so recovery never silently resets its offset and sequence state.
/// This never affects lifecycle recovery.
pub fn load_activity_checkpoint(path: &Path) -> Result<ActivityCheckpoint, String> {
    let file = match crate::private_file::open_private_readonly(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ActivityCheckpoint::fresh());
        }
        Err(error) => return Err(format!("could not read Activity checkpoint: {error}")),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CHECKPOINT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("could not read Activity checkpoint: {error}"))?;
    if bytes.len() > MAX_CHECKPOINT_BYTES {
        return Err(format!(
            "could not read Activity checkpoint: exceeds {MAX_CHECKPOINT_BYTES} bytes"
        ));
    }
    serde_json::from_slice(&bytes).map_err(|error| format!("corrupt Activity checkpoint: {error}"))
}
