//! The shared operator Inbox (`hub-api.md#operator-inbox`, `authorization.md#inbox-authority`).
//!
//! A message has no Task authority and gives no access to its referenced Task. The
//! authenticated sender is the only Worker that may change its content, and only the Admin
//! principal manages the one shared read marker.

use serde::{Deserialize, Serialize};

use crate::id::{TaskId, WorkerId};

/// Maximum content size of one message after any edit or append, in UTF-8 bytes.
pub const MAX_INBOX_MARKDOWN_BYTES: usize = 64 * 1024;
/// Default page size of `GET /v1/inbox`.
pub const DEFAULT_INBOX_LIMIT: usize = 20;
/// Maximum page size of `GET /v1/inbox`.
pub const MAX_INBOX_LIMIT: usize = 50;

/// One Inbox message. `readAtMs` is the single shared marker managed by Admin only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxMessage {
    pub id: String,
    pub sender_worker_id: WorkerId,
    pub task_id: Option<TaskId>,
    pub markdown: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub read_at_ms: Option<i64>,
}

/// `GET /v1/inbox` response: one page in descending `(createdAtMs, id)` order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxPage {
    pub messages: Vec<InboxMessage>,
    /// Opaque continuation; `null` on the last page.
    pub next_cursor: Option<String>,
}

/// `POST /v1/inbox` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateMessageRequest {
    pub markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
}

impl CreateMessageRequest {
    /// Validate the content bound and canonical Task reference.
    pub fn validate(&self) -> Result<(), InboxValidationError> {
        validate_markdown(&self.markdown, InboxValidationError::EmptyMarkdown)?;
        if self
            .task_id
            .as_ref()
            .is_some_and(|task_id| !task_id.is_canonical())
        {
            return Err(InboxValidationError::InvalidTaskId);
        }
        Ok(())
    }
}

/// `PATCH /v1/inbox/{id}` request: exactly one of replace, append, or read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateMessageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<bool>,
}

impl UpdateMessageRequest {
    /// Validate that exactly one member is present and content is nonblank and bounded.
    pub fn validate(&self) -> Result<(), InboxValidationError> {
        let present = [
            self.markdown.is_some(),
            self.append.is_some(),
            self.read.is_some(),
        ];
        if present.iter().filter(|present| **present).count() != 1 {
            return Err(InboxValidationError::ExactlyOneField);
        }
        if let Some(markdown) = &self.markdown {
            validate_markdown(markdown, InboxValidationError::EmptyMarkdown)?;
        }
        if let Some(append) = &self.append {
            validate_markdown(append, InboxValidationError::EmptyAppend)?;
        }
        Ok(())
    }

    /// Whether this update replaces or appends content rather than managing the marker.
    pub fn is_content_change(&self) -> bool {
        self.markdown.is_some() || self.append.is_some()
    }
}

/// Rejection reasons for an invalid Inbox request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InboxValidationError {
    #[error("markdown must not be blank")]
    EmptyMarkdown,
    #[error("content exceeds the 64 KiB UTF-8 limit")]
    MarkdownTooLong,
    #[error("append must not be blank")]
    EmptyAppend,
    #[error("a message update must set exactly one of markdown, append, or read")]
    ExactlyOneField,
    #[error("taskId is not a canonical task identifier")]
    InvalidTaskId,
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
/// Clients never parse it; the Hub rejects anything it did not issue.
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
        Some(Self {
            created_at_ms: created.parse::<i64>().ok()?,
            id: id.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn update_accepts_exactly_one_member() {
        let replace: UpdateMessageRequest = serde_json::from_str(r#"{"markdown":"new"}"#).unwrap();
        assert_eq!(replace.validate(), Ok(()));
        assert!(replace.is_content_change());
        let append: UpdateMessageRequest = serde_json::from_str(r#"{"append":"more"}"#).unwrap();
        assert_eq!(append.validate(), Ok(()));
        let read: UpdateMessageRequest = serde_json::from_str(r#"{"read":true}"#).unwrap();
        assert_eq!(read.validate(), Ok(()));
        assert!(!read.is_content_change());
        assert_eq!(
            UpdateMessageRequest::default().validate(),
            Err(InboxValidationError::ExactlyOneField)
        );
        let both: UpdateMessageRequest =
            serde_json::from_str(r#"{"markdown":"a","read":false}"#).unwrap();
        assert_eq!(both.validate(), Err(InboxValidationError::ExactlyOneField));
        assert!(serde_json::from_str::<UpdateMessageRequest>(r#"{"sender":"x"}"#).is_err());
    }

    #[test]
    fn content_bounds_name_the_blank_and_oversized_cases() {
        let blank: CreateMessageRequest = serde_json::from_str(r#"{"markdown":"  "}"#).unwrap();
        assert_eq!(blank.validate(), Err(InboxValidationError::EmptyMarkdown));
        let oversized = "x".repeat(MAX_INBOX_MARKDOWN_BYTES + 1);
        let request = CreateMessageRequest {
            markdown: oversized,
            task_id: None,
        };
        assert_eq!(
            request.validate(),
            Err(InboxValidationError::MarkdownTooLong)
        );
    }

    #[test]
    fn cursors_round_trip_only_for_issued_shapes() {
        let cursor = InboxCursor {
            created_at_ms: 1_764_070_000_000,
            id: generate_message_id(),
        };
        assert_eq!(InboxCursor::decode(&cursor.encode()), Some(cursor));
        assert_eq!(InboxCursor::decode("nope"), None);
        assert_eq!(InboxCursor::decode("1:task_1"), None);
    }

    #[test]
    fn a_message_round_trips_camel_case() {
        let message = InboxMessage {
            id: generate_message_id(),
            sender_worker_id: WorkerId::new("0000000000000000"),
            task_id: Some(TaskId::new("ABCDEFGHJKMNPQRS")),
            markdown: "note".into(),
            created_at_ms: 1,
            updated_at_ms: 2,
            read_at_ms: None,
        };
        let value = serde_json::to_value(&message).unwrap();
        assert_eq!(value["senderWorkerId"], "0000000000000000");
        assert_eq!(value["taskId"], "ABCDEFGHJKMNPQRS");
        assert!(value.get("readAtMs").is_some());
        assert_eq!(
            serde_json::from_value::<InboxMessage>(value).unwrap(),
            message
        );
    }
}
