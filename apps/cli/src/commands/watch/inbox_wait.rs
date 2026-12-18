//! Inbox waits: the authoritative Inbox cursor poll behind `watch --until inbox`.

use std::io::Write;
use std::time::Duration;

use client::Client;
use protocol::{InboxCursor, InboxMessage, MAX_INBOX_LIMIT};
use tokio::time::Instant;

use super::{finish_wait, pause, runtime, Backoff, TARGET_POLL_INTERVAL};
use crate::output::{WatchDecision, WatchInboxMessage};
use crate::CliError;

/// One authoritative Inbox poll: messages newer than the watch cursor.
pub(super) struct InboxPoll {
    pub messages: Vec<InboxMessage>,
    pub cursor: Option<InboxCursor>,
}

/// One bounded read step while walking Inbox pages newer than the cursor.
pub(super) enum InboxStep {
    Progress,
    Ready(InboxPoll),
    TimedOut,
    Retry,
}

/// Tracks the wait baseline or supplied cursor between authoritative polls.
pub(super) struct InboxWatch {
    cursor: Option<InboxCursor>,
    armed: bool,
    scan_messages: Vec<InboxMessage>,
    scan_cursor: Option<String>,
}

impl InboxWatch {
    pub(super) fn new(after: Option<InboxCursor>) -> Self {
        match after {
            Some(cursor) => Self {
                cursor: Some(cursor),
                armed: true,
                scan_messages: Vec::new(),
                scan_cursor: None,
            },
            None => Self {
                cursor: None,
                armed: false,
                scan_messages: Vec::new(),
                scan_cursor: None,
            },
        }
    }

    pub(super) fn cursor_string(&self) -> Option<String> {
        self.cursor.as_ref().map(InboxCursor::encode)
    }

    pub(super) fn advance_cursor(&mut self, cursor: InboxCursor) {
        self.cursor = Some(cursor);
    }

    pub(super) fn timeout_decision(&self) -> WatchDecision {
        WatchDecision::timeout(Vec::new()).with_inbox_cursor(self.cursor_string())
    }

    /// Drain already-confirmed messages when the deadline stops later-page scanning.
    ///
    /// The returned cursor stays at the original wait cursor: later unscanned pages can
    /// still hold newer messages than that cursor, so the next wait resumes from it.
    pub(super) fn take_deadline_poll(&mut self) -> InboxPoll {
        self.scan_cursor = None;
        InboxPoll {
            messages: std::mem::take(&mut self.scan_messages),
            cursor: None,
        }
    }

    pub(super) fn deadline_decision(&mut self) -> WatchDecision {
        let poll = self.take_deadline_poll();
        if poll.messages.is_empty() {
            return self.timeout_decision();
        }
        let cursor = self.cursor_string();
        let messages = poll
            .messages
            .into_iter()
            .map(WatchInboxMessage::from)
            .collect();
        WatchDecision::matched_inbox(messages, cursor)
    }

    /// Read at most one Inbox page, preserving pagination progress across retries.
    ///
    /// `GET /v1/inbox` is keyset-paginated and may shorten a page on its byte bound, so the
    /// walk follows `nextCursor` until the page crosses the wait cursor or the Inbox ends.
    pub(super) async fn next_step(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<InboxStep, CliError> {
        let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
        let read = tokio::time::timeout_at(
            end,
            client.list_messages(Some(MAX_INBOX_LIMIT as u8), self.scan_cursor.as_deref()),
        )
        .await;
        let page = match read {
            Ok(Ok(page)) => page,
            Ok(Err(error)) if error.is_retryable() => return Ok(InboxStep::Retry),
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Ok(InboxStep::TimedOut);
                }
                return Ok(InboxStep::Retry);
            }
        };

        if !self.armed {
            self.cursor = page.messages.first().map(cursor_of);
            self.armed = true;
            return Ok(InboxStep::Ready(InboxPoll {
                messages: Vec::new(),
                cursor: None,
            }));
        }

        let mut reached_older = false;
        for message in page.messages {
            if self
                .cursor
                .as_ref()
                .is_some_and(|cursor| !is_newer(&message, cursor))
            {
                reached_older = true;
                break;
            }
            self.scan_messages.push(message);
        }
        let repeated_cursor = match (&self.scan_cursor, &page.next_cursor) {
            (Some(current), Some(next)) => current == next,
            _ => false,
        };
        if reached_older || page.next_cursor.is_none() || repeated_cursor {
            self.scan_cursor = None;
            let messages = std::mem::take(&mut self.scan_messages);
            let cursor = messages.first().map(cursor_of);
            return Ok(InboxStep::Ready(InboxPoll { messages, cursor }));
        }
        self.scan_cursor = page.next_cursor;
        Ok(InboxStep::Progress)
    }
}

fn cursor_of(message: &InboxMessage) -> InboxCursor {
    InboxCursor {
        created_at_ms: message.created_at_ms,
        id: message.id.clone(),
    }
}

fn is_newer(message: &InboxMessage, cursor: &InboxCursor) -> bool {
    (message.created_at_ms, message.id.as_str()) > (cursor.created_at_ms, cursor.id.as_str())
}

/// Inbox wait: block until a visible Inbox message newer than the cursor exists.
pub(super) async fn watch_inbox<W: Write>(
    client: &Client,
    after: Option<InboxCursor>,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let deadline = timeout_seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
    let result = wait_inbox(client, after, deadline).await;
    finish_wait(result, Vec::new(), json, stdout).await
}

async fn wait_inbox(
    client: &Client,
    after: Option<InboxCursor>,
    deadline: Option<Instant>,
) -> Result<WatchDecision, CliError> {
    let mut backoff = Backoff::new();
    let mut inbox = InboxWatch::new(after);
    loop {
        let poll_started = Instant::now();
        let step = match inbox.next_step(client, deadline).await {
            Ok(step) => step,
            Err(CliError::Timeout) => return Ok(inbox.deadline_decision()),
            Err(error) => return Err(error),
        };
        match step {
            InboxStep::TimedOut => return Ok(inbox.deadline_decision()),
            InboxStep::Retry => {
                if pause(deadline, backoff.take()).await.is_err() {
                    return Ok(inbox.deadline_decision());
                }
            }
            InboxStep::Progress => {
                backoff.reset();
            }
            InboxStep::Ready(poll) => {
                backoff.reset();
                if !poll.messages.is_empty() {
                    let cursor = poll.cursor.map(|cursor| cursor.encode());
                    let messages = poll
                        .messages
                        .into_iter()
                        .map(WatchInboxMessage::from)
                        .collect();
                    return Ok(WatchDecision::matched_inbox(messages, cursor));
                }
                let delay = TARGET_POLL_INTERVAL.saturating_sub(poll_started.elapsed());
                if pause(deadline, delay).await.is_err() {
                    return Ok(inbox.deadline_decision());
                }
            }
        }
    }
}
