//! Task-local Round facts and per-Round Progress reconciliation state.

use serde::{Deserialize, Serialize};

use super::PendingProgress;

/// One Task-local Round as the Worker observed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalRound {
    /// Task-local, monotonic, starting at 1.
    pub number: u32,
    /// When the Worker observed the Round begin.
    pub started_at_ms: i64,
    /// When the Worker observed the Round settle.
    #[serde(default)]
    pub ended_at_ms: Option<i64>,
    /// Exact `events.jsonl` byte offset before the native record that opened the Round,
    /// recorded with the durable lifecycle observation. `None` when no boundary evidence was
    /// captured (for example a pre-provenance record); recovery never infers an offset.
    #[serde(default)]
    pub start_offset: Option<u64>,
    /// Exact `events.jsonl` byte offset after the native record that settled the Round,
    /// recorded independently of Activity uploads. `None` while open or when unknown.
    #[serde(default)]
    pub end_offset: Option<u64>,
    /// The idle input request ID that produced this Round, when known.
    #[serde(default)]
    pub request_id: Option<String>,
    /// Round-owned result text, when captured independently of Activity.
    #[serde(default)]
    pub result_text: Option<String>,
    /// Usage observed for this Round; unknown stays absent.
    #[serde(default)]
    pub usage: Option<protocol::Usage>,
    /// Observed completed tool-call duration in milliseconds, clamped to the Round
    /// duration; absent when tool telemetry was not observed.
    #[serde(default)]
    pub tool_duration_ms: Option<u64>,
    /// Completed tool-call count observed for this Round.
    #[serde(default)]
    pub tool_call_count: Option<u64>,
    /// Completed tool-call error count observed for this Round.
    #[serde(default)]
    pub tool_error_count: Option<u64>,
    /// Observation stamp of the latest pending or acknowledged tool-metric report.
    #[serde(default)]
    pub tool_observed_at_ms: Option<i64>,
    /// The result text has not been acknowledged by the Hub.
    #[serde(default)]
    pub result_pending: bool,
    /// The usage observation has not been acknowledged by the Hub.
    #[serde(default)]
    pub usage_pending: bool,
    /// The tool-call metrics have not been acknowledged by the Hub.
    #[serde(default)]
    pub tool_pending: bool,
}

impl LocalRound {
    /// A freshly opened Round with no observed end or output facts yet.
    pub fn new(number: u32, started_at_ms: i64) -> Self {
        Self {
            number,
            started_at_ms,
            ended_at_ms: None,
            start_offset: None,
            end_offset: None,
            request_id: None,
            result_text: None,
            usage: None,
            tool_duration_ms: None,
            tool_call_count: None,
            tool_error_count: None,
            tool_observed_at_ms: None,
            result_pending: false,
            usage_pending: false,
            tool_pending: false,
        }
    }
}

/// One Round's Progress reconciliation state: the latest acknowledged digest, the durable
/// pending intent, and the observation high-water mark. Progress is Round-local, so a new
/// Round never inherits an earlier Round's stamp or digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoundProgress {
    pub round_number: u32,
    /// SHA-256 of the Progress snapshot the Hub confirmed for this Round.
    #[serde(default)]
    pub acked_sha256: Option<String>,
    /// The observation stamp and digest persisted **before** sending.
    #[serde(default)]
    pub pending: Option<PendingProgress>,
    /// Highest `observedAtMs` already persisted for this Round's Progress.
    #[serde(default)]
    pub last_observed_ms: Option<i64>,
}

impl RoundProgress {
    pub fn new(round_number: u32) -> Self {
        Self {
            round_number,
            acked_sha256: None,
            pending: None,
            last_observed_ms: None,
        }
    }
}
