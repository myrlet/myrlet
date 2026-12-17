//! Inbox waits: the authoritative Inbox cursor poll behind `watch --until inbox`.

use std::io::Write;
use std::time::Duration;

use client::{Client, ClientError};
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

/// Tracks the wait baseline or supplied cursor between authoritative polls.
pub(super) struct InboxWatch {
    cursor: Option<InboxCursor>,
    armed: bool,
}

impl InboxWatch {
    pub(super) fn new(after: Option<InboxCursor>) -> Self {
        match after {
            Some(cursor) => Self {
                cursor: Some(cursor),
                armed: true,
            },
            None => Self {
                cursor: None,
                armed: false,
            },
        }
    }

    pub(super) fn cursor_string(&self) -> Option<String> {
        self.cursor.as_ref().map(InboxCursor::encode)
    }

    pub(super) fn timeout_decision(&self) -> WatchDecision {
        WatchDecision::timeout(Vec::new()).with_inbox_cursor(self.cursor_string())
    }

    pub(super) async fn poll(&mut self, client: &Client) -> Result<InboxPoll, ClientError> {
        let messages = client
            .list_messages(Some(MAX_INBOX_LIMIT as u8), None)
            .await?
            .messages;
        if !self.armed {
            self.cursor = messages.first().map(cursor_of);
            self.armed = true;
            return Ok(InboxPoll {
                messages: Vec::new(),
                cursor: None,
            });
        }
        let matched: Vec<InboxMessage> = messages
            .into_iter()
            .filter(|message| {
                self.cursor
                    .as_ref()
                    .is_none_or(|cursor| is_newer(message, cursor))
            })
            .collect();
        let cursor = matched.first().map(cursor_of);
        Ok(InboxPoll {
            messages: matched,
            cursor,
        })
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
        let poll_end = deadline.map_or(poll_started + TARGET_POLL_INTERVAL, |deadline| {
            deadline.min(poll_started + TARGET_POLL_INTERVAL)
        });
        let poll = match tokio::time::timeout_at(poll_end, inbox.poll(client)).await {
            Ok(Ok(poll)) => poll,
            Ok(Err(error)) if error.is_retryable() => {
                if pause(deadline, backoff.take()).await.is_err() {
                    return Ok(inbox.timeout_decision());
                }
                continue;
            }
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                if pause(deadline, backoff.take()).await.is_err() {
                    return Ok(inbox.timeout_decision());
                }
                continue;
            }
        };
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
            return Ok(inbox.timeout_decision());
        }
    }
}
