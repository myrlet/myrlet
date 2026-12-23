//! Live Harness control: the one shared request/reply envelope relayed
//! Client → Hub → Worker → Adapter (`worker-protocol.md#live-harness-control`).
//!
//! Nothing here is persisted by the Hub. A control request is correlated end to end by its
//! Client-chosen `requestId`; the Hub keeps the waiting reply only in memory and the Worker
//! remembers a bounded window of recent request IDs for the life of the native execution,
//! so an ambiguous delivery is never replayed blindly and a repeated ID never applies twice.
//! `append`, `interrupt`, and graceful `close` share the same envelope, correlation and
//! authorization.

use serde::{Deserialize, Deserializer, Serialize};

use crate::id::TaskId;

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

/// Maximum outstanding control requests (active plus waiting) the Hub holds for one Worker.
pub const MAX_PENDING_CONTROLS_PER_WORKER: usize = 16;

/// Maximum waiting control requests queued behind the active request of one Task.
pub const MAX_TASK_CONTROL_WAITERS: usize = 5;

/// The live operations of the shared control envelope.
///
/// `append` hands one message to the live execution as a Harness-native Steer while a
/// turn is active, or starts the next native turn from Idle;
/// `interrupt` asks the active native turn to stop while preserving the live execution and
/// Session; `close` latches a graceful drain so the Worker finishes accepted work and then
/// closes. Pause is an operation, not a Task status, and there is no separate resume
/// operation: a later Append resumes an interrupted execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlOperation {
    Append,
    Interrupt,
    Close,
}

impl ControlOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Append => "append",
            Self::Interrupt => "interrupt",
            Self::Close => "close",
        }
    }
}

/// The explicit answer to one control request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ControlOutcome {
    /// The Harness accepted input as a native Steer (acceptance is not consumption), an
    /// Interrupt was confirmed and durably settled, or the Worker latched graceful Close.
    Accepted,
    /// Not accepted or retained for execution. The input was invalid for the current
    /// condition or the native Steer was refused. Rejection does not prove nothing was sent
    /// natively: a native Steer may already have been transmitted before the Worker rejects
    /// it (for example `noActiveTurn`). `Unsupported` and `Unavailable` guarantee no native
    /// send.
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
    /// The claiming Worker has no current connection, or its frame could not be queued or
    /// was never written.
    WorkerOffline,
    /// The Worker does not hold a live native execution for this Task.
    NoLiveExecution,
    /// The native control channel was lost (for example after a Worker restart).
    ControlChannelLost,
    /// The Executor kind has no interactive interface (`process`).
    NotInteractive,
    /// The Harness or installed version does not offer this operation.
    NotSupported,
    /// Final handling started and no new input is accepted.
    Closing,
    NoActiveTurn,
    /// The requested `afterRound` no longer matches the Round the driver will act on.
    RoundMismatch,
    /// The native write or its response could not be observed.
    NativeDeliveryUnknown,
    /// The Harness answered the native request with an error.
    NativeRejected,
    /// The Worker did not answer within the Hub's bounded wait after its frame was written.
    ReplyTimeout,
    /// The Worker connection changed while the request was outstanding.
    ConnectionChanged,
    /// A request with the same `requestId` is still being processed; its effect is unknown.
    RequestInFlight,
    /// The Task's control gate or the Worker's aggregate gate is full, or control cannot
    /// currently be accepted for another independent contract reason.
    ControlBusy,
    /// The `requestId` was already used for a different request on this execution.
    RequestIdReused,
    /// An Interrupt barrier preempted this queued Append before its frame was written; it
    /// was definitely not delivered and is never retried automatically.
    SupersededByInterrupt,
    /// The Interrupt barrier was not confirmed (rejected, unsupported, or uncertain), so
    /// this queued Append was dropped without delivery.
    InterruptFailed,
}

/// `POST /v1/tasks/{id}/control` body (Task write authority).
///
/// Internally tagged by `operation`: each variant carries only the fields that belong to
/// that operation, so invalid combinations are rejected at the serde boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "operation", rename_all = "camelCase")]
pub enum TaskControlRequest {
    Append {
        /// Client-chosen stable correlation ID (`[A-Za-z0-9_-]`, 1..=64). Repeating the same
        /// request with the same ID returns the recorded answer instead of applying twice.
        #[serde(rename = "requestId")]
        request_id: String,
        message: String,
        /// Optional compare-and-act guard: the driver applies the request only while its
        /// serialized state still matches this Round.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "afterRound"
        )]
        after_round: Option<u32>,
    },
    Interrupt {
        /// Client-chosen stable correlation ID (`[A-Za-z0-9_-]`, 1..=64).
        #[serde(rename = "requestId")]
        request_id: String,
    },
    Close {
        /// Client-chosen stable correlation ID (`[A-Za-z0-9_-]`, 1..=64).
        #[serde(rename = "requestId")]
        request_id: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawTaskControlRequest {
    request_id: String,
    operation: ControlOperation,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    after_round: Option<u32>,
}

impl<'de> Deserialize<'de> for TaskControlRequest {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        use serde::de::Error as _;

        let raw = RawTaskControlRequest::deserialize(deserializer)?;
        match raw.operation {
            ControlOperation::Append => {
                let message = raw.message.ok_or_else(|| {
                    D::Error::custom("invalid `message`: an append request must carry a message")
                })?;
                Ok(Self::Append {
                    request_id: raw.request_id,
                    message,
                    after_round: raw.after_round,
                })
            }
            ControlOperation::Interrupt => {
                if raw.message.is_some() || raw.after_round.is_some() {
                    return Err(D::Error::custom(
                        "invalid `message`: an interrupt request must not carry a message or afterRound",
                    ));
                }
                Ok(Self::Interrupt {
                    request_id: raw.request_id,
                })
            }
            ControlOperation::Close => {
                if raw.message.is_some() || raw.after_round.is_some() {
                    return Err(D::Error::custom(
                        "invalid `message`: a close request must not carry a message or afterRound",
                    ));
                }
                Ok(Self::Close {
                    request_id: raw.request_id,
                })
            }
        }
    }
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
    #[error("afterRound is a positive Round number")]
    InvalidAfterRound,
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
    pub fn request_id(&self) -> &str {
        match self {
            Self::Append { request_id, .. }
            | Self::Interrupt { request_id }
            | Self::Close { request_id } => request_id,
        }
    }

    pub fn operation(&self) -> ControlOperation {
        match self {
            Self::Append { .. } => ControlOperation::Append,
            Self::Interrupt { .. } => ControlOperation::Interrupt,
            Self::Close { .. } => ControlOperation::Close,
        }
    }

    pub fn after_round(&self) -> Option<u32> {
        match self {
            Self::Append { after_round, .. } => *after_round,
            Self::Interrupt { .. } | Self::Close { .. } => None,
        }
    }

    /// Validate the Client request shape. Execution-state checks happen at the Worker.
    pub fn validate(&self) -> Result<(), ControlRequestError> {
        if !valid_control_request_id(self.request_id()) {
            return Err(ControlRequestError::RequestId);
        }
        if let Self::Append {
            message,
            after_round,
            ..
        } = self
        {
            if *after_round == Some(0) {
                return Err(ControlRequestError::InvalidAfterRound);
            }
            if message.len() > MAX_CONTROL_MESSAGE_BYTES {
                return Err(ControlRequestError::MessageTooLarge);
            }
            if message.trim().is_empty() {
                return Err(ControlRequestError::BlankMessage);
            }
        }
        Ok(())
    }

    /// The Hub → Worker payload for this request on `task_id`.
    pub fn into_payload(self, task_id: TaskId) -> TaskControlPayload {
        match self {
            Self::Append {
                request_id,
                message,
                after_round,
            } => TaskControlPayload {
                task_id,
                request_id,
                operation: ControlOperation::Append,
                message: Some(message),
                after_round,
            },
            Self::Interrupt { request_id } => TaskControlPayload {
                task_id,
                request_id,
                operation: ControlOperation::Interrupt,
                message: None,
                after_round: None,
            },
            Self::Close { request_id } => TaskControlPayload {
                task_id,
                request_id,
                operation: ControlOperation::Close,
                message: None,
                after_round: None,
            },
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
    /// The append message. A relayed `append` always carries one; `interrupt` and `close`
    /// carry none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Optional compare-and-act guard, forwarded verbatim; the Worker checks it against its
    /// serialized driver state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_round: Option<u32>,
}

/// The identity-free core of a control answer, produced by the Adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlAnswer {
    pub outcome: ControlOutcome,
    pub reason: Option<ControlReason>,
    /// The Round actually running (or the expected next Round) this answer refers to. For an
    /// accepted idle input this is the anticipated new Round; for an accepted Interrupt it
    /// is the interrupted Round. The client correlates the actual start through the Round's
    /// `requestId`.
    pub round_number: Option<u32>,
    /// `true` when `round_number` is the anticipated new Round that has not opened yet and
    /// idle-start correlation therefore requires the exact `requestId`; `false` when the
    /// Round was already open when the request was applied.
    pub starts_round: bool,
}

impl ControlAnswer {
    /// An answer with a reason and no Round correlation.
    pub fn bare(outcome: ControlOutcome, reason: ControlReason) -> Self {
        Self {
            outcome,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ControlReason>,
    /// The Round actually running, the interrupted Round, or the expected next Round;
    /// `None` when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_number: Option<u32>,
    /// `true` when the answer anticipates a new Round whose start must be correlated by the
    /// exact `requestId`; `false` when the Round was already open.
    pub starts_round: bool,
}

impl TaskControlReply {
    /// Bind an Adapter answer to the request it answers.
    pub fn answering(request: &TaskControlPayload, answer: ControlAnswer) -> Self {
        Self {
            task_id: request.task_id.clone(),
            request_id: request.request_id.clone(),
            operation: request.operation,
            outcome: answer.outcome,
            reason: answer.reason,
            round_number: answer.round_number,
            starts_round: answer.starts_round,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> TaskControlRequest {
        TaskControlRequest::Append {
            request_id: "req_1".into(),
            message: "continue".into(),
            after_round: None,
        }
    }

    fn close() -> TaskControlRequest {
        TaskControlRequest::Close {
            request_id: "req_close".into(),
        }
    }

    fn interrupt() -> TaskControlRequest {
        TaskControlRequest::Interrupt {
            request_id: "req_pause".into(),
        }
    }

    #[test]
    fn wire_names_and_round_trips_match_the_operation_variant() {
        assert_eq!(
            serde_json::to_value(ControlOperation::Interrupt).unwrap(),
            "interrupt"
        );
        assert_eq!(
            serde_json::to_value(ControlOutcome::Unavailable).unwrap(),
            "unavailable"
        );
        assert_eq!(
            serde_json::to_value(ControlReason::ControlBusy).unwrap(),
            "controlBusy"
        );
        assert_eq!(
            serde_json::to_value(ControlReason::SupersededByInterrupt).unwrap(),
            "supersededByInterrupt"
        );
        let append = serde_json::to_value(request()).unwrap();
        assert_eq!(
            append,
            serde_json::json!({"requestId":"req_1","operation":"append","message":"continue"})
        );
        assert_eq!(
            serde_json::from_value::<TaskControlRequest>(append).unwrap(),
            request()
        );
        let close_value = serde_json::to_value(close()).unwrap();
        assert_eq!(
            close_value,
            serde_json::json!({"requestId":"req_close","operation":"close"}),
            "a close carries only its request ID and operation"
        );
        assert_eq!(
            serde_json::from_value::<TaskControlRequest>(close_value).unwrap(),
            close()
        );
        let interrupt_value = serde_json::to_value(interrupt()).unwrap();
        assert_eq!(
            interrupt_value,
            serde_json::json!({"requestId":"req_pause","operation":"interrupt"})
        );
        assert_eq!(
            serde_json::from_value::<TaskControlRequest>(interrupt_value).unwrap(),
            interrupt()
        );
        let guarded = TaskControlRequest::Append {
            request_id: "req_1".into(),
            message: "continue".into(),
            after_round: Some(2),
        };
        let guarded_value = serde_json::to_value(&guarded).unwrap();
        assert_eq!(guarded_value["afterRound"], 2);
        assert_eq!(
            serde_json::from_value::<TaskControlRequest>(guarded_value).unwrap(),
            guarded
        );
        assert!(serde_json::from_str::<ControlReason>(r#""somethingElse""#).is_err());
    }

    #[test]
    fn serde_rejects_fields_that_do_not_belong_to_the_operation() {
        for malformed in [
            r#"{"requestId":"r","operation":"append"}"#,
            r#"{"requestId":"r","operation":"append","message":"x","extra":1}"#,
            r#"{"requestId":"r","operation":"append","message":"x","delivery":"followUp"}"#,
            r#"{"requestId":"r","operation":"close","message":"x"}"#,
            r#"{"requestId":"r","operation":"close","afterRound":1}"#,
            r#"{"requestId":"r","operation":"interrupt","message":"x"}"#,
            r#"{"requestId":"r","operation":"interrupt","afterRound":1}"#,
            r#"{"requestId":"r","operation":"unknown"}"#,
            r#"{"requestId":"r"}"#,
            r#"{"operation":"close"}"#,
            r#"{"requestId":"r","operation":"append","message":7}"#,
        ] {
            assert!(
                serde_json::from_str::<TaskControlRequest>(malformed).is_err(),
                "{malformed} must be rejected"
            );
        }
    }

    #[test]
    fn validation_rejects_malformed_requests() {
        assert!(request().validate().is_ok());
        let mut blank = request();
        if let TaskControlRequest::Append { message, .. } = &mut blank {
            *message = "  \n".into();
        }
        assert_eq!(blank.validate(), Err(ControlRequestError::BlankMessage));
        let mut bad = request();
        if let TaskControlRequest::Append { request_id, .. } = &mut bad {
            *request_id = "has space".into();
        }
        assert_eq!(bad.validate(), Err(ControlRequestError::RequestId));
        if let TaskControlRequest::Append { request_id, .. } = &mut bad {
            *request_id = "x".repeat(65);
        }
        assert_eq!(bad.validate(), Err(ControlRequestError::RequestId));
        let mut big = request();
        if let TaskControlRequest::Append { message, .. } = &mut big {
            *message = "x".repeat(MAX_CONTROL_MESSAGE_BYTES + 1);
        }
        assert_eq!(big.validate(), Err(ControlRequestError::MessageTooLarge));

        // Interrupt and close carry only their request ID and operation.
        assert!(close().validate().is_ok());
        assert!(interrupt().validate().is_ok());
        let mut zero_round = TaskControlRequest::Append {
            request_id: "req_1".into(),
            message: "continue".into(),
            after_round: Some(0),
        };
        assert_eq!(
            zero_round.validate(),
            Err(ControlRequestError::InvalidAfterRound)
        );
        if let TaskControlRequest::Append { request_id, .. } = &mut zero_round {
            *request_id = "bad id".into();
        }
        assert_eq!(zero_round.validate(), Err(ControlRequestError::RequestId));
    }

    #[test]
    fn reply_binds_the_answer_and_omits_absent_fields() {
        let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        let payload = request().into_payload(task_id.clone());
        let reply = TaskControlReply::answering(
            &payload,
            ControlAnswer::bare(ControlOutcome::Unavailable, ControlReason::WorkerOffline),
        );
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            serde_json::json!({"taskId":"ABCDEFGHJKMNPQRS","requestId":"req_1","operation":"append","outcome":"unavailable","reason":"workerOffline","startsRound":false})
        );
    }

    #[test]
    fn an_accepted_idle_input_anticipates_a_round() {
        let payload = request().into_payload(TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
        let reply = TaskControlReply::answering(
            &payload,
            ControlAnswer {
                outcome: ControlOutcome::Accepted,
                reason: None,
                round_number: Some(3),
                starts_round: true,
            },
        );
        let value = serde_json::to_value(&reply).unwrap();
        assert_eq!(value["roundNumber"], 3);
        assert_eq!(value["startsRound"], true);
        assert!(value.get("delivery").is_none());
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
        let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        let payload = request().into_payload(task_id.clone());
        assert_eq!(payload.message.as_deref(), Some("continue"));
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["message"], "continue");
        assert!(value.get("afterRound").is_none());

        let decoded: TaskControlPayload = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, payload);

        // A close payload omits the message and guard entirely.
        let close = close().into_payload(task_id.clone());
        assert_eq!(close.message, None);
        let value = serde_json::to_value(&close).unwrap();
        assert!(value.get("message").is_none());
        assert!(value.get("afterRound").is_none());
        assert_eq!(value["operation"], "close");
        let decoded: TaskControlPayload = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, close);

        // An interrupt payload likewise carries only its operation.
        let pause = interrupt().into_payload(task_id);
        let value = serde_json::to_value(&pause).unwrap();
        assert_eq!(value["operation"], "interrupt");
        assert!(value.get("message").is_none());
        assert!(value.get("afterRound").is_none());
    }

    #[test]
    fn native_bound_is_below_the_hub_reply_timeout() {
        const _: () = assert!(NATIVE_CONTROL_BOUND_MS < CONTROL_REPLY_TIMEOUT_MS);
    }
}
