//! The shared operator Inbox (`hub-api.md#operator-inbox`, `authorization.md#inbox-authority`).
//!
//! The originating Task is the sender and the authenticated Worker is immutable attribution.
//! A message gives no Task access. Admin and Owner-tier Workers read the shared Inbox;
//! notices need no answer, while a decision request carries immutable choices and at most one
//! durable answer.

use serde::{Deserialize, Serialize};

use crate::control::TaskControlReply;
use crate::id::{TaskId, WorkerId};

/// Maximum content size of one immutable message, in UTF-8 bytes.
pub const MAX_INBOX_MARKDOWN_BYTES: usize = 64 * 1024;
/// Default page size of `GET /v1/inbox`.
pub const DEFAULT_INBOX_LIMIT: usize = 20;
/// Maximum page size of `GET /v1/inbox`.
pub const MAX_INBOX_LIMIT: usize = 50;
/// Maximum immutable suggested choices on one decision request.
pub const MAX_INBOX_CHOICES: usize = 16;
/// Maximum UTF-8 byte length of one stable choice ID.
pub const MAX_INBOX_CHOICE_ID_LEN: usize = 32;
/// Maximum UTF-8 byte length of one choice label.
pub const MAX_INBOX_CHOICE_LABEL_BYTES: usize = 256;
/// Maximum UTF-8 byte length of a free-text answer. Bounded so the attributed Task Append
/// text stays within the 64 KiB control message bound.
pub const MAX_INBOX_ANSWER_BYTES: usize = 60 * 1024;
/// Default page size of `GET /v1/inbox/summary`.
pub const DEFAULT_INBOX_SUMMARY_LIMIT: usize = 50;
/// Maximum page size of `GET /v1/inbox/summary`.
pub const MAX_INBOX_SUMMARY_LIMIT: usize = 100;

/// One immutable suggested choice on a decision request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxChoice {
    pub id: String,
    pub label: String,
}

/// Explicit decision-request payload. Presence defines a decision request; absence is a notice.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxDecision {
    #[serde(default)]
    pub choices: Vec<InboxChoice>,
}

impl InboxDecision {
    /// Validate the bounded immutable choice list.
    pub fn validate(&self) -> Result<(), InboxValidationError> {
        if self.choices.len() > MAX_INBOX_CHOICES {
            return Err(InboxValidationError::TooManyChoices);
        }
        for (index, choice) in self.choices.iter().enumerate() {
            if !is_choice_id(&choice.id) {
                return Err(InboxValidationError::InvalidChoiceId);
            }
            if choice.label.trim().is_empty() {
                return Err(InboxValidationError::EmptyChoiceLabel);
            }
            if choice.label.len() > MAX_INBOX_CHOICE_LABEL_BYTES {
                return Err(InboxValidationError::ChoiceLabelTooLong);
            }
            if self.choices[..index]
                .iter()
                .any(|seen| seen.id == choice.id)
            {
                return Err(InboxValidationError::DuplicateChoiceId);
            }
        }
        Ok(())
    }
}

/// The durable responder attribution on an Inbox answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InboxResponder {
    Admin,
    Worker { worker_id: WorkerId },
}

/// At most one durable answer associated with a decision message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub answered_by: InboxResponder,
    pub answered_at_ms: i64,
    /// The ordinary control outcome from forwarding the answer to the originating Task.
    pub append_result: TaskControlReply,
}

/// One Inbox message. `readAtMs` is the single shared marker managed by Admin only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxMessage {
    pub id: String,
    pub sender_worker_id: WorkerId,
    pub task_id: TaskId,
    pub markdown: String,
    pub created_at_ms: i64,
    pub read_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<InboxDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<InboxAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn_at_ms: Option<i64>,
}

impl InboxMessage {
    /// Whether this is a decision request still awaiting an answer or withdrawal.
    pub fn is_decision_pending(&self) -> bool {
        self.decision.is_some() && self.answer.is_none() && self.withdrawn_at_ms.is_none()
    }
}

/// `GET /v1/inbox` response: one page in descending `(createdAtMs, id)` order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxPage {
    pub messages: Vec<InboxMessage>,
    /// Opaque continuation; `null` on the last page.
    pub next_cursor: Option<String>,
}

/// One per-Task pending-decision and unread-notice summary entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxTaskSummary {
    pub task_id: TaskId,
    pub pending_decision_count: u64,
    pub unread_notice_count: u64,
}

/// `GET /v1/inbox/summary` response: one bounded page ordered by ascending `taskId`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxSummaryPage {
    pub tasks: Vec<InboxTaskSummary>,
    pub next_cursor: Option<String>,
}

/// `POST /v1/inbox` request. The originating Task is required and must be one the
/// authenticated sending Worker claimed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateMessageRequest {
    pub markdown: String,
    pub task_id: TaskId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<InboxDecision>,
}

impl CreateMessageRequest {
    /// Validate the content bound, canonical Task reference, and optional decision payload.
    pub fn validate(&self) -> Result<(), InboxValidationError> {
        validate_markdown(&self.markdown, InboxValidationError::EmptyMarkdown)?;
        if let Some(decision) = &self.decision {
            decision.validate()?;
        }
        Ok(())
    }
}

/// `POST /v1/inbox/{id}/answer` request: exactly one of a supported choice ID or free text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnswerMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl AnswerMessageRequest {
    /// Validate the standalone answer shape and its own bounds.
    pub fn validate_shape(&self) -> Result<(), InboxValidationError> {
        match (&self.choice_id, &self.text) {
            (Some(choice_id), None) => {
                if is_choice_id(choice_id) {
                    Ok(())
                } else {
                    Err(InboxValidationError::UnsupportedChoice)
                }
            }
            (None, Some(text)) => validate_answer_text(text),
            _ => Err(InboxValidationError::AnswerShape),
        }
    }

    /// Validate this answer against the immutable original decision choices.
    pub fn validate_for(&self, decision: &InboxDecision) -> Result<(), InboxValidationError> {
        self.validate_shape()?;
        if let Some(choice_id) = &self.choice_id {
            if !decision
                .choices
                .iter()
                .any(|choice| &choice.id == choice_id)
            {
                return Err(InboxValidationError::UnsupportedChoice);
            }
        }
        Ok(())
    }
}

/// Externally tagged so a PATCH carries exactly one non-null lifecycle operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateMessageRequest {
    Read(bool),
    Withdraw(bool),
}

impl UpdateMessageRequest {
    pub fn validate(&self) -> Result<(), InboxValidationError> {
        match self {
            Self::Read(_) => Ok(()),
            Self::Withdraw(true) => Ok(()),
            Self::Withdraw(false) => Err(InboxValidationError::InvalidWithdraw),
        }
    }
}

/// Rejection reasons for an invalid Inbox request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InboxValidationError {
    #[error("markdown must not be blank")]
    EmptyMarkdown,
    #[error("content exceeds the 64 KiB UTF-8 limit")]
    MarkdownTooLong,
    #[error("a decision request has at most {MAX_INBOX_CHOICES} choices")]
    TooManyChoices,
    #[error("a choice ID must be 1..={MAX_INBOX_CHOICE_ID_LEN} characters of [A-Za-z0-9_-]")]
    InvalidChoiceId,
    #[error("a choice ID must be unique within the decision request")]
    DuplicateChoiceId,
    #[error("a choice label must not be blank")]
    EmptyChoiceLabel,
    #[error("a choice label exceeds {MAX_INBOX_CHOICE_LABEL_BYTES} UTF-8 bytes")]
    ChoiceLabelTooLong,
    #[error("an answer must carry exactly one of choiceId or text")]
    AnswerShape,
    #[error("choiceId is not a choice offered by this decision request")]
    UnsupportedChoice,
    #[error("answer text must not be blank")]
    EmptyAnswer,
    #[error("answer text exceeds the 60 KiB UTF-8 limit")]
    AnswerTooLong,
    #[error("withdraw must be true")]
    InvalidWithdraw,
}

fn validate_markdown(
    markdown: &str,
    empty: InboxValidationError,
) -> Result<(), InboxValidationError> {
    if markdown.trim().is_empty() {
        return Err(empty);
    }
    if markdown.len() > MAX_INBOX_MARKDOWN_BYTES {
        return Err(InboxValidationError::MarkdownTooLong);
    }
    Ok(())
}

fn validate_answer_text(text: &str) -> Result<(), InboxValidationError> {
    if text.trim().is_empty() {
        return Err(InboxValidationError::EmptyAnswer);
    }
    if text.len() > MAX_INBOX_ANSWER_BYTES {
        return Err(InboxValidationError::AnswerTooLong);
    }
    Ok(())
}

/// Whether `raw` is a stable choice ID: `[A-Za-z0-9_-]`, 1..=32 bytes.
pub fn is_choice_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_INBOX_CHOICE_ID_LEN
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// The deterministic Append `requestId` used to forward one Inbox answer. The message ID is
/// fixed-shape (`msg_` plus 32 hex digits), so the result is always a valid control request ID.
pub fn inbox_answer_request_id(message_id: &str) -> String {
    format!("inbox_{message_id}")
}

/// Whether `raw` is an opaque message ID: `msg_` plus 32 lowercase hex characters.
pub fn is_message_id(raw: &str) -> bool {
    let Some(hex) = raw.strip_prefix("msg_") else {
        return false;
    };
    hex.len() == 32
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Generate one opaque message ID.
pub fn generate_message_id() -> String {
    format!("msg_{:032x}", rand::random::<u128>())
}

/// The opaque keyset continuation of `GET /v1/inbox`.
///
/// The Hub validates its shape and applies the caller's visibility on every page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxCursor {
    pub created_at_ms: i64,
    pub id: String,
}

impl InboxCursor {
    /// Opaque wire form.
    pub fn encode(&self) -> String {
        format!("{}:{}", self.created_at_ms, self.id)
    }

    /// Decode a cursor previously produced by [`InboxCursor::encode`]; `None` when malformed.
    pub fn decode(raw: &str) -> Option<Self> {
        let (created, id) = raw.split_once(':')?;
        if !is_message_id(id) {
            return None;
        }
        // Only the canonical decimal form produced by `encode` is accepted, so a
        // padded or signed-zero cursor cannot alias a different page boundary.
        let created_at_ms = created.parse::<i64>().ok()?;
        if created_at_ms.to_string() != created {
            return None;
        }
        Some(Self {
            created_at_ms,
            id: id.to_owned(),
        })
    }
}

/// The opaque keyset continuation of `GET /v1/inbox/summary`: the last returned Task ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxSummaryCursor {
    pub task_id: TaskId,
}

impl InboxSummaryCursor {
    /// Opaque wire form.
    pub fn encode(&self) -> String {
        self.task_id.to_string()
    }

    /// Decode a cursor previously produced by [`InboxSummaryCursor::encode`]; `None` when malformed.
    pub fn decode(raw: &str) -> Option<Self> {
        let task_id = TaskId::new(raw).ok()?;
        Some(Self { task_id })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{ControlOperation, ControlOutcome, TaskControlReply};

    #[test]
    fn message_ids_use_the_opaque_hex_format() {
        let id = generate_message_id();
        assert!(is_message_id(&id), "{id}");
        for invalid in [
            "",
            "msg_",
            "msg_ABC",
            "msg_0000000000000000000000000000000G",
            "msg_00000000000000000000000000000000_",
            "art_00000000000000000000000000000000",
        ] {
            assert!(!is_message_id(invalid), "{invalid}");
        }
        assert!(is_choice_id("publish"));
        assert!(is_choice_id("wait_until-tomorrow"));
        for invalid in ["", "a b", "a/b", &"x".repeat(MAX_INBOX_CHOICE_ID_LEN + 1)] {
            assert!(!is_choice_id(invalid), "{invalid}");
        }
    }

    #[test]
    fn update_accepts_exactly_one_member() {
        let unread: UpdateMessageRequest = serde_json::from_str(r#"{"read":false}"#).unwrap();
        assert_eq!(unread.validate(), Ok(()));
        assert_eq!(serde_json::to_string(&unread).unwrap(), r#"{"read":false}"#);
        let withdraw: UpdateMessageRequest = serde_json::from_str(r#"{"withdraw":true}"#).unwrap();
        assert_eq!(withdraw.validate(), Ok(()));
        let false_withdraw: UpdateMessageRequest =
            serde_json::from_str(r#"{"withdraw":false}"#).unwrap();
        assert_eq!(
            false_withdraw.validate(),
            Err(InboxValidationError::InvalidWithdraw)
        );
        for raw in [
            r#"{"markdown":"new"}"#,
            r#"{"append":"more"}"#,
            r#"{"read":true,"append":null}"#,
            r#"{"read":true,"withdraw":true}"#,
            r#"{"sender":"x"}"#,
        ] {
            assert!(
                serde_json::from_str::<UpdateMessageRequest>(raw).is_err(),
                "{raw}"
            );
        }
    }

    #[test]
    fn content_bounds_name_the_blank_and_oversized_cases() {
        let blank: CreateMessageRequest =
            serde_json::from_str(r#"{"markdown":"  ","taskId":"ABCDEFGHJKMNPQRS"}"#).unwrap();
        assert_eq!(blank.validate(), Err(InboxValidationError::EmptyMarkdown));
        let oversized = "x".repeat(MAX_INBOX_MARKDOWN_BYTES + 1);
        let request = CreateMessageRequest {
            markdown: oversized,
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            decision: None,
        };
        assert_eq!(
            request.validate(),
            Err(InboxValidationError::MarkdownTooLong)
        );
    }

    #[test]
    fn a_message_requires_the_originating_task_and_forbids_identity_input() {
        assert!(serde_json::from_str::<CreateMessageRequest>(r#"{"markdown":"note"}"#).is_err());
        assert!(serde_json::from_str::<CreateMessageRequest>(
            r#"{"markdown":"note","taskId":"ABCDEFGHJKMNPQRS","senderWorkerId":"0000000000000000"}"#,
        )
        .is_err());
        let request: CreateMessageRequest =
            serde_json::from_str(r#"{"markdown":"note","taskId":"ABCDEFGHJKMNPQRS"}"#).unwrap();
        assert_eq!(request.validate(), Ok(()));
        assert!(request.decision.is_none());
    }

    #[test]
    fn decision_choices_are_optional_bounded_and_unique() {
        let free_text: CreateMessageRequest = serde_json::from_str(
            r#"{"markdown":"Which build?","taskId":"ABCDEFGHJKMNPQRS","decision":{"choices":[]}}"#,
        )
        .unwrap();
        assert_eq!(free_text.validate(), Ok(()));
        assert_eq!(free_text.decision.as_ref().unwrap().choices.len(), 0);

        let request: CreateMessageRequest = serde_json::from_str(
            r#"{"markdown":"Which build?","taskId":"ABCDEFGHJKMNPQRS","decision":{"choices":[{"id":"publish","label":"Publish now"},{"id":"wait","label":"Wait"}]}}"#,
        )
        .unwrap();
        assert_eq!(request.validate(), Ok(()));

        let duplicate = CreateMessageRequest {
            markdown: "q".into(),
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            decision: Some(InboxDecision {
                choices: vec![
                    InboxChoice {
                        id: "same".into(),
                        label: "a".into(),
                    },
                    InboxChoice {
                        id: "same".into(),
                        label: "b".into(),
                    },
                ],
            }),
        };
        assert_eq!(
            duplicate.validate(),
            Err(InboxValidationError::DuplicateChoiceId)
        );
        let too_many = InboxDecision {
            choices: (0..=MAX_INBOX_CHOICES)
                .map(|index| InboxChoice {
                    id: format!("c{index}"),
                    label: "Label".into(),
                })
                .collect(),
        };
        assert_eq!(
            too_many.validate(),
            Err(InboxValidationError::TooManyChoices)
        );
        let blank_label = InboxDecision {
            choices: vec![InboxChoice {
                id: "a".into(),
                label: " ".into(),
            }],
        };
        assert_eq!(
            blank_label.validate(),
            Err(InboxValidationError::EmptyChoiceLabel)
        );
        let multibyte = InboxDecision {
            choices: vec![InboxChoice {
                id: "a".into(),
                label: "\u{00e9}".repeat(MAX_INBOX_CHOICE_LABEL_BYTES / 2 + 1),
            }],
        };
        assert_eq!(
            multibyte.validate(),
            Err(InboxValidationError::ChoiceLabelTooLong),
            "choice labels are bounded in UTF-8 bytes, not scalars"
        );
    }

    #[test]
    fn answers_are_one_of_supported_choice_or_bounded_nonblank_text() {
        let decision = InboxDecision {
            choices: vec![InboxChoice {
                id: "publish".into(),
                label: "Publish now".into(),
            }],
        };
        let choice: AnswerMessageRequest =
            serde_json::from_str(r#"{"choiceId":"publish"}"#).unwrap();
        assert_eq!(choice.validate_for(&decision), Ok(()));
        let other: AnswerMessageRequest = serde_json::from_str(r#"{"choiceId":"other"}"#).unwrap();
        assert_eq!(
            other.validate_for(&decision),
            Err(InboxValidationError::UnsupportedChoice)
        );
        let text: AnswerMessageRequest =
            serde_json::from_str(r#"{"text":"Send it to staging first"}"#).unwrap();
        assert_eq!(text.validate_for(&decision), Ok(()));
        let blank: AnswerMessageRequest = serde_json::from_str(r#"{"text":"  "}"#).unwrap();
        assert_eq!(
            blank.validate_for(&decision),
            Err(InboxValidationError::EmptyAnswer)
        );
        for raw in [r#"{}"#, r#"{"choiceId":"publish","text":"x"}"#] {
            let invalid: AnswerMessageRequest = serde_json::from_str(raw).unwrap();
            assert_eq!(
                invalid.validate_for(&decision),
                Err(InboxValidationError::AnswerShape),
                "{raw}"
            );
        }
        assert!(serde_json::from_str::<AnswerMessageRequest>(r#"{"other":"x"}"#).is_err());
    }

    #[test]
    fn cursors_round_trip_only_for_issued_shapes() {
        let cursor = InboxCursor {
            created_at_ms: 1_764_070_000_000,
            id: generate_message_id(),
        };
        assert_eq!(InboxCursor::decode(&cursor.encode()), Some(cursor.clone()));
        assert_eq!(InboxCursor::decode("nope"), None);
        assert_eq!(InboxCursor::decode("1:task_1"), None);
        assert_eq!(
            InboxCursor::decode(&format!("01:{}", cursor.id)),
            None,
            "padded millis are not an issued cursor"
        );
        assert_eq!(
            InboxCursor::decode(&format!("+{}:{}", cursor.created_at_ms, cursor.id)),
            None
        );
        let negative = InboxCursor {
            created_at_ms: -1,
            id: cursor.id.clone(),
        };
        assert_eq!(InboxCursor::decode(&negative.encode()), Some(negative));
        let summary = InboxSummaryCursor {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        };
        assert_eq!(InboxSummaryCursor::decode(&summary.encode()), Some(summary));
        assert_eq!(InboxSummaryCursor::decode("not-a-task"), None);
    }

    #[test]
    fn a_decision_message_round_trips_camel_case() {
        let append_result = TaskControlReply {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            request_id: inbox_answer_request_id(&generate_message_id()),
            operation: ControlOperation::Append,
            outcome: ControlOutcome::Accepted,
            reason: None,
            round_number: Some(2),
            starts_round: false,
        };
        let message = InboxMessage {
            id: generate_message_id(),
            sender_worker_id: WorkerId::new("0000000000000000").unwrap(),
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            markdown: "Which build?".into(),
            created_at_ms: 1,
            read_at_ms: None,
            decision: Some(InboxDecision {
                choices: vec![InboxChoice {
                    id: "publish".into(),
                    label: "Publish now".into(),
                }],
            }),
            answer: Some(InboxAnswer {
                choice_id: Some("publish".into()),
                text: None,
                answered_by: InboxResponder::Worker {
                    worker_id: WorkerId::new("0000000000000001").unwrap(),
                },
                answered_at_ms: 2,
                append_result,
            }),
            withdrawn_at_ms: None,
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["senderWorkerId"], "0000000000000000");
        assert_eq!(value["taskId"], "ABCDEFGHJKMNPQRS");
        assert!(value.get("readAtMs").is_some());
        assert_eq!(value["decision"]["choices"][0]["id"], "publish");
        assert_eq!(value["answer"]["answeredBy"]["kind"], "worker");
        assert_eq!(
            value["answer"]["answeredBy"]["workerId"],
            "0000000000000001"
        );
        assert_eq!(value["answer"]["appendResult"]["outcome"], "accepted");
        assert!(value.get("withdrawnAtMs").is_none());
        assert_eq!(
            serde_json::from_value::<InboxMessage>(value).unwrap(),
            message
        );
    }

    #[test]
    fn a_notice_omits_decision_lifecycle_fields_and_an_admin_responder_is_tagged() {
        let message = InboxMessage {
            id: generate_message_id(),
            sender_worker_id: WorkerId::new("0000000000000000").unwrap(),
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            markdown: "note".into(),
            created_at_ms: 1,
            read_at_ms: None,
            decision: None,
            answer: None,
            withdrawn_at_ms: None,
        };
        let value = serde_json::to_value(&message).unwrap();
        assert!(value.get("decision").is_none());
        assert!(value.get("answer").is_none());
        assert!(value.get("withdrawnAtMs").is_none());
        assert_eq!(
            serde_json::to_value(InboxResponder::Admin).unwrap(),
            serde_json::json!({"kind": "admin"})
        );
    }
}
