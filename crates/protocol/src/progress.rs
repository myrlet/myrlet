//! Progress and Finish reporting: the Harness-authored step snapshot, its normalized
//! report, derived summary, and the latest-value wire form.
//!
//! The Worker owns full Progress validation and normalization at the file boundary.
//! The Hub only checks the HTTP envelope and bounds the normalized report it stores.
//! Every Worker write is bound to the current connection by the `Myrlet-Connection-Id`
//! header, not by an epoch field in the body; the body carries only Task-scoped facts.

use crate::id::TaskId;
use crate::task::TaskStatus;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum Harness-authored `progress.json` size in bytes (64 KiB).
pub const MAX_PROGRESS_FILE_BYTES: usize = 64 * 1024;
/// Maximum compact UTF-8 encoding of the normalized known report (16 KiB).
pub const MAX_PROGRESS_REPORT_BYTES: usize = 16 * 1024;

/// One step in the Harness-authored execution plan.
///
/// Serialization is the canonical form: members are emitted in field order, absent
/// optional members are omitted, and the enclosing report orders steps by `index`.
/// Unknown members are ignored at the file boundary, so formatting, member order, and
/// extra fields never change the normalized bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressStep {
    /// Unique positive integer, stable across reports.
    pub index: u32,
    /// Nonblank human-readable step title.
    pub title: String,
    pub status: StepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Required estimate of this step's duration in minutes; minimum 1.
    ///
    /// This is a planning value, not a deadline or a Unix timestamp. A later complete
    /// report may revise it.
    pub estimate_min: u32,
    /// Actual start, in nonnegative Unix milliseconds; never an estimate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    /// Actual end, in nonnegative Unix milliseconds; at or after `started_at_ms`.
    ///
    /// Myrlet records this when it observes the step become done. A Harness-supplied
    /// value is validated and then discarded at the file boundary; it is never taken as
    /// an Agent prediction or derived from `estimate_min`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
}

/// Observation of one step; several steps may be `running` at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    /// Planned but not started.
    Pending,
    /// In progress.
    Running,
    /// Waiting on something outside the step.
    Blocked,
    /// Completed.
    Done,
    /// Deliberately not performed.
    Skipped,
}

impl StepStatus {
    /// Whether this status is an observed terminal state.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Skipped)
    }
}

/// Harness-authored Progress file document: one complete report, replaced on each write.
///
/// Serialization is the normalized canonical form used for change detection and as the
/// digest input. Unknown fields are ignored by design at this file boundary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressFileDocument {
    /// The whole execution plan; `[]` is an explicitly empty plan.
    pub progress: Vec<ProgressStep>,
}

impl ProgressFileDocument {
    /// Parse, validate, and normalize a Progress file within both fixed size bounds.
    ///
    /// Steps are ordered by index; the report is rejected as a whole when any step is
    /// malformed, so an invalid write never replaces the latest accepted snapshot.
    /// A Harness-supplied `endedAtMs` is validated for ordering and then removed: only
    /// Myrlet's observed completion may populate the actual end.
    pub fn parse_bounded(bytes: &[u8]) -> Result<Self, ProgressValidationError> {
        if bytes.len() > MAX_PROGRESS_FILE_BYTES {
            return Err(ProgressValidationError::FileTooLarge);
        }
        let mut document: Self =
            serde_json::from_slice(bytes).map_err(ProgressValidationError::InvalidJson)?;
        document.validate_steps()?;
        document.progress.sort_by_key(|step| step.index);
        document.discard_harness_ends();
        if document.canonical_bytes()?.len() > MAX_PROGRESS_REPORT_BYTES {
            return Err(ProgressValidationError::ReportTooLarge);
        }
        Ok(document)
    }

    /// Validate each step independently; there are no sequential transition rules.
    pub fn validate_steps(&self) -> Result<(), ProgressValidationError> {
        let mut seen = std::collections::HashSet::with_capacity(self.progress.len());
        for step in &self.progress {
            if step.index == 0 {
                return Err(ProgressValidationError::ZeroIndex);
            }
            if !seen.insert(step.index) {
                return Err(ProgressValidationError::DuplicateIndex(step.index));
            }
            if step.title.trim().is_empty() {
                return Err(ProgressValidationError::BlankTitle(step.index));
            }
            if step.estimate_min == 0 {
                return Err(ProgressValidationError::InvalidEstimate(step.index));
            }
            if let (Some(started), Some(ended)) = (step.started_at_ms, step.ended_at_ms) {
                if ended < started {
                    return Err(ProgressValidationError::EndBeforeStart(step.index));
                }
            }
        }
        Ok(())
    }

    /// Drop every end supplied by the Harness so only the reporting system can set it.
    pub fn discard_harness_ends(&mut self) {
        for step in &mut self.progress {
            step.ended_at_ms = None;
        }
    }

    /// The compact canonical UTF-8 encoding of the known fields, in index order.
    ///
    /// Stable across formatting, member order, unknown members, and input array order;
    /// the Worker uses these bytes for change detection and its SHA-256 digest.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, ProgressValidationError> {
        serde_json::to_vec(self).map_err(ProgressValidationError::Encode)
    }

    /// Derived read summary for Task lists and the Global Snapshot.
    ///
    /// `percentage` is the integer floor of `100 × resolved / total`, or `null` for an
    /// empty plan.
    pub fn summary(&self) -> ProgressSummary {
        let total_steps = self.progress.len() as u32;
        let resolved_steps = self
            .progress
            .iter()
            .filter(|step| step.status.is_terminal())
            .count() as u32;
        let percentage = (total_steps > 0)
            .then(|| (100 * u64::from(resolved_steps) / u64::from(total_steps)) as u32);
        ProgressSummary {
            resolved_steps,
            total_steps,
            percentage,
        }
    }
}

/// Derived per-Task Progress counts carried by Task lists and Snapshot summaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressSummary {
    /// Steps whose status is `done` or `skipped`.
    pub resolved_steps: u32,
    /// Every step in the latest accepted report.
    pub total_steps: u32,
    /// Integer floor of `100 × resolvedSteps / totalSteps`; `null` for an empty plan.
    pub percentage: Option<u32>,
}

/// Worker HTTP Progress report: one flat envelope around a normalized step report.
///
/// The Worker is the Task's single Progress writer: each accepted report replaces the
/// Hub's one stored value. There is no Progress history and no clear operation.
///
/// The HTTP envelope stays wire-shape strict: only `observedAtMs` plus the flattened
/// report members are accepted, and any other top-level member (a stale `epoch` or
/// legacy `text`, say) is rejected. Unknown *step* members remain tolerated because
/// `ProgressStep` owns that file-boundary contract; the Worker normalizes them away
/// before forwarding. `#[serde(flatten)]` cannot be combined with `deny_unknown_fields`,
/// so the manual `Deserialize` below enforces the closed envelope for reads while the
/// derived `Serialize` still emits the flat shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressReportRequest {
    /// Monotonic Worker stamp; the Hub rejects a value older than the stored one.
    pub observed_at_ms: i64,
    /// The validated report, flattened onto the wire beside `observedAtMs`.
    #[serde(flatten)]
    pub report: ProgressFileDocument,
}

impl<'de> Deserialize<'de> for ProgressReportRequest {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        /// Closed set of accepted envelope members; step fields live inside `progress`.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Envelope {
            observed_at_ms: i64,
            progress: Vec<ProgressStep>,
        }

        let envelope = Envelope::deserialize(deserializer)?;
        Ok(ProgressReportRequest {
            observed_at_ms: envelope.observed_at_ms,
            report: ProgressFileDocument {
                progress: envelope.progress,
            },
        })
    }
}

impl ProgressReportRequest {
    /// Hub-side minimal check: only the normalized known-report bound. Full step
    /// validation and normalization run once at the Worker boundary.
    pub fn validate(&self) -> Result<(), ProgressValidationError> {
        if self.report.canonical_bytes()?.len() > MAX_PROGRESS_REPORT_BYTES {
            return Err(ProgressValidationError::ReportTooLarge);
        }
        Ok(())
    }
}

/// Acknowledgement of an accepted Progress report; `duplicate` marks an equal replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressReceipt {
    pub task_id: TaskId,
    pub accepted_at_ms: i64,
    /// Immutable Hub receipt time of the first accepted Progress report; it marks receipt
    /// of that report, not the Harness execution start.
    pub first_accepted_at_ms: i64,
    pub duplicate: bool,
}

/// Worker HTTP Finish report. Outcome-free: no success/failure flag or summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FinishReportRequest {}

/// Acknowledgement of a Finish report; `changed: false` marks an idempotent replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishReceipt {
    pub task_id: TaskId,
    pub task_status: TaskStatus,
    pub changed: bool,
}

/// Rejection reasons for a Progress file or report.
#[derive(Debug, Error)]
pub enum ProgressValidationError {
    #[error("progress file exceeds the maximum size")]
    FileTooLarge,
    #[error("progress file is not a valid Progress document")]
    InvalidJson(#[source] serde_json::Error),
    #[error("normalized progress report exceeds the maximum size")]
    ReportTooLarge,
    #[error("progress step index must be a positive integer")]
    ZeroIndex,
    #[error("progress step index {0} is duplicated")]
    DuplicateIndex(u32),
    #[error("progress step {0} has a blank title")]
    BlankTitle(u32),
    #[error("progress step {0} estimateMin must be at least 1")]
    InvalidEstimate(u32),
    #[error("progress step {0} ends before it starts")]
    EndBeforeStart(u32),
    #[error("progress report could not be encoded")]
    Encode(#[source] serde_json::Error),
}
