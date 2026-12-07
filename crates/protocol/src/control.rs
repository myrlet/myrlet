//! Live Harness control: the one shared request/reply envelope relayed Client → Hub →
//! Worker → Adapter (`worker-protocol.md#live-harness-control`).
//!
//! Nothing here is persisted by the Hub. A control request is correlated end to end by its
//! Client-chosen `requestId`; the Hub keeps the waiting reply only in memory and the Worker
//! remembers a bounded window of recent request IDs for the life of the native execution,
//! so an ambiguous delivery is never replayed blindly and a repeated ID never applies twice.

use serde::{Deserialize, Serialize};

use crate::id::TaskId;

/// Maximum length of a Client-chosen control `requestId`.
pub const MAX_CONTROL_REQUEST_ID_LEN: usize = 64;

/// Maximum UTF-8 length of an appended or resume message (64 KiB, the Task prompt bound).
pub const MAX_CONTROL_MESSAGE_BYTES: usize = 64 * 1024;

/// How long the Hub waits for the claiming Worker's `task.control_result` before answering
/// the Client `uncertain`.
pub const CONTROL_REPLY_TIMEOUT_MS: u64 = 15_000;

/// Upper bound on any Worker-side wait for a native response or interrupt confirmation
/// while answering one control request. Strictly below [`CONTROL_REPLY_TIMEOUT_MS`], so the
/// Worker's more precise answer reaches the Client before the Hub gives up.
pub const NATIVE_CONTROL_BOUND_MS: u64 = 10_000;

/// Fixed maximum continuous paused interval for a dispatched Harness Task (30 min; see
/// `storage.md#fixed-constants`). It starts when the Pause is sent to the Harness.
pub const INTERACTIVE_WAIT_LIMIT_MS: i64 = 30 * 60 * 1000;

/// Maximum outstanding control requests the Hub relays to one Worker at a time; at most one
/// per Task.
pub const MAX_PENDING_CONTROLS_PER_WORKER: usize = 16;

/// The live operations. `status` is a read and is only issued by the Hub for
/// `GET /v1/tasks/{id}/control`; the Client POST accepts the other three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlOperation {
    Status,
    Pause,
    Resume,
    Append,
}

impl ControlOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Append => "append",
        }
    }
}

/// How an appended message reaches the Harness.
///
/// `steer` asks for native active-turn steering; `followUp` queues the message to run after
/// the current turn (or on Resume while paused). Neither claims the Harness consumed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppendDelivery {
    Steer,
    FollowUp,
}

/// The explicit answer to one control request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlOutcome {
    /// The Worker or the native Harness took the operation. For an append it means the
    /// message was handed to the Harness or held by the Worker for delivery (`reason`
    /// `heldByWorker`); it never means the Harness consumed it.
    Accepted,
    /// Invalid for the current condition; nothing was sent natively.
    Rejected,
    /// The Harness or Executor does not offer this operation; nothing was sent natively.
    Unsupported,
    /// No live native control channel is reachable (Worker offline, execution ended, or the
    /// control channel was lost on a Worker restart). Nothing was sent natively.
    Unavailable,
    /// The request may or may not have taken effect. It is never retried automatically.
    Uncertain,
}

/// Closed vocabulary of reasons and caveats carried with a control answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlReason {
    /// The Task is not `dispatched`.
    TaskNotDispatched,
    /// The claiming Worker has no current connection, or the frame could not be queued.
    WorkerOffline,
    /// The Worker does not hold a live native execution for this Task.
    NoLiveExecution,
    /// The native control channel was lost (for example after a Worker restart).
    ControlChannelLost,
    /// The Executor kind has no interactive interface (`process`).
    NotInteractive,
    /// The Harness does not offer this operation or delivery.
    NotSupported,
    /// Final handling started; only cancellation is accepted.
    Closing,
    AlreadyPaused,
    NotPaused,
    /// A Pause was sent and its interruption is not confirmed yet.
    PausePending,
    NoActiveTurn,
    /// Accepted caveat: the message is held by the Worker (not yet handed to the Harness) and
    /// is lost if the Worker process restarts.
    HeldByWorker,
    /// Accepted caveat: Pause stopped the agent turn only; tool child processes may still run.
    ToolsMayContinue,
    /// The interrupt was sent but its native confirmation did not arrive within the bound.
    InterruptUnconfirmed,
    /// The native write or its response could not be observed.
    NativeDeliveryUnknown,
    /// The Harness answered the native request with an error.
    NativeRejected,
    /// The bounded paused wait has expired.
    WaitExpired,
    /// The Worker's bounded queue of held messages is full.
    QueueFull,
    /// The Worker did not answer within the Hub's bounded wait.
    ReplyTimeout,
    /// The Worker connection changed while the request was outstanding.
    ConnectionChanged,
    /// A request with the same `requestId` is still being processed; its effect is unknown.
    RequestInFlight,
    /// Another control request for this Task (or too many for this Worker) is outstanding.
    ControlBusy,
    /// The `requestId` was already used for a different request on this execution.
    RequestIdReused,
}

/// Operations the live native execution actually offers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ControlCapabilities {
    pub pause: bool,
    pub resume: bool,
    pub steer: bool,
    pub follow_up: bool,
    /// Whether a native interrupt is observed to stop running tool child processes. `false`
    /// (Codex) means Pause only stops the agent turn; tool children may continue.
    pub pause_stops_tools: bool,
}

/// The local execution condition. Not a Task state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExecutionCondition {
    /// Handling is running normally (a turn may be active or about to start).
    Running,
    /// A Pause was sent and its native interruption is not confirmed yet.
    Pausing,
    /// The interruption is confirmed; the Task waits for Resume until the deadline.
    Paused,
    /// Final handling started; only cancellation is accepted.
    Closing,
}

/// The current live execution condition reported by the Worker. Transient: never persisted
/// by the Hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionControlState {
    pub capabilities: ControlCapabilities,
    pub condition: ExecutionCondition,
    /// A native turn is currently running.
    pub turn_active: bool,
    /// Worker-clock deadline of the bounded paused wait (set from the moment the Pause is
    /// sent). Persisted by the Worker before this state is exposed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_deadline_ms: Option<i64>,
    /// Milliseconds left until `waitDeadlineMs`, measured by the Worker when it answered,
    /// so Clients need not compare clocks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_remaining_ms: Option<i64>,
    /// Messages handed to the Harness's own queue and not yet observed delivered.
    pub queued_messages: u32,
    /// Messages held by the Worker for a later turn (lost if the Worker restarts).
    pub held_messages: u32,
}

/// `POST /v1/tasks/{id}/control` body (Task write authority).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskControlRequest {
    /// Client-chosen stable correlation ID (`[A-Za-z0-9_-]`, 1..=64). Repeating the same
    /// request with the same ID returns the recorded answer instead of applying twice.
    pub request_id: String,
    pub operation: ControlOperation,
    /// Required for `append`; optional input of the continuing turn for `resume`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// `append` only; defaults to `followUp`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<AppendDelivery>,
}

/// Why a control request is malformed before it is relayed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ControlRequestError {
    #[error("requestId must be 1..=64 characters of [A-Za-z0-9_-]")]
    RequestId,
    #[error("status is a read; use GET /v1/tasks/{{id}}/control")]
    StatusIsRead,
    #[error("message must be nonblank")]
    BlankMessage,
    #[error("append requires a message")]
    MissingMessage,
    #[error("message exceeds {MAX_CONTROL_MESSAGE_BYTES} bytes")]
    MessageTooLarge,
    #[error("{0} does not accept this field")]
    UnexpectedField(&'static str),
}

/// Whether `id` is a valid Client-chosen control request ID.
pub fn valid_control_request_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_CONTROL_REQUEST_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

impl TaskControlRequest {
    /// Validate the Client request shape. Execution-state checks happen at the Worker.
    pub fn validate(&self) -> Result<(), ControlRequestError> {
        if !valid_control_request_id(&self.request_id) {
            return Err(ControlRequestError::RequestId);
        }
        if let Some(message) = &self.message {
            if message.len() > MAX_CONTROL_MESSAGE_BYTES {
                return Err(ControlRequestError::MessageTooLarge);
            }
            if message.trim().is_empty() {
                return Err(ControlRequestError::BlankMessage);
            }
        }
        match self.operation {
            ControlOperation::Status => Err(ControlRequestError::StatusIsRead),
            ControlOperation::Append if self.message.is_none() => {
                Err(ControlRequestError::MissingMessage)
            }
            ControlOperation::Append => Ok(()),
            ControlOperation::Resume if self.delivery.is_some() => {
                Err(ControlRequestError::UnexpectedField("resume"))
            }
            ControlOperation::Resume => Ok(()),
            ControlOperation::Pause if self.message.is_some() || self.delivery.is_some() => {
                Err(ControlRequestError::UnexpectedField("pause"))
            }
            ControlOperation::Pause => Ok(()),
        }
    }

    /// The Hub → Worker payload for this request on `task_id`.
    pub fn into_payload(self, task_id: TaskId) -> TaskControlPayload {
        TaskControlPayload {
            task_id,
            request_id: self.request_id,
            operation: self.operation,
            message: self.message,
            delivery: self.delivery,
        }
    }
}

/// `task.control` (Hub → Worker): one live control request for the Worker's claimed Task.
/// This is also the request type the Adapter receives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskControlPayload {
    pub task_id: TaskId,
    pub request_id: String,
    pub operation: ControlOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<AppendDelivery>,
}

/// The identity-free core of a control answer, produced by the Adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlAnswer {
    pub outcome: ControlOutcome,
    pub delivery: Option<AppendDelivery>,
    pub reason: Option<ControlReason>,
    pub state: Option<ExecutionControlState>,
}

impl ControlAnswer {
    /// An answer with a reason and no live state.
    pub fn bare(outcome: ControlOutcome, reason: ControlReason) -> Self {
        Self {
            outcome,
            delivery: None,
            reason: Some(reason),
            state: None,
        }
    }
}

/// `task.control_result` (Worker → Hub) payload, and the `POST`/`GET /v1/tasks/{id}/control`
/// response body. The Worker sets the envelope `replyTo` to the request frame's
/// `messageId`; the Hub accepts it only when `replyTo`, `taskId`, `requestId` and
/// `operation` match its outstanding request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskControlReply {
    pub task_id: TaskId,
    pub request_id: String,
    pub operation: ControlOperation,
    pub outcome: ControlOutcome,
    /// For an accepted `append`: how the message was handed over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<AppendDelivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ControlReason>,
    /// The live execution condition after the request, when the Worker could observe it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ExecutionControlState>,
}

impl TaskControlReply {
    /// Bind an Adapter answer to the request it answers.
    pub fn answering(request: &TaskControlPayload, answer: ControlAnswer) -> Self {
        Self {
            task_id: request.task_id.clone(),
            request_id: request.request_id.clone(),
            operation: request.operation,
            outcome: answer.outcome,
            delivery: answer.delivery,
            reason: answer.reason,
            state: answer.state,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(operation: ControlOperation) -> TaskControlRequest {
        TaskControlRequest {
            request_id: "req_1".into(),
            operation,
            message: None,
            delivery: None,
        }
    }

    #[test]
    fn wire_names_are_camel_case() {
        assert_eq!(
            serde_json::to_value(AppendDelivery::FollowUp).unwrap(),
            "followUp"
        );
        assert_eq!(
            serde_json::to_value(ControlOutcome::Unavailable).unwrap(),
            "unavailable"
        );
        assert_eq!(
            serde_json::to_value(ControlReason::HeldByWorker).unwrap(),
            "heldByWorker"
        );
        assert_eq!(
            serde_json::to_value(ExecutionCondition::Pausing).unwrap(),
            "pausing"
        );
        let value = serde_json::to_value(TaskControlRequest {
            message: Some("hi".into()),
            delivery: Some(AppendDelivery::Steer),
            ..request(ControlOperation::Append)
        })
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({"requestId":"req_1","operation":"append","message":"hi","delivery":"steer"})
        );
        assert!(serde_json::from_str::<TaskControlRequest>(
            r#"{"requestId":"r","operation":"pause","extra":1}"#
        )
        .is_err());
        assert!(serde_json::from_str::<ControlReason>(r#""somethingElse""#).is_err());
    }

    #[test]
    fn validation_rejects_malformed_requests() {
        assert!(request(ControlOperation::Pause).validate().is_ok());
        assert!(request(ControlOperation::Resume).validate().is_ok());
        assert_eq!(
            request(ControlOperation::Status).validate(),
            Err(ControlRequestError::StatusIsRead)
        );
        assert_eq!(
            request(ControlOperation::Append).validate(),
            Err(ControlRequestError::MissingMessage)
        );
        let mut blank = request(ControlOperation::Resume);
        blank.message = Some("  \n".into());
        assert_eq!(blank.validate(), Err(ControlRequestError::BlankMessage));
        let mut bad = request(ControlOperation::Pause);
        bad.request_id = "has space".into();
        assert_eq!(bad.validate(), Err(ControlRequestError::RequestId));
        bad.request_id = "x".repeat(65);
        assert_eq!(bad.validate(), Err(ControlRequestError::RequestId));
        let mut pause = request(ControlOperation::Pause);
        pause.message = Some("no".into());
        assert!(pause.validate().is_err());
        let mut big = request(ControlOperation::Append);
        big.message = Some("x".repeat(MAX_CONTROL_MESSAGE_BYTES + 1));
        assert_eq!(big.validate(), Err(ControlRequestError::MessageTooLarge));
    }

    #[test]
    fn reply_binds_the_answer_and_omits_absent_fields() {
        let payload = request(ControlOperation::Pause).into_payload(TaskId::new("task_1"));
        let reply = TaskControlReply::answering(
            &payload,
            ControlAnswer::bare(ControlOutcome::Unavailable, ControlReason::WorkerOffline),
        );
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            serde_json::json!({"taskId":"task_1","requestId":"req_1","operation":"pause","outcome":"unavailable","reason":"workerOffline"})
        );
    }

    #[test]
    fn native_bound_is_below_the_hub_reply_timeout() {
        const _: () = assert!(NATIVE_CONTROL_BOUND_MS < CONTROL_REPLY_TIMEOUT_MS);
    }
}
