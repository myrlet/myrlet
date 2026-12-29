//! Persisted Activity checkpoint DTOs and their JSON file boundary.

use std::io::Read;
use std::path::Path;

use protocol::TaskId;

use crate::activity::RunFacts;

/// Maximum serialized Activity checkpoint size accepted on restart.
pub(super) const MAX_CHECKPOINT_BYTES: usize = 4 * 1024 * 1024;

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
    let bytes = serde_json::to_vec(checkpoint).map_err(|error| error.to_string())?;
    protocol::write_private_file_atomic(path, &bytes).map_err(|error| error.to_string())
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
