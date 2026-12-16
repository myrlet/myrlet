//! Live Harness control: the one shared request/reply envelope relayed
//! Client → Hub → Worker → Adapter (`worker-protocol.md#live-harness-control`).
//!
//! Nothing here is persisted by the Hub. A control request is correlated end to end by its
//! Client-chosen `requestId`; the Hub keeps the waiting reply only in memory and the Worker
//! remembers a bounded window of recent request IDs for the life of the native execution,
//! so an ambiguous delivery is never replayed blindly and a repeated ID never applies twice.
//! `append` and graceful `close` share the same envelope, correlation and authorization.

use serde::{Deserialize, Serialize};

use crate::id::TaskId;
use crate::task_input::TaskInputStatus;

/// Maximum length of a Client-chosen control `requestId`.
pub const MAX_CONTROL_REQUEST_ID_LEN: usize = 64;

/// Maximum UTF-8 length of an appended message (64 KiB, the Task prompt bound).
pub const MAX_CONTROL_MESSAGE_BYTES: usize = 64 * 1024;

/// How long the Hub waits for the claiming Worker's `task.control_result` before answering
/// the Client `uncertain`.
pub const CONTROL_REPLY_TIMEOUT_MS: u64 = 15_000;

/// Upper bound on any Worker-side wait for a native response while answering one control
/// request. Strictly below [`CONTROL_REPLY_TIMEOUT_MS`], so the Worker's more precise answer
/// reaches the Client before the Hub gives up.
pub const NATIVE_CONTROL_BOUND_MS: u64 = 10_000;

/// Maximum outstanding control requests the Hub relays to one Worker at a time; at most one
/// per Task.
pub const MAX_PENDING_CONTROLS_PER_WORKER: usize = 16;

/// The live operations of the shared control envelope.
///
/// `append` hands one message to the live execution; `close` latches a graceful drain so the
/// Worker finishes accepted work and then closes. Pause, resume, and a live status read are
/// not part of the `0.1.0` contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlOperation {
    Append,
    Close,
}

impl ControlOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Append => "append",
            Self::Close => "close",
        }
    }
}

/// How an appended message reaches the Harness.
///
/// `steer` asks for native active-turn steering; `followUp` queues the message to run after
/// the current turn. Neither claims the Harness consumed it.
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
    /// The Harness accepted input or the Worker latched graceful Close.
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
    /// The Task is not in a claimed live state (`starting`, `running`, `idle`, `closing`).
    TaskNotLive,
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
    NoActiveTurn,
    /// The requested `afterRound` no longer matches the Round the driver will act on.
    RoundMismatch,
    /// The native write or its response could not be observed.
    NativeDeliveryUnknown,
    /// The Harness answered the native request with an error.
    NativeRejected,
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

/// `POST /v1/tasks/{id}/control` body (Task write authority).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskControlRequest {
    /// Client-chosen stable correlation ID (`[A-Za-z0-9_-]`, 1..=64). Repeating the same
    /// request with the same ID returns the recorded answer instead of applying twice.
    pub request_id: String,
    pub operation: ControlOperation,
    /// The message appended to the active execution. Present exactly for `append`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Defaults to `followUp`. Present only for `append`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<AppendDelivery>,
    /// Optional compare-and-act guard: the driver applies the request only while its
    /// serialized state still matches this Round. Present only for `append`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_round: Option<u32>,
    /// Task-originated input provenance: the source Task whose execution context submitted
    /// this append. Validated by the Hub against the authenticated Worker's claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_task_id: Option<TaskId>,
}

/// Why a control request is malformed before it is relayed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ControlRequestError {
    #[error("requestId must be 1..=64 characters of [A-Za-z0-9_-]")]
    RequestId,
    #[error("an append request must carry a nonblank message")]
    BlankMessage,
    #[error("message exceeds {MAX_CONTROL_MESSAGE_BYTES} bytes")]
    MessageTooLarge,
    #[error("a close request must not carry a message, delivery, or afterRound")]
    UnexpectedMessage,
    #[error("afterRound is a positive Round number")]
    InvalidAfterRound,
    #[error("sourceTaskId is not a canonical task identifier")]
    SourceTaskId,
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
        self.validate_operation()
    }

    fn validate_operation(&self) -> Result<(), ControlRequestError> {
        match self.operation {
            ControlOperation::Close => {
                // A close names only the Task and its request ID.
                if self.message.is_some()
                    || self.delivery.is_some()
                    || self.after_round.is_some()
                    || self.source_task_id.is_some()
                {
                    return Err(ControlRequestError::UnexpectedMessage);
                }
                Ok(())
            }
            ControlOperation::Append => {
                if self.after_round == Some(0) {
                    return Err(ControlRequestError::InvalidAfterRound);
                }
                if self
                    .source_task_id
                    .as_ref()
                    .is_some_and(|task_id| !task_id.is_canonical())
                {
                    return Err(ControlRequestError::SourceTaskId);
                }
                let message = self
                    .message
                    .as_deref()
                    .ok_or(ControlRequestError::BlankMessage)?;
                if message.len() > MAX_CONTROL_MESSAGE_BYTES {
                    return Err(ControlRequestError::MessageTooLarge);
                }
                if message.trim().is_empty() {
                    return Err(ControlRequestError::BlankMessage);
                }
                Ok(())
            }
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
            after_round: self.after_round,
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
    /// The append message. A relayed `append` always carries one; `close` carries none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<AppendDelivery>,
    /// Optional compare-and-act guard, forwarded verbatim; the Worker checks it against its
    /// serialized driver state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_round: Option<u32>,
}

/// The identity-free core of a control answer, produced by the Adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlAnswer {
    pub outcome: ControlOutcome,
    pub delivery: Option<AppendDelivery>,
    pub reason: Option<ControlReason>,
    /// The Round actually running (or the expected next Round) this answer refers to. For an
    /// accepted idle input this is the anticipated new Round; the client correlates the
    /// actual start through the Round's `requestId`.
    pub round_number: Option<u32>,
    /// `true` when `round_number` is the anticipated new Round that has not opened yet and
    /// idle-start correlation therefore requires the exact `requestId`; `false` when the
    /// Round was already open when the request was applied.
    pub starts_round: bool,
}

impl ControlAnswer {
    /// An answer with a reason and no delivery.
    pub fn bare(outcome: ControlOutcome, reason: ControlReason) -> Self {
        Self {
            outcome,
            delivery: None,
            reason: Some(reason),
            round_number: None,
            starts_round: false,
        }
    }
}

/// `task.control_result` (Worker → Hub) payload, and the `POST /v1/tasks/{id}/control`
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
    /// The Round actually running or the expected next Round; `None` when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_number: Option<u32>,
    /// `true` when the answer anticipates a new Round whose start must be correlated by the
    /// exact `requestId`; `false` when the Round was already open.
    pub starts_round: bool,
    /// Durable Task input identity for a persisted `followUp` reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_id: Option<String>,
    /// Persisted Task input status for a durable `followUp` reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_status: Option<TaskInputStatus>,
    /// Drained batch identity (also the Worker Control requestId) carrying the input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    /// Target Round correlated to the delivered batch, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_round_number: Option<u32>,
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
            round_number: answer.round_number,
            starts_round: answer.starts_round,
            input_id: None,
            input_status: None,
            batch_id: None,
            target_round_number: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> TaskControlRequest {
        TaskControlRequest {
            request_id: "req_1".into(),
            operation: ControlOperation::Append,
            message: Some("continue".into()),
            delivery: None,
            after_round: None,
            source_task_id: None,
        }
    }

    fn close() -> TaskControlRequest {
        TaskControlRequest {
            request_id: "req_close".into(),
            operation: ControlOperation::Close,
            message: None,
            delivery: None,
            after_round: None,
            source_task_id: None,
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
            serde_json::to_value(ControlReason::ControlBusy).unwrap(),
            "controlBusy"
        );
        let value = serde_json::to_value(TaskControlRequest {
            delivery: Some(AppendDelivery::Steer),
            ..request()
        })
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({"requestId":"req_1","operation":"append","message":"continue","delivery":"steer"})
        );
        let value = serde_json::to_value(close()).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"requestId":"req_close","operation":"close"}),
            "a close carries neither a message nor a delivery"
        );
        let guarded = serde_json::to_value(TaskControlRequest {
            after_round: Some(2),
            ..request()
        })
        .unwrap();
        assert_eq!(guarded["afterRound"], 2);
        let decoded: TaskControlRequest =
            serde_json::from_str(r#"{"requestId":"r","operation":"close"}"#).unwrap();
        assert_eq!(decoded.operation, ControlOperation::Close);
        assert_eq!(decoded.message, None);
        assert_eq!(decoded.delivery, None);
        assert!(serde_json::from_str::<TaskControlRequest>(
            r#"{"requestId":"r","operation":"append","message":"x","extra":1}"#
        )
        .is_err());
        assert!(serde_json::from_str::<ControlReason>(r#""somethingElse""#).is_err());
    }

    #[test]
    fn validation_rejects_malformed_requests() {
        assert!(request().validate().is_ok());
        let mut blank = request();
        blank.message = Some("  \n".into());
        assert_eq!(blank.validate(), Err(ControlRequestError::BlankMessage));
        let mut missing = request();
        missing.message = None;
        assert_eq!(
            missing.validate(),
            Err(ControlRequestError::BlankMessage),
            "an append always carries a message"
        );
        let mut bad = request();
        bad.request_id = "has space".into();
        assert_eq!(bad.validate(), Err(ControlRequestError::RequestId));
        bad.request_id = "x".repeat(65);
        assert_eq!(bad.validate(), Err(ControlRequestError::RequestId));
        let mut big = request();
        big.message = Some("x".repeat(MAX_CONTROL_MESSAGE_BYTES + 1));
        assert_eq!(big.validate(), Err(ControlRequestError::MessageTooLarge));

        // A close carries only its request ID and operation.
        assert!(close().validate().is_ok());
        let mut speaking = close();
        speaking.message = Some("not a close".into());
        assert_eq!(
            speaking.validate(),
            Err(ControlRequestError::UnexpectedMessage)
        );
        let mut steering = close();
        steering.delivery = Some(AppendDelivery::Steer);
        assert_eq!(
            steering.validate(),
            Err(ControlRequestError::UnexpectedMessage)
        );
        let mut guarded = close();
        guarded.after_round = Some(1);
        assert_eq!(
            guarded.validate(),
            Err(ControlRequestError::UnexpectedMessage),
            "afterRound guards an append only"
        );
        let mut zero_round = request();
        zero_round.after_round = Some(0);
        assert_eq!(
            zero_round.validate(),
            Err(ControlRequestError::InvalidAfterRound)
        );
        let mut bad_source = request();
        bad_source.source_task_id = Some(TaskId::new("bad"));
        assert_eq!(
            bad_source.validate(),
            Err(ControlRequestError::SourceTaskId)
        );
        let mut closing_source = close();
        closing_source.source_task_id = Some(TaskId::new("ABCDEFGHJKMNPQRS"));
        assert_eq!(
            closing_source.validate(),
            Err(ControlRequestError::UnexpectedMessage)
        );
    }

    #[test]
    fn reply_binds_the_answer_and_omits_absent_fields() {
        let payload = request().into_payload(TaskId::new("task_1"));
        let reply = TaskControlReply::answering(
            &payload,
            ControlAnswer::bare(ControlOutcome::Unavailable, ControlReason::WorkerOffline),
        );
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            serde_json::json!({"taskId":"task_1","requestId":"req_1","operation":"append","outcome":"unavailable","reason":"workerOffline","startsRound":false})
        );
    }

    #[test]
    fn an_accepted_idle_input_anticipates_a_round() {
        let payload = request().into_payload(TaskId::new("task_1"));
        let reply = TaskControlReply::answering(
            &payload,
            ControlAnswer {
                outcome: ControlOutcome::Accepted,
                delivery: Some(AppendDelivery::FollowUp),
                reason: None,
                round_number: Some(3),
                starts_round: true,
            },
        );
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["roundNumber"], 3);
        assert_eq!(value["startsRound"], true);
        assert_eq!(
            serde_json::from_value::<TaskControlReply>(value).unwrap(),
            reply
        );
        // An answer about an already-open Round sets `startsRound: false`.
        let open = TaskControlReply {
            round_number: Some(2),
            starts_round: false,
            ..reply
        };
        assert_eq!(serde_json::to_value(&open).unwrap()["startsRound"], false);
    }

    #[test]
    fn payload_carries_a_message_only_for_append() {
        let payload = request().into_payload(TaskId::new("task_1"));
        assert_eq!(payload.message.as_deref(), Some("continue"));
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["message"], "continue");
        assert!(value.get("afterRound").is_none());

        let decoded: TaskControlPayload = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, payload);

        // A close payload omits the message and delivery entirely.
        let close = close().into_payload(TaskId::new("task_1"));
        assert_eq!(close.message, None);
        let value = serde_json::to_value(&close).unwrap();
        assert!(value.get("message").is_none());
        assert!(value.get("delivery").is_none());
        assert!(value.get("afterRound").is_none());
        assert_eq!(value["operation"], "close");
        let decoded: TaskControlPayload = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, close);
    }

    #[test]
    fn native_bound_is_below_the_hub_reply_timeout() {
        const _: () = assert!(NATIVE_CONTROL_BOUND_MS < CONTROL_REPLY_TIMEOUT_MS);
    }
}
