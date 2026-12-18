//! Space Chat DTOs, unified message metadata, and deterministic `@mention` parsing
//! (`collaboration.md#space-chat-and-unified-messages`).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inbox::{InboxAnswer, InboxDecision, InboxValidationError, MAX_INBOX_MARKDOWN_BYTES};
use crate::task::is_task_handle;

/// Maximum explicit mention targets routed by one Space Chat message.
pub const MAX_SPACE_MESSAGE_MENTIONS: usize = 5;
/// Default page size of `GET /v1/spaces/{spaceId}/messages`.
pub const DEFAULT_SPACE_MESSAGE_LIMIT: usize = 20;
/// Maximum page size of `GET /v1/spaces/{spaceId}/messages`.
pub const MAX_SPACE_MESSAGE_LIMIT: usize = 50;
/// Sliding window of the lightweight task-to-task anti-ping-pong mention guard.
pub const CHAT_MENTION_WINDOW_MS: i64 = 10_000;
/// Maximum delivered task-to-task mentions per unordered Task pair in one window.
pub const MAX_CHAT_MENTIONS_PER_PAIR_WINDOW: usize = 5;

/// Verified origin of a unified message row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageSenderKind {
    Task,
    Owner,
    Admin,
}

wire_tokens! {
    MessageSenderKind {
        Task => "task",
        Owner => "owner",
        Admin => "admin",
    }
}

/// Visibility filter of a unified message row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageVisibility {
    Space,
    InboxOnly,
}

wire_tokens! {
    MessageVisibility {
        Space => "space",
        InboxOnly => "inbox_only",
    }
}

/// Per-mention routing outcome recorded on the unified message row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageDeliveryOutcome {
    Appended,
    SkippedFinished,
    Inbox,
    RateLimited,
    Rejected,
}

wire_tokens! {
    MessageDeliveryOutcome {
        Appended => "appended",
        SkippedFinished => "skipped_finished",
        Inbox => "inbox",
        RateLimited => "rate_limited",
        Rejected => "rejected",
    }
}

/// One per-mention delivery receipt persisted in `deliveries_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageDelivery {
    pub target: String,
    pub outcome: MessageDeliveryOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

/// One unified Space Chat message record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceMessage {
    pub id: String,
    pub space_id: SpaceId,
    pub sender_kind: MessageSenderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_worker_id: Option<WorkerId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    pub markdown: String,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<InboxDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<InboxAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn_at_ms: Option<i64>,
    pub mentions: Vec<String>,
    pub deliveries: Vec<MessageDelivery>,
    pub in_inbox: bool,
    pub visibility: MessageVisibility,
}

/// `POST /v1/spaces/{spaceId}/messages` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSpaceMessageRequest {
    pub markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<InboxDecision>,
}

impl CreateSpaceMessageRequest {
    /// Validate the content, optional decision payload, and mention grammar/bounds.
    pub fn validate(&self) -> Result<(), SpaceMessageValidationError> {
        validate_markdown(&self.markdown)?;
        if let Some(decision) = &self.decision {
            decision.validate()?;
        }
        parse_mentions(&self.markdown)?;
        Ok(())
    }

    /// Parsed, deduplicated mention targets in first-appearance order.
    pub fn mentions(&self) -> Result<Vec<MentionTarget>, SpaceMessageValidationError> {
        parse_mentions(&self.markdown)
    }
}

/// One syntactically recognized explicit mention.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MentionTarget {
    Owner,
    Admin,
    Task(TaskId),
    Handle(String),
}

impl MentionTarget {
    /// Canonical storage and receipt target token.
    pub fn target(&self) -> String {
        match self {
            Self::Owner => "owner".to_owned(),
            Self::Admin => "admin".to_owned(),
            Self::Task(id) => format!("task:{id}"),
            Self::Handle(handle) => handle.clone(),
        }
    }
}

/// `GET /v1/spaces/{spaceId}/messages` response: newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceMessagePage {
    pub messages: Vec<SpaceMessage>,
    /// Opaque continuation; `null` on the last page.
    pub next_cursor: Option<String>,
}

/// Opaque `before` continuation of `GET /v1/spaces/{spaceId}/messages`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpaceMessageCursor {
    pub created_at_ms: i64,
    pub id: String,
}

impl SpaceMessageCursor {
    /// Opaque wire form.
    pub fn encode(&self) -> String {
        format!("{}:{}", self.created_at_ms, self.id)
    }

    /// Decode a cursor previously produced by [`SpaceMessageCursor::encode`].
    pub fn decode(raw: &str) -> Option<Self> {
        let (created, id) = raw.split_once(':')?;
        if !crate::inbox::is_message_id(id) {
            return None;
        }
        Some(Self {
            created_at_ms: created.parse::<i64>().ok()?,
            id: id.to_owned(),
        })
    }
}

/// Rejection reasons for an invalid Space Chat message request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpaceMessageValidationError {
    #[error("markdown must not be blank")]
    EmptyMarkdown,
    #[error("content exceeds the 64 KiB UTF-8 limit")]
    MarkdownTooLong,
    #[error("@all broadcast mentions are not supported")]
    BroadcastNotAllowed,
    #[error("a task mention requires a canonical 16-character task ID")]
    InvalidTaskMention,
    #[error("a message may mention at most {MAX_SPACE_MESSAGE_MENTIONS} targets")]
    TooManyMentions,
    #[error(transparent)]
    Inbox(#[from] InboxValidationError),
}

fn validate_markdown(markdown: &str) -> Result<(), SpaceMessageValidationError> {
    if markdown.trim().is_empty() {
        return Err(SpaceMessageValidationError::EmptyMarkdown);
    }
    if markdown.len() > MAX_INBOX_MARKDOWN_BYTES {
        return Err(SpaceMessageValidationError::MarkdownTooLong);
    }
    Ok(())
}

/// Parse the supported explicit mention tokens out of Markdown.
///
/// Only `@task:<id>`, `@<non-reserved-handle>`, `@owner`, `@admin`, and the rejected
/// `@all` are recognized. A mention starts at a token boundary so ordinary email addresses
/// are ignored; repeated identical targets are deduplicated and at most
/// [`MAX_SPACE_MESSAGE_MENTIONS`] unique targets are accepted.
pub fn parse_mentions(markdown: &str) -> Result<Vec<MentionTarget>, SpaceMessageValidationError> {
    let bytes = markdown.as_bytes();
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'@' {
            index += 1;
            continue;
        }
        let boundary = index == 0
            || !(bytes[index - 1].is_ascii_alphanumeric()
                || matches!(bytes[index - 1], b'_' | b'-' | b'.'));
        if !boundary {
            index += 1;
            continue;
        }
        let start = index + 1;
        let mut end = start;
        while end < bytes.len()
            && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'-' | b'_' | b':'))
        {
            end += 1;
        }
        if end == start {
            index += 1;
            continue;
        }
        // Probe an `@handle` immediately followed by a dotted domain-like suffix as
        // ordinary text rather than a mention.
        if bytes.get(end) == Some(&b'.')
            && bytes.get(end + 1).is_some_and(u8::is_ascii_alphanumeric)
        {
            index = end;
            continue;
        }
        let raw = &markdown[start..end];
        let raw = if raw == "task:" {
            raw
        } else {
            raw.trim_end_matches(':')
        };
        let target = match raw {
            "all" => return Err(SpaceMessageValidationError::BroadcastNotAllowed),
            "owner" => MentionTarget::Owner,
            "admin" => MentionTarget::Admin,
            _ => {
                if let Some(rest) = raw.strip_prefix("task:") {
                    MentionTarget::Task(
                        TaskId::new(rest)
                            .map_err(|_| SpaceMessageValidationError::InvalidTaskMention)?,
                    )
                } else if is_task_handle(raw) {
                    MentionTarget::Handle(raw.to_owned())
                } else {
                    index = end;
                    continue;
                }
            }
        };
        let key = target.target();
        if seen.insert(key) {
            found.push(target);
        }
        index = end;
    }
    if found.len() > MAX_SPACE_MESSAGE_MENTIONS {
        return Err(SpaceMessageValidationError::TooManyMentions);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_supported_targeted_mentions() {
        let task = "ABCDEFGHJKMNPQRS";
        let mentions = parse_mentions(&format!(
            "handoff @task:{task} e-mail a@b.com @owner, @admin and @review-a."
        ))
        .unwrap();
        assert_eq!(
            mentions,
            vec![
                MentionTarget::Task(TaskId::new(task).unwrap()),
                MentionTarget::Owner,
                MentionTarget::Admin,
                MentionTarget::Handle("review-a".into()),
            ]
        );
    }

    #[test]
    fn colon_punctuation_after_a_mention_still_routes_or_rejects_it() {
        let task = "ABCDEFGHJKMNPQRS";
        let mentions = parse_mentions(&format!(
            "@owner: blocked on credentials @admin: please approve @review-a: please review @task:{task}: please rebase"
        ))
        .unwrap();
        assert_eq!(
            mentions,
            vec![
                MentionTarget::Owner,
                MentionTarget::Admin,
                MentionTarget::Handle("review-a".into()),
                MentionTarget::Task(TaskId::new(task).unwrap()),
            ]
        );
        assert_eq!(
            parse_mentions("@all: status update"),
            Err(SpaceMessageValidationError::BroadcastNotAllowed)
        );
        assert_eq!(
            parse_mentions("@task:"),
            Err(SpaceMessageValidationError::InvalidTaskMention)
        );
    }

    #[test]
    fn rejects_broadcast_oversize_and_invalid_task_mentions() {
        assert_eq!(
            parse_mentions("hello @all"),
            Err(SpaceMessageValidationError::BroadcastNotAllowed)
        );
        assert_eq!(
            parse_mentions("hello @task:short"),
            Err(SpaceMessageValidationError::InvalidTaskMention)
        );
        let too_many = "one @owner @admin @a @b @c @d";
        assert_eq!(
            parse_mentions(too_many),
            Err(SpaceMessageValidationError::TooManyMentions)
        );
    }

    #[test]
    fn deduplicates_repeated_targets_and_ignores_email() {
        let mentions = parse_mentions("a@review-a.com @owner @owner").unwrap();
        assert_eq!(mentions, vec![MentionTarget::Owner]);
        let mentions = parse_mentions("@review-a @review-a").unwrap();
        assert_eq!(mentions, vec![MentionTarget::Handle("review-a".into())]);
    }

    #[test]
    fn request_round_trips_camel_case_and_rejects_unknown_fields() {
        let request: CreateSpaceMessageRequest =
            serde_json::from_str(r#"{"markdown":"hi @owner","fromTaskId":"ABCDEFGHJKMNPQRS"}"#)
                .unwrap();
        assert_eq!(request.validate(), Ok(()));
        assert_eq!(request.mentions().unwrap(), vec![MentionTarget::Owner]);
        assert!(serde_json::from_str::<CreateSpaceMessageRequest>(
            r#"{"markdown":"hi","fromTaskId":"ABCDEFGHJKMNPQRS","senderKind":"admin"}"#
        )
        .is_err());
    }

    #[test]
    fn cursors_round_trip_only_for_message_ids() {
        let cursor = SpaceMessageCursor {
            created_at_ms: 123,
            id: crate::inbox::generate_message_id(),
        };
        assert_eq!(SpaceMessageCursor::decode(&cursor.encode()), Some(cursor));
        assert_eq!(SpaceMessageCursor::decode("123:task_1"), None);
    }
}
