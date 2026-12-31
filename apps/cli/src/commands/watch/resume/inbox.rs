//! Inbox resume scans and cursor helpers for the resumed event stream.

use client::Client;
use protocol::{is_inbox_attention, HubStreamEvent, InboxCursor, InboxMessage, MAX_INBOX_LIMIT};
use tokio::time::Instant;

use super::super::{poll_end, runtime};
use crate::output::{WatchCondition, WatchInboxMessage, WatchTerminal};
use crate::CliError;

const MAX_SCAN_PAGES: usize = 10;
const MAX_SCAN_RECORDS: usize = 500;
const MAX_SCAN_MATCHES: usize = 50;
const MAX_SCAN_BYTES: usize = 64 * 1024;

/// Incremental scan of Inbox pages for messages created at or after `since_ms` and newer
/// than an optional explicit cursor. Progress survives retries and partial deadlines.
pub(crate) struct ResumeInboxScan {
    since_ms: i64,
    boundary: Option<InboxCursor>,
    scan_before: Option<String>,
    messages: Vec<WatchInboxMessage>,
    attention_only: bool,
    retained_bytes: usize,
    scanned_records: usize,
    pages_scanned: usize,
}

/// One bounded read step of [`ResumeInboxScan`].
pub(crate) enum InboxScanStep {
    Progress,
    /// One budget batch ended after a page; return to polling with pagination intact.
    Paused,
    /// Drain before fetching more. The event is still unresolved.
    Batch(Vec<WatchInboxMessage>),
    Retry,
    TimedOut,
    Complete(Vec<WatchInboxMessage>),
}

impl ResumeInboxScan {
    pub(crate) fn new(since_ms: i64, boundary: Option<InboxCursor>, attention_only: bool) -> Self {
        Self {
            since_ms,
            boundary,
            scan_before: None,
            messages: Vec::new(),
            attention_only,
            retained_bytes: 0,
            scanned_records: 0,
            pages_scanned: 0,
        }
    }

    /// Confirmed messages from completed pages, retained on retry or timeout.
    pub(crate) fn messages(&self) -> &[WatchInboxMessage] {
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
        self.accept_page(page)
    }

    fn accept_page(&mut self, page: protocol::InboxPage) -> Result<InboxScanStep, CliError> {
        self.pages_scanned += 1;
        let mut before: Option<InboxCursor> = None;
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
            let matched = !self.attention_only || is_inbox_attention(&message);
            // Two fixed-width IDs, timestamp and allocation overhead, plus the message ID.
            let bytes = 128 + message.id.len();
            if matched && bytes > MAX_SCAN_BYTES {
                return Err(CliError::Runtime(
                    "Inbox message ID exceeds replay budget".into(),
                ));
            }
            if self.scanned_records >= MAX_SCAN_RECORDS
                || (matched
                    && (self.messages.len() == MAX_SCAN_MATCHES
                        || self.retained_bytes + bytes > MAX_SCAN_BYTES))
            {
                if let Some(cursor) = before {
                    self.scan_before = Some(cursor.encode());
                }
                return Ok(self.end_batch());
            }
            before = Some(InboxCursor {
                created_at_ms: message.created_at_ms,
                id: message.id.clone(),
            });
            self.scanned_records += 1;
            if matched {
                self.retained_bytes += bytes;
                self.messages.push(message.into());
            }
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
        if self.pages_scanned >= MAX_SCAN_PAGES
            || self.scanned_records >= MAX_SCAN_RECORDS
            || self.messages.len() == MAX_SCAN_MATCHES
        {
            return Ok(self.end_batch());
        }
        Ok(InboxScanStep::Progress)
    }

    fn end_batch(&mut self) -> InboxScanStep {
        self.scanned_records = 0;
        self.pages_scanned = 0;
        self.retained_bytes = 0;
        if self.messages.is_empty() {
            InboxScanStep::Paused
        } else {
            InboxScanStep::Batch(std::mem::take(&mut self.messages))
        }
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
        attention_only: bool,
    ) -> Self {
        let uses_boundary = boundary.is_some();
        Self {
            scan: ResumeInboxScan::new(since_ms, boundary, attention_only),
            since_ms,
            uses_boundary,
            read_through,
        }
    }

    pub(crate) fn messages(&self) -> &[WatchInboxMessage] {
        self.scan.messages()
    }

    pub(crate) async fn next_step(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<InboxScanStep, CliError> {
        self.scan.next_step(client, deadline).await
    }

    pub(super) fn original_cursor(&self) -> Option<String> {
        self.scan.boundary.as_ref().map(InboxCursor::encode)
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
pub(crate) fn newest_inbox_message_cursor(messages: &[WatchInboxMessage]) -> Option<InboxCursor> {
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
pub(crate) fn newest_inbox_cursor(messages: &[WatchInboxMessage]) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_drains_bounded_batches_at_the_last_visited_row() {
        let mut scan = ResumeInboxScan::new(1, None, false);
        let mut remaining = 551;
        let mut delivered = 0;
        while remaining > 0 {
            let end = (remaining - 37_i64).max(0);
            let messages = (end + 1..=remaining)
                .rev()
                .map(|i| InboxMessage {
                    id: format!("msg_{i:032x}"),
                    sender_worker_id: protocol::WorkerId::new("0000000000000000").unwrap(),
                    task_id: protocol::TaskId::new("VDEF9MW1430B91M0").unwrap(),
                    markdown: String::new(),
                    created_at_ms: i,
                    read_at_ms: None,
                    decision: None,
                    answer: None,
                    withdrawn_at_ms: None,
                })
                .collect();
            let step = scan
                .accept_page(protocol::InboxPage {
                    messages,
                    next_cursor: (end > 0).then(|| format!("{}:msg_{:032x}", end + 1, end + 1)),
                })
                .unwrap();
            assert!(scan.messages.len() <= MAX_SCAN_MATCHES);
            assert!(scan.retained_bytes <= MAX_SCAN_BYTES);
            if let InboxScanStep::Batch(batch) | InboxScanStep::Complete(batch) = step {
                assert!(scan.messages.is_empty());
                assert!(batch.len() <= MAX_SCAN_MATCHES);
                for message in batch {
                    assert_eq!(message.created_at_ms, 551 - delivered);
                    delivered += 1;
                }
            }
            remaining = scan.scan_before.as_deref().map_or(0, |cursor| {
                InboxCursor::decode(cursor).unwrap().created_at_ms - 1
            });
        }
        assert_eq!(delivered, 551);
    }
}
