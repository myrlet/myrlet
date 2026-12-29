//! Space Chat DTOs, unified message metadata, and deterministic `@mention` parsing
//! (`collaboration.md#space-chat-and-unified-messages`).

mod markdown;

pub use markdown::parse_mentions;

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inbox::{InboxAnswer, InboxDecision, InboxValidationError, MAX_INBOX_MARKDOWN_BYTES};
use crate::role::RoleName;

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
    /// Global Owner attention signal from a standalone Owner/Admin `@owner`/`@admin` post.
    Attention,
    RateLimited,
    Rejected,
}

wire_tokens! {
    MessageDeliveryOutcome {
        Appended => "appended",
        SkippedFinished => "skipped_finished",
        Inbox => "inbox",
        Attention => "attention",
        RateLimited => "rate_limited",
        Rejected => "rejected",
    }
}

/// One per-mention delivery receipt persisted in `deliveries_json`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageDelivery {
    pub target: String,
    pub outcome: MessageDeliveryOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl fmt::Debug for MessageDelivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MessageDelivery")
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

/// One unified Space Chat message record.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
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

impl fmt::Debug for SpaceMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpaceMessage")
            .field("sender_kind", &self.sender_kind)
            .field("markdown_bytes", &self.markdown.len())
            .field("delivery_count", &self.deliveries.len())
            .finish_non_exhaustive()
    }
}

/// `POST /v1/spaces/{spaceId}/messages` request.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSpaceMessageRequest {
    pub markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<InboxDecision>,
}

impl fmt::Debug for CreateSpaceMessageRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateSpaceMessageRequest")
            .field("markdown_bytes", &self.markdown.len())
            .field("has_decision", &self.decision.is_some())
            .finish_non_exhaustive()
    }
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
    Role(RoleName),
}

impl MentionTarget {
    /// Canonical storage and receipt target token.
    pub fn target(&self) -> String {
        match self {
            Self::Owner => "owner".to_owned(),
            Self::Admin => "admin".to_owned(),
            Self::Task(id) => format!("task:{id}"),
            Self::Handle(handle) => handle.clone(),
            Self::Role(role) => format!("role:{role}"),
        }
    }
}

/// `GET /v1/spaces/{spaceId}/messages` response: newest first.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceMessagePage {
    pub messages: Vec<SpaceMessage>,
    /// Opaque continuation; `null` on the last page.
    pub next_cursor: Option<String>,
}

impl fmt::Debug for SpaceMessagePage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpaceMessagePage")
            .field("message_count", &self.messages.len())
            .field("has_next_cursor", &self.next_cursor.is_some())
            .finish_non_exhaustive()
    }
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
    #[error("a role mention requires a valid Role name")]
    InvalidRoleMention,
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

#[cfg(test)]
mod tests;
