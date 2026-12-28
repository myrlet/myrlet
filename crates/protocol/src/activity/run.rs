//! Run record, final native outcome, and normalized per-Round token usage.

use serde::{Deserialize, Serialize};

use crate::inventory::ExecutorKind;

/// How the final native Harness turn that ran ended
/// (`harness-integration.md#run-record-and-execution-outcome`).
///
/// It is an observation of the Harness's own terminal record only: `completed` never means
/// the work succeeded, a Deliverable exists, or the Owner accepted it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunEndOutcome {
    /// The final turn reached its ordinary native terminal state.
    Completed,
    /// The final turn conclusively failed natively (for example exhausted provider retries).
    Failed,
    /// The final turn ended through an explicit native interruption.
    Interrupted,
}

wire_tokens! {
    RunEndOutcome {
        Completed => "completed",
        Failed => "failed",
        Interrupted => "interrupted",
    }
}

/// One per-Task run record: the Executor kind, observed model and session, and timings,
/// plus the final native turn outcome. Usage is normalized per Round, so it is never
/// repeated here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunRecord {
    pub executor_kind: ExecutorKind,
    /// Model read from the Harness output only; `null` when not emitted.
    pub model: Option<String>,
    /// Harness session/thread id; observational only, never reused to resume.
    pub session_id: Option<String>,
    /// Harness process spawn time on the Worker clock.
    pub started_at_ms: Option<i64>,
    /// Harness process exit time on the Worker clock.
    pub ended_at_ms: Option<i64>,
    /// How the final native turn ended; `null` means no conclusive native ending was
    /// observed. Absent is not success. Historical records carry no value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_outcome: Option<RunEndOutcome>,
}

/// Normalized token usage; any value a Harness does not emit stays `null`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Usage {
    /// Non-cached input tokens.
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    /// Codex `reasoningOutputTokens` or ACP `thoughtTokens`; a detail subset of
    /// `output_tokens`.
    pub reasoning_tokens: Option<u64>,
}

impl Usage {
    /// Add another observation, treating absent counters as unknown zero. A field absent from
    /// both sides stays `None`; a field observed in either becomes a concrete total.
    pub fn accumulate(&mut self, other: &Usage) {
        fn add(target: &mut Option<u64>, value: Option<u64>) {
            if let Some(amount) = value {
                *target = Some(target.unwrap_or(0).saturating_add(amount));
            }
        }
        add(&mut self.input_tokens, other.input_tokens);
        add(&mut self.output_tokens, other.output_tokens);
        add(&mut self.cache_read_tokens, other.cache_read_tokens);
        add(&mut self.cache_write_tokens, other.cache_write_tokens);
        add(&mut self.reasoning_tokens, other.reasoning_tokens);
    }
}
