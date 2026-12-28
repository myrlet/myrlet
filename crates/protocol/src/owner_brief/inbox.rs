//! Bounded newest-first Inbox scan for pending Owner decisions.

use crate::inbox::{InboxCursor, InboxMessage};

use super::{
    OWNER_BRIEF_INBOX_PAGE_LIMIT, OWNER_BRIEF_INBOX_RECORD_LIMIT,
    OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT, OWNER_BRIEF_PENDING_DECISION_LIMIT,
};

/// Progress of reading bounded newest-first Inbox pages for pending decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerBriefInboxStep {
    /// More Inbox pages remain inside the scan budget.
    Continue,
    /// The newest-first Inbox scan is complete and not truncated.
    Done,
    /// A scan bound or repeated cursor stopped the scan early.
    Truncated,
}

/// Bounded accumulator for pending unanswered Inbox decisions over newest-first pages.
///
/// Non-pending inbox rows are discarded as each page is consumed. Every scan is bounded
/// by page count, inspected records, returned decisions, approximate bytes, and the
/// caller's elapsed-time check; a truncated scan exposes the cursor needed to continue
/// from the last inspected Inbox row.
#[derive(Debug, Default)]
pub struct OwnerBriefInboxScan {
    pending: Vec<InboxMessage>,
    pending_bytes: usize,
    scanned_records: usize,
    pages_scanned: usize,
    truncated: bool,
    next_cursor: Option<String>,
}

impl OwnerBriefInboxScan {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop before reading another page and mark the result truncated at `next_cursor`.
    pub fn stop_with_cursor(&mut self, next_cursor: Option<String>) {
        self.truncated = true;
        self.next_cursor = next_cursor;
    }

    /// Consume one newest-first Inbox page. `requested_cursor` is the cursor this page was
    /// requested with (or `None` for the newest page); `page_next_cursor` is the Hub's
    /// continuation for older rows.
    pub fn ingest_page(
        &mut self,
        requested_cursor: Option<&str>,
        messages: Vec<InboxMessage>,
        page_next_cursor: Option<String>,
    ) -> OwnerBriefInboxStep {
        if self.pages_scanned >= OWNER_BRIEF_INBOX_PAGE_LIMIT
            || self.scanned_records >= OWNER_BRIEF_INBOX_RECORD_LIMIT
        {
            self.truncated = true;
            self.next_cursor = requested_cursor.map(str::to_owned);
            return OwnerBriefInboxStep::Truncated;
        }
        self.pages_scanned += 1;
        let mut last_inspected: Option<InboxCursor> = None;
        let mut stopped = false;
        for message in messages {
            if self.pending.len() >= OWNER_BRIEF_PENDING_DECISION_LIMIT
                || self.pending_bytes >= OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT
                || self.scanned_records >= OWNER_BRIEF_INBOX_RECORD_LIMIT
            {
                self.truncated = true;
                self.next_cursor = last_inspected
                    .as_ref()
                    .map(InboxCursor::encode)
                    .or_else(|| requested_cursor.map(str::to_owned));
                stopped = true;
                break;
            }
            let cursor = InboxCursor {
                created_at_ms: message.created_at_ms,
                id: message.id.clone(),
            };
            if message.is_decision_pending() {
                let bytes = pending_decision_bytes(&message);
                if !self.pending.is_empty()
                    && self.pending_bytes.saturating_add(bytes)
                        > OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT
                {
                    self.truncated = true;
                    self.next_cursor = last_inspected
                        .as_ref()
                        .map(InboxCursor::encode)
                        .or_else(|| requested_cursor.map(str::to_owned));
                    stopped = true;
                    break;
                }
                self.pending_bytes = self.pending_bytes.saturating_add(bytes);
                self.pending.push(message);
            }
            last_inspected = Some(cursor);
            self.scanned_records = self.scanned_records.saturating_add(1);
        }
        if stopped {
            return OwnerBriefInboxStep::Truncated;
        }
        if self.pending.len() >= OWNER_BRIEF_PENDING_DECISION_LIMIT
            || self.pending_bytes >= OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT
            || self.scanned_records >= OWNER_BRIEF_INBOX_RECORD_LIMIT
        {
            if page_next_cursor.is_some() {
                self.truncated = true;
                self.next_cursor = last_inspected
                    .as_ref()
                    .map(InboxCursor::encode)
                    .or(page_next_cursor);
                return OwnerBriefInboxStep::Truncated;
            }
            return OwnerBriefInboxStep::Done;
        }
        if self.pages_scanned >= OWNER_BRIEF_INBOX_PAGE_LIMIT && page_next_cursor.is_some() {
            self.truncated = true;
            self.next_cursor = last_inspected
                .as_ref()
                .map(InboxCursor::encode)
                .or(page_next_cursor);
            return OwnerBriefInboxStep::Truncated;
        }
        let Some(next) = page_next_cursor else {
            return OwnerBriefInboxStep::Done;
        };
        if requested_cursor == Some(next.as_str()) {
            self.truncated = true;
            self.next_cursor = None;
            return OwnerBriefInboxStep::Truncated;
        }
        OwnerBriefInboxStep::Continue
    }

    /// Finish scanning and return the bounded pending-Inbox input.
    pub fn finish(self) -> OwnerBriefPendingInbox {
        OwnerBriefPendingInbox {
            messages: self.pending,
            truncated: self.truncated,
            next_cursor: self.next_cursor,
        }
    }
}

/// Bounded pending-Inbox input for building one Owner brief.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerBriefPendingInbox {
    pub messages: Vec<InboxMessage>,
    pub truncated: bool,
    pub next_cursor: Option<String>,
}

fn pending_decision_bytes(message: &InboxMessage) -> usize {
    let choices: usize = message.decision.as_ref().map_or(0, |decision| {
        decision
            .choices
            .iter()
            .map(|choice| choice.id.len().saturating_add(choice.label.len()))
            .sum()
    });
    message
        .id
        .len()
        .saturating_add(message.markdown.len())
        .saturating_add(choices)
        .saturating_add(64)
}
