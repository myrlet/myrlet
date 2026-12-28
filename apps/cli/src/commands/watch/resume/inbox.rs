//! Inbox resume scans and cursor helpers for the resumed event stream.

use client::Client;
use protocol::{HubStreamEvent, InboxCursor, InboxMessage, MAX_INBOX_LIMIT};
use tokio::time::Instant;

use super::super::{poll_end, runtime};
use crate::output::{WatchCondition, WatchInboxMessage, WatchTerminal};
use crate::CliError;

/// Incremental scan of Inbox pages for messages created at or after `since_ms` and newer
/// than an optional explicit cursor. Progress survives retries and partial deadlines.
pub(crate) struct ResumeInboxScan {
    since_ms: i64,
    boundary: Option<InboxCursor>,
    scan_before: Option<String>,
    messages: Vec<InboxMessage>,
}

/// One bounded read step of [`ResumeInboxScan`].
pub(crate) enum InboxScanStep {
    Progress,
    Retry,
    TimedOut,
    Complete(Vec<InboxMessage>),
}

impl ResumeInboxScan {
    pub(crate) fn new(since_ms: i64, boundary: Option<InboxCursor>) -> Self {
        Self {
            since_ms,
            boundary,
            scan_before: None,
            messages: Vec::new(),
        }
    }

    /// Confirmed messages from completed pages, retained on retry or timeout.
    pub(crate) fn messages(&self) -> &[InboxMessage] {
        &self.messages
    }

    pub(crate) async fn next_step(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<InboxScanStep, CliError> {
        let end = poll_end(deadline);
        if Instant::now() >= end {
            return Ok(
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    InboxScanStep::TimedOut
                } else {
                    InboxScanStep::Retry
                },
            );
        }
        let page = match tokio::time::timeout_at(
            end,
            client.list_messages(Some(MAX_INBOX_LIMIT as u8), self.scan_before.as_deref()),
        )
        .await
        {
            Ok(Ok(page)) => page,
            Ok(Err(error)) if error.is_retryable() => return Ok(InboxScanStep::Retry),
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                return Ok(
                    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        InboxScanStep::TimedOut
                    } else {
                        InboxScanStep::Retry
                    },
                )
            }
        };
        let mut reached_older = false;
        for message in page.messages {
            // An explicit resume cursor is the complete boundary; otherwise scan from the
            // event timestamp back to the beginning of the Inbox.
            let past_boundary = match &self.boundary {
                Some(cursor) => !inbox_is_newer(&message, cursor),
                None => message.created_at_ms < self.since_ms,
            };
            if past_boundary {
                reached_older = true;
                break;
            }
            self.messages.push(message);
        }
        let repeated = matches!(
            (&self.scan_before, &page.next_cursor),
            (Some(current), Some(next)) if current == next
        );
        if reached_older || repeated || page.next_cursor.is_none() {
            self.scan_before = None;
            return Ok(InboxScanStep::Complete(std::mem::take(&mut self.messages)));
        }
        self.scan_before = page.next_cursor;
        Ok(InboxScanStep::Progress)
    }
}

/// In-progress Inbox resume scan paired with the transport position observed when it began.
pub(crate) struct ActiveInboxScan {
    scan: ResumeInboxScan,
    since_ms: i64,
    uses_boundary: bool,
    read_through: (u64, Option<String>),
}

impl ActiveInboxScan {
    pub(crate) fn new(
        since_ms: i64,
        boundary: Option<InboxCursor>,
        read_through: (u64, Option<String>),
    ) -> Self {
        let uses_boundary = boundary.is_some();
        Self {
            scan: ResumeInboxScan::new(since_ms, boundary),
            since_ms,
            uses_boundary,
            read_through,
        }
    }

    pub(crate) fn messages(&self) -> &[InboxMessage] {
        self.scan.messages()
    }

    pub(crate) async fn next_step(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<InboxScanStep, CliError> {
        self.scan.next_step(client, deadline).await
    }

    /// Coverage proven by a completed walk; incomplete scans never produce coverage.
    pub(crate) fn coverage(&self) -> CompletedInboxScan {
        CompletedInboxScan {
            since_ms: self.since_ms,
            uses_boundary: self.uses_boundary,
            read_through_seq: self.read_through.0,
            read_through_epoch: self.read_through.1.clone(),
        }
    }
}

/// Range already walked by a completed Inbox scan during this decision.
///
/// A later consecutive `inbox.changed` frame is covered only when it was already read by
/// the pump before the scan started (so its change preceded the first page request), shares
/// the scan's epoch, and falls inside the scanned timestamp range (or the scan used an
/// explicit Inbox cursor, which covers every timestamp).
#[derive(Clone, Debug)]
pub(crate) struct CompletedInboxScan {
    since_ms: i64,
    uses_boundary: bool,
    read_through_seq: u64,
    read_through_epoch: Option<String>,
}

impl CompletedInboxScan {
    pub(crate) fn covers(&self, event: &HubStreamEvent) -> bool {
        (self.uses_boundary || event.created_at_ms >= self.since_ms)
            && self.read_through_epoch.as_deref() == Some(event.epoch_id.as_str())
            && event.event_seq <= self.read_through_seq
    }
}

fn inbox_is_newer(message: &InboxMessage, cursor: &InboxCursor) -> bool {
    (message.created_at_ms, message.id.as_str()) > (cursor.created_at_ms, cursor.id.as_str())
}

/// Newest Inbox cursor among matched messages.
pub(crate) fn newest_inbox_message_cursor(messages: &[InboxMessage]) -> Option<InboxCursor> {
    messages
        .iter()
        .max_by(|left, right| {
            (left.created_at_ms, left.id.as_str()).cmp(&(right.created_at_ms, right.id.as_str()))
        })
        .map(|message| InboxCursor {
            created_at_ms: message.created_at_ms,
            id: message.id.clone(),
        })
}

/// Encoded newest Inbox cursor among matched messages.
pub(crate) fn newest_inbox_cursor(messages: &[InboxMessage]) -> Option<String> {
    newest_inbox_message_cursor(messages).map(|cursor| cursor.encode())
}

/// Add a confirmed Round match unless the same `(Task, Round)` is already present.
pub(crate) fn push_unique_round(terminals: &mut Vec<WatchTerminal>, terminal: WatchTerminal) {
    let duplicate = terminals.iter().any(|existing| {
        existing.id == terminal.id
            && matches!(
                (&existing.condition, &terminal.condition),
                (
                    WatchCondition::Round { round: left },
                    WatchCondition::Round { round: right }
                ) if left == right
            )
    });
    if !duplicate {
        terminals.push(terminal);
    }
}

/// Convert matched Inbox messages into the compact decision shape.
pub(crate) fn watch_inbox_messages(messages: Vec<InboxMessage>) -> Vec<WatchInboxMessage> {
    messages.into_iter().map(WatchInboxMessage::from).collect()
}
