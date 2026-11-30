//! Progress and Finish reporting: bounded latest-value Progress, never a Result model.
//!
//! Every Worker write is bound to the current connection by the `Myrlet-Connection-Id`
//! header, not by an epoch field in the body; the body carries only Task-scoped facts.

use crate::id::TaskId;
use crate::task::TaskStatus;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum Harness-authored Progress file size in bytes (64 KiB).
pub const MAX_PROGRESS_FILE_BYTES: usize = 64 * 1024;
/// Maximum Progress text length in bytes (16 KiB).
pub const MAX_PROGRESS_TEXT_BYTES: usize = 16 * 1024;

/// Harness-authored Progress file document. Unknown fields are ignored by design.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressFileDocument {
    pub text: String,
}

impl ProgressFileDocument {
    /// Parse a Progress file with the file and text size bounds applied.
    pub fn parse_bounded(bytes: &[u8]) -> Result<Self, ProgressValidationError> {
        if bytes.len() > MAX_PROGRESS_FILE_BYTES {
            return Err(ProgressValidationError::FileTooLarge);
        }
        let document: Self =
            serde_json::from_slice(bytes).map_err(ProgressValidationError::InvalidJson)?;
        if document.text.len() > MAX_PROGRESS_TEXT_BYTES {
            return Err(ProgressValidationError::TextTooLarge);
        }
        Ok(document)
    }
}

/// Worker HTTP Progress report: the latest Harness-authored Progress for one Task.
///
/// The Worker is the Task's single Progress writer: each accepted report replaces the
/// Hub's one stored value. There is no Progress history and no clear operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProgressReportRequest {
    /// Monotonic Worker stamp; the Hub rejects a value older than the stored one.
    pub observed_at_ms: i64,
    pub text: String,
}

impl ProgressReportRequest {
    /// Validate bounds that do not depend on stored Task state.
    pub fn validate(&self) -> Result<(), ProgressValidationError> {
        if self.text.len() > MAX_PROGRESS_TEXT_BYTES {
            return Err(ProgressValidationError::TextTooLarge);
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
    /// Immutable timestamp of the first accepted Progress (execution-start evidence).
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

/// Latest accepted Progress for a Task; Hub stores no Progress history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressView {
    pub task_id: TaskId,
    pub text: String,
    pub observed_at_ms: i64,
    pub received_at_ms: i64,
    /// Immutable timestamp of the first accepted Progress for this Task.
    pub first_received_at_ms: i64,
}

impl ProgressView {
    /// A stored Progress row only exists after the Harness started, so it is start evidence.
    pub fn execution_started(&self) -> bool {
        true
    }
}

#[derive(Debug, Error)]
pub enum ProgressValidationError {
    #[error("progress file exceeds the maximum size")]
    FileTooLarge,
    #[error("progress file is not a valid Progress document")]
    InvalidJson(#[source] serde_json::Error),
    #[error("progress text exceeds the maximum size")]
    TextTooLarge,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_ignores_unknown_fields_and_enforces_bounds() {
        let document = ProgressFileDocument::parse_bounded(br#"{"text":"ok","extra":1}"#).unwrap();
        assert_eq!(document.text, "ok");
        let text = "x".repeat(MAX_PROGRESS_TEXT_BYTES + 1);
        let large = format!(r#"{{"text":"{}"}}"#, text);
        assert!(ProgressFileDocument::parse_bounded(large.as_bytes()).is_err());
        assert!(ProgressFileDocument::parse_bounded(b"not json").is_err());
    }

    #[test]
    fn report_is_task_scoped_camel_case_without_an_epoch() {
        let report: ProgressReportRequest =
            serde_json::from_str(r#"{"observedAtMs":10,"text":"ok"}"#).unwrap();
        assert_eq!(report.observed_at_ms, 10);
        assert!(report.validate().is_ok());
        assert!(serde_json::from_str::<ProgressReportRequest>(
            r#"{"epoch":7,"observedAtMs":10,"text":"ok"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<ProgressReportRequest>(
            r#"{"observedAtMs":10,"text":"ok","deliveryId":"d"}"#
        )
        .is_err());
        let oversized = ProgressReportRequest {
            observed_at_ms: 1,
            text: "x".repeat(MAX_PROGRESS_TEXT_BYTES + 1),
        };
        assert!(oversized.validate().is_err());
    }

    #[test]
    fn receipts_and_view_name_the_task() {
        let receipt = ProgressReceipt {
            task_id: TaskId::new("task_1"),
            accepted_at_ms: 2,
            first_accepted_at_ms: 2,
            duplicate: false,
        };
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            serde_json::json!({
                "taskId": "task_1", "acceptedAtMs": 2,
                "firstAcceptedAtMs": 2, "duplicate": false
            })
        );
        let finish = FinishReceipt {
            task_id: TaskId::new("task_1"),
            task_status: TaskStatus::Finished,
            changed: true,
        };
        assert_eq!(
            serde_json::to_value(&finish).unwrap(),
            serde_json::json!({ "taskId": "task_1", "taskStatus": "finished", "changed": true })
        );
        let view: ProgressView = serde_json::from_value(serde_json::json!({
            "taskId": "t", "text": "x", "observedAtMs": 1,
            "receivedAtMs": 2, "firstReceivedAtMs": 2
        }))
        .unwrap();
        assert!(view.execution_started());
        assert_eq!(view.first_received_at_ms, 2);
    }

    #[test]
    fn finish_request_is_an_empty_object() {
        let request: FinishReportRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(request, FinishReportRequest {});
        assert!(serde_json::from_str::<FinishReportRequest>(r#"{"epoch":1}"#).is_err());
    }
}
