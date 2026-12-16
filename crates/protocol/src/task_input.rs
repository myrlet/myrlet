//! Durable Task inputs (`docs/architecture/task-model.md#task-inputs`).
//!
//! A Task-directed `followUp` is persisted in the Hub's `task_inputs` table before any
//! delivery is attempted. The table is the single source of truth: pending rows are drained
//! into one Worker Control Follow-up payload per batch, correlated to the target Round, and
//! settled when that Round ends. `steer` remains an ephemeral live-control signal and never
//! appears here.
//!
//! The batch identity assigned by a drain is used as the Worker Control `requestId`, so the
//! Worker's existing request dedupe covers retries of the same batch identity.

use serde::{Deserialize, Serialize};

use crate::control::{
    valid_control_request_id, MAX_CONTROL_MESSAGE_BYTES, MAX_CONTROL_REQUEST_ID_LEN,
};
use crate::id::{TaskId, WorkerId};

/// Maximum UTF-8 length of one persisted Task input message.
pub const MAX_TASK_INPUT_MESSAGE_BYTES: usize = MAX_CONTROL_MESSAGE_BYTES;

/// Maximum combined UTF-8 size of one drained input batch message. Keeps the combined
/// Follow-up payload well inside the fixed WSS frame bound even with JSON framing.
pub const MAX_TASK_INPUT_BATCH_BYTES: usize = 256 * 1024;

/// Delivery lifecycle of one persisted Task input.
///
/// `pending` rows may already carry an assigned `batch_id` from a drain transaction; batch
/// assignment is recovery metadata, not a separate state. `failed` and `uncertain` are the
/// exceptional outcomes and never block later pending inputs for the same Task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskInputStatus {
    Pending,
    Delivered,
    Settled,
    Failed,
    Uncertain,
}

impl TaskInputStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Delivered => "delivered",
            Self::Settled => "settled",
            Self::Failed => "failed",
            Self::Uncertain => "uncertain",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "pending" => Some(Self::Pending),
            "delivered" => Some(Self::Delivered),
            "settled" => Some(Self::Settled),
            "failed" => Some(Self::Failed),
            "uncertain" => Some(Self::Uncertain),
            _ => None,
        }
    }

    /// Whether this row still waits for delivery.
    pub fn is_pending(self) -> bool {
        self == Self::Pending
    }

    /// Whether this row is an exceptional outcome that may require explicit resolution.
    pub fn is_exceptional(self) -> bool {
        matches!(self, Self::Failed | Self::Uncertain)
    }
}

/// Explicit Owner resolution for one uncertain (or failed) batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskInputResolution {
    /// The Harness consumed the batch: mark the batch settled.
    ConfirmConsumed,
    /// The batch is abandoned: mark the batch failed with reason `discarded`.
    Discard,
    /// Replay the same batch identity, acknowledging possible duplicate execution.
    Retry,
}

impl TaskInputResolution {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ConfirmConsumed => "confirmConsumed",
            Self::Discard => "discard",
            Self::Retry => "retry",
        }
    }
}

/// `POST /v1/tasks/{id}/inputs` body.
///
/// The legacy Append control request uses the same shape inline; `sourceTaskId` is the
/// Task-originated provenance validated by the Hub against the authenticated Worker's claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubmitTaskInputRequest {
    pub request_id: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_round: Option<u32>,
    /// Task that originated this input. A Worker credential may only name a Task it holds
    /// an active claim on; Hub derives the source Round from that Task's current state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_task_id: Option<TaskId>,
}

/// Why an input submission is malformed before it reaches the store.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TaskInputValidationError {
    #[error("requestId must be 1..=64 characters of [A-Za-z0-9_-]")]
    RequestId,
    #[error("message must not be blank")]
    BlankMessage,
    #[error("message exceeds {MAX_TASK_INPUT_MESSAGE_BYTES} bytes")]
    MessageTooLarge,
    #[error("afterRound is a positive Round number")]
    InvalidAfterRound,
    #[error("sourceTaskId is not a canonical task identifier")]
    InvalidSourceTaskId,
}

impl SubmitTaskInputRequest {
    pub fn validate(&self) -> Result<(), TaskInputValidationError> {
        if !valid_control_request_id(&self.request_id)
            || self.request_id.len() > MAX_CONTROL_REQUEST_ID_LEN
        {
            return Err(TaskInputValidationError::RequestId);
        }
        if self.message.trim().is_empty() {
            return Err(TaskInputValidationError::BlankMessage);
        }
        if self.message.len() > MAX_TASK_INPUT_MESSAGE_BYTES {
            return Err(TaskInputValidationError::MessageTooLarge);
        }
        if self.after_round == Some(0) {
            return Err(TaskInputValidationError::InvalidAfterRound);
        }
        if self
            .source_task_id
            .as_ref()
            .is_some_and(|task_id| !task_id.is_canonical())
        {
            return Err(TaskInputValidationError::InvalidSourceTaskId);
        }
        Ok(())
    }
}

/// One persisted Task input as exposed by the Hub API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInputView {
    /// Hub-generated stable input identity (`inp_` plus 32 lowercase hex digits).
    pub id: String,
    pub task_id: TaskId,
    /// Caller-chosen stable request identity, unique per target Task.
    pub request_id: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_round: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_round_number: Option<u32>,
    /// Authenticated Worker audit context; never a business sender.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by_worker_id: Option<WorkerId>,
    pub status: TaskInputStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_round_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<TaskInputResolution>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at_ms: Option<i64>,
}

/// `GET /v1/tasks/{id}/inputs` response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInputListResponse {
    pub inputs: Vec<TaskInputView>,
}

/// `POST /v1/tasks/{id}/inputs/batches/{batchId}/resolve` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolveTaskInputBatchRequest {
    pub resolution: TaskInputResolution,
}

/// Resolution response: the affected inputs in the batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveTaskInputBatchResponse {
    pub task_id: TaskId,
    pub batch_id: String,
    pub resolution: TaskInputResolution,
    pub inputs: Vec<TaskInputView>,
}

/// One input's content and source provenance as rendered into a combined Follow-up message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInputTextItem {
    pub message: String,
    pub source_task_id: Option<TaskId>,
    pub source_round_number: Option<u32>,
}

impl From<&TaskInputView> for TaskInputTextItem {
    fn from(input: &TaskInputView) -> Self {
        Self {
            message: input.message.clone(),
            source_task_id: input.source_task_id.clone(),
            source_round_number: input.source_round_number,
        }
    }
}

/// Combine selected inputs into one Harness Follow-up message while preserving each input's
/// source Task / source Round provenance and separating distinct inputs visibly.
///
/// A single input with no Task provenance is delivered verbatim. A Task-originated input is
/// prefixed with a provenance header naming its source Task and (when known) source Round.
pub fn combine_task_input_messages(items: &[TaskInputTextItem]) -> String {
    let mut out = String::new();
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str("\n\n---\n\n");
        }
        if let Some(source) = &item.source_task_id {
            out.push_str(&format!("[Task {source}"));
            if let Some(round) = item.source_round_number {
                out.push_str(&format!(" Round {round}"));
            }
            out.push_str("]\n");
        }
        out.push_str(&item.message);
    }
    out
}

/// Whether `raw` is an opaque Task input ID: `inp_` plus 32 lowercase hex characters.
pub fn is_task_input_id(raw: &str) -> bool {
    let Some(hex) = raw.strip_prefix("inp_") else {
        return false;
    };
    hex.len() == 32
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Generate one opaque Task input ID.
pub fn generate_task_input_id() -> String {
    format!("inp_{:032x}", rand::random::<u128>())
}

/// Whether `raw` is a valid batch ID. A drained batch ID is the stable `requestId` of the
/// first input selected into that batch, so it has the control request ID shape.
pub fn is_task_input_batch_id(raw: &str) -> bool {
    valid_control_request_id(raw) && raw.len() <= MAX_CONTROL_REQUEST_ID_LEN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_opaque_and_well_formed() {
        let id = generate_task_input_id();
        assert!(is_task_input_id(&id), "{id}");
        assert!(is_task_input_batch_id("req_first"));
        assert!(valid_control_request_id("req_first"));
        for bad in ["", "has space", &"x".repeat(65)] {
            assert!(!is_task_input_id(bad), "{bad}");
            assert!(!is_task_input_batch_id(bad), "{bad}");
        }
    }

    #[test]
    fn validation_rejects_blank_oversized_and_bad_ids() {
        let mut request = SubmitTaskInputRequest {
            request_id: "req_1".into(),
            message: "continue".into(),
            after_round: None,
            source_task_id: None,
        };
        assert!(request.validate().is_ok());
        request.after_round = Some(0);
        assert_eq!(
            request.validate(),
            Err(TaskInputValidationError::InvalidAfterRound)
        );
        request.after_round = None;
        request.message = "  \n".into();
        assert_eq!(
            request.validate(),
            Err(TaskInputValidationError::BlankMessage)
        );
        request.message = "x".repeat(MAX_TASK_INPUT_MESSAGE_BYTES + 1);
        assert_eq!(
            request.validate(),
            Err(TaskInputValidationError::MessageTooLarge)
        );
        request.message = "hi".into();
        request.request_id = "bad id".into();
        assert_eq!(request.validate(), Err(TaskInputValidationError::RequestId));
        request.request_id = "req_1".into();
        request.source_task_id = Some(TaskId::new("bad"));
        assert_eq!(
            request.validate(),
            Err(TaskInputValidationError::InvalidSourceTaskId)
        );
    }

    #[test]
    fn status_and_resolution_wire_names_round_trip() {
        for status in [
            TaskInputStatus::Pending,
            TaskInputStatus::Delivered,
            TaskInputStatus::Settled,
            TaskInputStatus::Failed,
            TaskInputStatus::Uncertain,
        ] {
            let wire = serde_json::to_value(status).unwrap();
            assert_eq!(
                serde_json::from_value::<TaskInputStatus>(wire).unwrap(),
                status
            );
            assert_eq!(TaskInputStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(
            serde_json::to_value(TaskInputResolution::ConfirmConsumed).unwrap(),
            "confirmConsumed"
        );
        assert_eq!(
            serde_json::to_value(TaskInputResolution::Discard).unwrap(),
            "discard"
        );
        assert_eq!(
            serde_json::to_value(TaskInputResolution::Retry).unwrap(),
            "retry"
        );
    }

    #[test]
    fn combining_preserves_each_message_and_provenance() {
        let items = vec![
            TaskInputTextItem {
                message: "first".into(),
                source_task_id: Some(TaskId::new("ABCDEFGHJKMNPQRS")),
                source_round_number: Some(2),
            },
            TaskInputTextItem {
                message: "second".into(),
                source_task_id: None,
                source_round_number: None,
            },
        ];
        let combined = combine_task_input_messages(&items);
        assert!(combined.contains("[Task ABCDEFGHJKMNPQRS Round 2]\nfirst"));
        assert!(combined.contains("second"));
        assert!(combined.contains("\n\n---\n\n"));
        let lone = combine_task_input_messages(&[TaskInputTextItem {
            message: "only".into(),
            source_task_id: None,
            source_round_number: None,
        }]);
        assert_eq!(lone, "only");
    }
}
