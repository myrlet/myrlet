//! Space Chat DTOs, unified message metadata, and deterministic `@mention` parsing
//! (`collaboration.md#space-chat-and-unified-messages`).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inbox::{InboxAnswer, InboxDecision, InboxValidationError, MAX_INBOX_MARKDOWN_BYTES};
use crate::role::RoleName;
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

/// Strip CommonMark blockquote container prefixes (`>` with an optional following space).
fn strip_blockquote_prefixes(mut line: &[u8]) -> &[u8] {
    loop {
        let mut cursor = 0;
        let mut spaces = 0;
        while cursor < line.len() && line[cursor] == b' ' && spaces < 3 {
            cursor += 1;
            spaces += 1;
        }
        if cursor < line.len() && line[cursor] == b'>' {
            let mut next = cursor + 1;
            if next < line.len() && matches!(line[next], b' ' | b'\t') {
                next += 1;
            }
            line = &line[next..];
            continue;
        }
        return line;
    }
}

/// Opening fence on one line after stripping blockquote and list-container prefixes.
fn fence_open_on_line(line: &[u8]) -> Option<(u8, usize)> {
    let line = strip_blockquote_prefixes(line);
    let mut cursor = 0;
    while cursor < line.len() && line[cursor] == b' ' && cursor < 4 {
        cursor += 1;
    }
    if cursor > 3 {
        return None;
    }
    // A fence may open as the first block of a bullet or ordered list item.
    let mut after_container = cursor;
    if cursor < line.len()
        && matches!(line[cursor], b'-' | b'+' | b'*')
        && line
            .get(cursor + 1)
            .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
    {
        after_container = cursor + 2;
    } else {
        let mut digits = cursor;
        while digits < line.len() && line[digits].is_ascii_digit() && digits - cursor < 9 {
            digits += 1;
        }
        if digits > cursor
            && digits < line.len()
            && matches!(line[digits], b'.' | b')')
            && line
                .get(digits + 1)
                .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
        {
            after_container = digits + 2;
        }
    }
    let mut fence_start = after_container;
    while fence_start < line.len() && line[fence_start] == b' ' && fence_start - after_container < 4
    {
        fence_start += 1;
    }
    let fence = *line.get(fence_start)?;
    if fence != b'`' && fence != b'~' {
        return None;
    }
    let mut fence_len = 0;
    while fence_start + fence_len < line.len() && line[fence_start + fence_len] == fence {
        fence_len += 1;
    }
    if fence_len < 3 {
        return None;
    }
    let info = &line[fence_start + fence_len..];
    let info = info.strip_suffix(b"\r").unwrap_or(info);
    if fence == b'`' && info.contains(&b'`') {
        return None;
    }
    Some((fence, fence_len))
}

/// Whether one line closes the open fence, allowing blockquote/list container indentation.
fn fence_close_on_line(line: &[u8], fence: u8, min_len: usize) -> bool {
    let line = strip_blockquote_prefixes(line);
    let mut cursor = 0;
    while cursor < line.len() && matches!(line[cursor], b' ' | b'\t') {
        cursor += 1;
    }
    let mut closing_len = 0;
    while cursor + closing_len < line.len() && line[cursor + closing_len] == fence {
        closing_len += 1;
    }
    if closing_len < min_len {
        return false;
    }
    let rest = &line[cursor + closing_len..];
    let rest = rest.strip_suffix(b"\r").unwrap_or(rest);
    rest.iter().all(|&byte| matches!(byte, b' ' | b'\t'))
}

/// Mark every byte inside a fenced code block, including blockquote- and list-nested fences.
fn fenced_code_mask(bytes: &[u8]) -> Vec<bool> {
    let mut ignored = vec![false; bytes.len()];
    let mut line_start = 0;
    let mut fence: Option<(u8, usize)> = None;
    while line_start < bytes.len() {
        let line_end = bytes[line_start..]
            .iter()
            .position(|&byte| byte == b'\n')
            .map(|offset| line_start + offset)
            .unwrap_or(bytes.len());
        let include_newline = (line_end + usize::from(line_end < bytes.len())).min(bytes.len());
        let line = &bytes[line_start..line_end];
        if let Some((opened, opened_len)) = fence {
            for slot in &mut ignored[line_start..include_newline] {
                *slot = true;
            }
            if fence_close_on_line(line, opened, opened_len) {
                fence = None;
            }
        } else if let Some((opened, opened_len)) = fence_open_on_line(line) {
            for slot in &mut ignored[line_start..include_newline] {
                *slot = true;
            }
            fence = Some((opened, opened_len));
        }
        line_start = include_newline;
    }
    ignored
}

/// Return the index just past an inline code span starting with the backtick run at `start`.
fn inline_code_span_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut opening_len = 0;
    while start + opening_len < bytes.len() && bytes[start + opening_len] == b'`' {
        opening_len += 1;
    }
    let mut cursor = start + opening_len;
    while cursor < bytes.len() {
        if bytes[cursor] != b'`' {
            cursor += 1;
            continue;
        }
        let mut run = 0;
        while cursor + run < bytes.len() && bytes[cursor + run] == b'`' {
            run += 1;
        }
        if run == opening_len {
            return Some(cursor + run);
        }
        cursor += run;
    }
    None
}

/// Return the index just past a Markdown inline link destination starting at `open_paren`.
fn link_destination_end(bytes: &[u8], open_paren: usize) -> Option<usize> {
    let mut cursor = open_paren;
    let mut depth = 0usize;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'\\' => cursor = (cursor + 2).min(bytes.len()),
            b'(' => {
                depth += 1;
                cursor += 1;
            }
            b')' => {
                depth = depth.checked_sub(1)?;
                cursor += 1;
                if depth == 0 {
                    return Some(cursor);
                }
            }
            b'\n' => return None,
            _ => cursor += 1,
        }
    }
    None
}

/// Return the index just past an autolink `<https://...>` or `<mailto:...>` target.
fn autolink_end(bytes: &[u8], open_angle: usize) -> Option<usize> {
    let rest = &bytes[open_angle + 1..];
    let offset = rest
        .iter()
        .position(|&byte| byte == b'>' || byte == b'\n')?;
    if rest[offset] != b'>' {
        return None;
    }
    let inner = &rest[..offset];
    if inner.is_empty()
        || inner
            .iter()
            .any(|byte| byte.is_ascii_whitespace() || *byte == b'<')
    {
        return None;
    }
    if inner.contains(&b':') || inner.contains(&b'@') {
        Some(open_angle + 1 + offset + 1)
    } else {
        None
    }
}

/// Return the index just past a bare http(s)/mailto URL so its destination is not prose.
fn bare_url_end(bytes: &[u8], start: usize) -> Option<usize> {
    let rest = &bytes[start..];
    let matches_scheme = rest.starts_with(b"https://")
        || rest.starts_with(b"http://")
        || rest.starts_with(b"mailto:");
    if !matches_scheme {
        return None;
    }
    let mut cursor = start;
    while cursor < bytes.len()
        && !bytes[cursor].is_ascii_whitespace()
        && !matches!(bytes[cursor], b'<' | b'>' | b'"' | b'\'')
    {
        cursor += 1;
    }
    Some(cursor)
}

/// Parse the supported explicit mention tokens out of Markdown.
///
/// Only `@task:<id>`, `@role:<name>`, `@<non-reserved-handle>`, `@owner`, `@admin`, and the
/// rejected `@all` are recognized outside fenced code blocks (including blockquote/list
/// containers), inline backtick spans, escaped tokens, link destinations, autolinks, and bare
/// URLs. A mention starts at a token boundary so ordinary email addresses are ignored;
/// repeated identical targets are deduplicated and at most [`MAX_SPACE_MESSAGE_MENTIONS`]
/// unique targets are accepted.
pub fn parse_mentions(markdown: &str) -> Result<Vec<MentionTarget>, SpaceMessageValidationError> {
    let bytes = markdown.as_bytes();
    let ignored = fenced_code_mask(bytes);
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut index = 0;
    while index < bytes.len() {
        if ignored[index] {
            index += 1;
            continue;
        }
        if bytes[index] == b'\\' {
            if bytes.get(index + 1).is_some_and(u8::is_ascii_punctuation) {
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if bytes[index] == b'`' {
            let mut run_end = index;
            while run_end < bytes.len() && bytes[run_end] == b'`' {
                run_end += 1;
            }
            if let Some(after_span) = inline_code_span_end(bytes, index) {
                index = after_span;
            } else {
                index = run_end;
            }
            continue;
        }
        if bytes[index] == b'<' {
            if let Some(after_autolink) = autolink_end(bytes, index) {
                index = after_autolink;
                continue;
            }
        }
        if bytes[index] == b']' && bytes.get(index + 1) == Some(&b'(') {
            if let Some(after_destination) = link_destination_end(bytes, index + 1) {
                index = after_destination;
                continue;
            }
        }
        if let Some(after_url) = bare_url_end(bytes, index) {
            index = after_url;
            continue;
        }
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
        if bytes[start..].starts_with(b"role:") {
            let name_start = start + "role:".len();
            let mut name_end = name_start;
            while name_end < bytes.len()
                && (bytes[name_end].is_ascii_alphanumeric()
                    || matches!(bytes[name_end], b'.' | b'_' | b'-'))
            {
                name_end += 1;
            }
            while name_end > name_start && bytes[name_end - 1] == b'.' {
                name_end -= 1;
            }
            let role = RoleName::new(&markdown[name_start..name_end])
                .map_err(|_| SpaceMessageValidationError::InvalidRoleMention)?;
            let target = MentionTarget::Role(role);
            let key = target.target();
            if seen.insert(key) {
                found.push(target);
            }
            index = name_end;
            continue;
        }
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
    fn ignores_mentions_inside_fenced_code_blocks_and_inline_code_spans() {
        let task = "ABCDEFGHJKMNPQRS";
        let markdown = format!(
            "`@all` and ``@owner`` and ```@admin``` stay literal.\n\
```rust\n@task:{task}\n@role:reviewer\n```\n\
~~~\n@all\n~~~\n\
   ```\n@admin\n   ```\n\
Real: @review-a and @role:reviewer."
        );
        let mentions = parse_mentions(&markdown).unwrap();
        assert_eq!(
            mentions,
            vec![
                MentionTarget::Handle("review-a".into()),
                MentionTarget::Role(RoleName::new("reviewer").unwrap()),
            ]
        );

        // An unclosed fence hides the rest of the document; an unmatched backtick is literal.
        assert_eq!(parse_mentions("```\n@owner @all").unwrap(), vec![]);
        assert_eq!(
            parse_mentions("` unmatched @owner").unwrap(),
            vec![MentionTarget::Owner]
        );
        assert_eq!(
            parse_mentions("`` unmatched ` @owner").unwrap(),
            vec![MentionTarget::Owner]
        );
        assert_eq!(
            parse_mentions("`code` then @role:pr-review-chatgpt.").unwrap(),
            vec![MentionTarget::Role(
                RoleName::new("pr-review-chatgpt").unwrap()
            )]
        );
    }

    #[test]
    fn parses_canonical_role_mentions_and_rejects_invalid_names() {
        let mentions = parse_mentions(
            "@role:pr-review-chatgpt @role:pr-review-chatgpt @role:team.review_1-2: ping",
        )
        .unwrap();
        assert_eq!(
            mentions,
            vec![
                MentionTarget::Role(RoleName::new("pr-review-chatgpt").unwrap()),
                MentionTarget::Role(RoleName::new("team.review_1-2").unwrap()),
            ]
        );
        assert_eq!(mentions[0].target(), "role:pr-review-chatgpt".to_owned());
        for invalid in [
            "@role:",
            "@role:Reviewer",
            "@role:pr-Reviewer",
            "@role:-bad",
            "@role:.bad",
        ] {
            assert_eq!(
                parse_mentions(invalid),
                Err(SpaceMessageValidationError::InvalidRoleMention),
                "{invalid}"
            );
        }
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

#[cfg(test)]
mod markdown_mention_tests {
    use super::*;

    #[test]
    fn ignores_blockquote_and_list_nested_fences() {
        let task = "ABCDEFGHJKMNPQRS";
        let markdown = format!(
            "> ```\n> @owner\n> ```\n\
             - ```\n  @task:{task}\n  ```\n\
             1. ```\n   @admin\n   ```\n\
             visible: @review-a"
        );
        assert_eq!(
            parse_mentions(&markdown).unwrap(),
            vec![MentionTarget::Handle("review-a".into())]
        );
    }

    #[test]
    fn ignores_link_destinations_autolinks_urls_and_escaped_mentions() {
        let mentions = parse_mentions(
            "[docs](https://example.test/@owner) <https://example.test/@admin> \
             https://example.test/@role:reviewer \\@owner real @review-a",
        )
        .unwrap();
        assert_eq!(mentions, vec![MentionTarget::Handle("review-a".into())]);
    }

    #[test]
    fn fenced_code_inside_a_link_label_is_still_code_but_label_text_is_prose() {
        let mentions =
            parse_mentions("[`@owner` and @admin](https://example.test/@owner)").unwrap();
        assert_eq!(mentions, vec![MentionTarget::Admin]);
    }
}
