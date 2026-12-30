//! Bounded newest-first Space Chat scan for recent Owner mentions.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::attention::mentions_owner_or_admin;
use crate::chat::{SpaceMessage, SpaceMessageCursor};
use crate::id::{is_space_id, SpaceId};

use super::{
    OwnerBriefOwnerMention, OWNER_BRIEF_MENTION_PAGE_LIMIT, OWNER_BRIEF_MENTION_RECORD_LIMIT,
    OWNER_BRIEF_RECENT_MENTION_BYTE_LIMIT, OWNER_BRIEF_RECENT_MENTION_LIMIT,
};

const CURSOR_PREFIX: &str = "obm1.";
const CURSOR_MAX_BYTES: usize = 1024;

/// Opaque continuation for bounded recent Owner mention scanning.
///
/// `before` resumes within `space_id` at that newest-first position. Without `before`, the
/// scan starts at the newest message in `space_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerBriefMentionCursor {
    pub space_id: SpaceId,
    pub before: core::option::Option<SpaceMessageCursor>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MentionCursorWire {
    space_id: String,
    before: Option<String>,
}

impl OwnerBriefMentionCursor {
    /// Opaque wire form.
    pub fn encode(&self) -> String {
        let wire = MentionCursorWire {
            space_id: self.space_id.as_str().to_owned(),
            before: self.before.as_ref().map(SpaceMessageCursor::encode),
        };
        let bytes = serde_json::to_vec(&wire).expect("owner brief mention cursor serializes");
        format!("{CURSOR_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes))
    }

    /// Decode a cursor previously produced by [`OwnerBriefMentionCursor::encode`].
    pub fn decode(raw: &str) -> Option<Self> {
        if raw.len() > CURSOR_MAX_BYTES {
            return None;
        }
        let encoded = raw.strip_prefix(CURSOR_PREFIX)?;
        let bytes = URL_SAFE_NO_PAD.decode(encoded).ok()?;
        let wire: MentionCursorWire = serde_json::from_slice(&bytes).ok()?;
        if !is_space_id(&wire.space_id) {
            return None;
        }
        let before = match wire.before.as_deref() {
            Some(raw) => Some(SpaceMessageCursor::decode(raw)?),
            None => None,
        };
        Some(Self {
            space_id: SpaceId::new(wire.space_id),
            before,
        })
    }
}

/// Progress of one bounded newest-first Space Chat page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerBriefMentionPageStep {
    /// This Space has another older page inside the budgets.
    Continue,
    /// This Space has no older page, though another Space may still remain.
    SpaceDone,
    /// A scan bound stopped before the remaining work; [`OwnerBriefMentionScan::finish`]
    /// exposes its continuation cursor.
    Truncated,
}

/// Bounded accumulator for recent `@owner`/`@admin` Space Chat mentions.
///
/// Peer chatter is discarded immediately as each page is consumed. A page, record, mention,
/// or approximate byte bound can stop the scan at an exact message boundary; the returned
/// cursor resumes before that message without skipping it.
#[derive(Debug, Default)]
pub struct OwnerBriefMentionScan {
    mentions: Vec<OwnerBriefOwnerMention>,
    mention_bytes: usize,
    inspected_bytes: usize,
    scanned_records: usize,
    pages_scanned: usize,
    truncated: bool,
    next_cursor: Option<String>,
}

impl OwnerBriefMentionScan {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether another page fits inside the per-page and per-record budgets.
    pub fn can_read_page(&self) -> bool {
        self.pages_scanned < OWNER_BRIEF_MENTION_PAGE_LIMIT
            && self.scanned_records < OWNER_BRIEF_MENTION_RECORD_LIMIT
    }

    /// Whether a retained-output or inspected-input budget is already exhausted.
    pub fn budget_exhausted(&self) -> bool {
        !self.can_read_page()
            || self.inspected_bytes >= OWNER_BRIEF_RECENT_MENTION_BYTE_LIMIT
            || self.mentions.len() >= OWNER_BRIEF_RECENT_MENTION_LIMIT
            || self.mention_bytes >= OWNER_BRIEF_RECENT_MENTION_BYTE_LIMIT
    }

    /// Stop before reading `space_id` at `before` and expose the continuation cursor.
    pub fn stop_with_cursor(&mut self, space_id: SpaceId, before: Option<SpaceMessageCursor>) {
        self.truncated = true;
        self.next_cursor = Some(OwnerBriefMentionCursor { space_id, before }.encode());
    }

    /// Consume one newest-first page and retain only Owner-attention mentions.
    pub fn ingest_page(
        &mut self,
        space_id: &SpaceId,
        requested_before: Option<&str>,
        messages: Vec<SpaceMessage>,
        page_next_cursor: Option<String>,
    ) -> OwnerBriefMentionPageStep {
        if !self.can_read_page() {
            self.stop_from_requested(space_id, requested_before, None);
            return OwnerBriefMentionPageStep::Truncated;
        }
        self.pages_scanned = self.pages_scanned.saturating_add(1);

        let mut last_processed: Option<SpaceMessageCursor> = None;
        let mut messages = messages.into_iter().peekable();
        while let Some(message) = messages.next() {
            if self.scanned_records >= OWNER_BRIEF_MENTION_RECORD_LIMIT {
                self.stop_from_requested(space_id, requested_before, last_processed.as_ref());
                return OwnerBriefMentionPageStep::Truncated;
            }
            let inspected_bytes = space_message_bytes(&message);
            if self.scanned_records > 0
                && self.inspected_bytes.saturating_add(inspected_bytes)
                    > OWNER_BRIEF_RECENT_MENTION_BYTE_LIMIT
            {
                self.stop_from_requested(space_id, requested_before, last_processed.as_ref());
                return OwnerBriefMentionPageStep::Truncated;
            }

            let matches_owner = mentions_owner_or_admin(&message);
            let output_bytes = owner_mention_bytes(&message);
            if matches_owner
                && (self.mentions.len() >= OWNER_BRIEF_RECENT_MENTION_LIMIT
                    || (!self.mentions.is_empty()
                        && self.mention_bytes.saturating_add(output_bytes)
                            > OWNER_BRIEF_RECENT_MENTION_BYTE_LIMIT))
            {
                self.stop_from_requested(space_id, requested_before, last_processed.as_ref());
                return OwnerBriefMentionPageStep::Truncated;
            }

            self.scanned_records = self.scanned_records.saturating_add(1);
            self.inspected_bytes = self.inspected_bytes.saturating_add(inspected_bytes);
            if matches_owner {
                self.mention_bytes = self.mention_bytes.saturating_add(output_bytes);
                self.mentions.push(OwnerBriefOwnerMention::from(&message));
                if self.mentions.len() >= OWNER_BRIEF_RECENT_MENTION_LIMIT
                    && messages.peek().is_some()
                {
                    let cursor = message_cursor(&message);
                    self.stop_with_cursor(space_id.clone(), Some(cursor));
                    return OwnerBriefMentionPageStep::Truncated;
                }
            }
            last_processed = Some(message_cursor(&message));
        }

        if page_next_cursor.is_some()
            && (self.budget_exhausted() || self.pages_scanned >= OWNER_BRIEF_MENTION_PAGE_LIMIT)
        {
            self.stop_from_requested(space_id, requested_before, last_processed.as_ref());
            return OwnerBriefMentionPageStep::Truncated;
        }
        let Some(next) = page_next_cursor else {
            return OwnerBriefMentionPageStep::SpaceDone;
        };
        if requested_before == Some(next.as_str()) {
            self.truncated = true;
            self.next_cursor = None;
            return OwnerBriefMentionPageStep::Truncated;
        }
        OwnerBriefMentionPageStep::Continue
    }

    /// Finish scanning and return pre-filtered mention input.
    pub fn finish(self) -> OwnerBriefMentionInput {
        OwnerBriefMentionInput {
            mentions: self.mentions,
            truncated: self.truncated,
            next_cursor: self.next_cursor,
        }
    }

    fn stop_from_requested(
        &mut self,
        space_id: &SpaceId,
        requested_before: Option<&str>,
        last_processed: Option<&SpaceMessageCursor>,
    ) {
        let before = last_processed
            .cloned()
            .or_else(|| requested_before.and_then(SpaceMessageCursor::decode));
        if before.is_none() && requested_before.is_some() {
            self.truncated = true;
            self.next_cursor = None;
        } else {
            self.stop_with_cursor(space_id.clone(), before);
        }
    }
}

/// Bounded pre-filtered mention input for building one Owner brief.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerBriefMentionInput {
    pub mentions: Vec<OwnerBriefOwnerMention>,
    pub truncated: bool,
    pub next_cursor: Option<String>,
}

fn message_cursor(message: &SpaceMessage) -> SpaceMessageCursor {
    SpaceMessageCursor {
        created_at_ms: message.created_at_ms,
        id: message.id.clone(),
    }
}

fn space_message_bytes(message: &SpaceMessage) -> usize {
    let mention_bytes: usize = message.mentions.iter().map(|mention| mention.len()).sum();
    message
        .markdown
        .len()
        .saturating_add(mention_bytes)
        .saturating_add(64)
}

fn owner_mention_bytes(message: &SpaceMessage) -> usize {
    let mention_bytes: usize = message.mentions.iter().map(|mention| mention.len()).sum();
    message
        .markdown
        .len()
        .saturating_add(mention_bytes)
        .saturating_add(128)
}
