//! The shared operator Inbox (`hub-api.md#operator-inbox`, `authorization.md#inbox-authority`).
//!
//! The originating Task is the sender and the authenticated Worker is immutable attribution.
//! A message gives no Task access; only the Admin principal manages the shared read marker.

use serde::{Deserialize, Serialize};

use crate::id::{TaskId, WorkerId};

/// Maximum content size of one immutable message, in UTF-8 bytes.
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
    pub task_id: TaskId,
    pub markdown: String,
    pub created_at_ms: i64,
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

/// `POST /v1/inbox` request. The originating Task is required and must be one the
/// authenticated sending Worker claimed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateMessageRequest {
    pub markdown: String,
    pub task_id: TaskId,
}

impl CreateMessageRequest {
    /// Validate the content bound and canonical Task reference.
    pub fn validate(&self) -> Result<(), InboxValidationError> {
        validate_markdown(&self.markdown, InboxValidationError::EmptyMarkdown)?;
        if !self.task_id.is_canonical() {
            return Err(InboxValidationError::InvalidTaskId);
        }
        Ok(())
    }
}

/// Externally tagged so a PATCH carries exactly one non-null read-marker operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateMessageRequest {
    Read(bool),
}

impl UpdateMessageRequest {
    pub fn validate(&self) -> Result<(), InboxValidationError> {
        match self {
            Self::Read(_) => Ok(()),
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
/// The Hub validates its shape and applies the caller’s visibility on every page.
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
        let unread: UpdateMessageRequest = serde_json::from_str(r#"{"read":false}"#).unwrap();
        assert_eq!(unread.validate(), Ok(()));
        assert_eq!(serde_json::to_string(&unread).unwrap(), r#"{"read":false}"#);
        for raw in [
            r#"{"markdown":"new"}"#,
            r#"{"append":"more"}"#,
            r#"{"read":true,"append":null}"#,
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
            task_id: TaskId::new("ABCDEFGHJKMNPQRS"),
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
            task_id: TaskId::new("ABCDEFGHJKMNPQRS"),
            markdown: "note".into(),
            created_at_ms: 1,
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
