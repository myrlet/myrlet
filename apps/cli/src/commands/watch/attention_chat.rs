//! Space Chat mention polling for the high-signal `watch --until attention` wait.

use std::collections::{HashMap, HashSet};

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{SpaceId, SpaceMessage, SpaceMessageCursor, MAX_SPACE_MESSAGE_LIMIT};

use super::{is_not_found, runtime, TARGET_POLL_INTERVAL, TARGET_READ_CONCURRENCY};
use crate::CliError;

/// One poll result across every tracked Space.
pub(super) enum ChatPoll {
    /// At least one Space has more pages newer than its baseline to scan.
    Progress,
    /// All newer messages across the tracked Spaces; matches are filtered by the caller.
    Ready(Vec<SpaceMessage>),
    /// A transient read failed; the wait retries with bounded backoff.
    Retry,
    /// The whole-command deadline interrupted polling.
    TimedOut,
}

enum ChatSpaceOutcome {
    Progress,
    Ready(Vec<SpaceMessage>),
    Retry,
    TimedOut,
}

#[derive(Default)]
struct SpaceState {
    /// Whether the first successful read has established a baseline cursor.
    armed: bool,
    /// Newest message present when the baseline was established.
    cursor: Option<SpaceMessageCursor>,
    /// Continuation cursor while walking pages newer than the baseline.
    scan_before: Option<String>,
    scan_messages: Vec<SpaceMessage>,
}

/// Space Chat mention polling over the authoritative `GET /v1/spaces/{id}/messages` route.
///
/// With an explicit `--space` only that Space is polled. Without one the visible catalog is
/// read on each poll and every discovered Space is tracked with its own baseline cursor.
pub(super) struct ChatWatch {
    fixed_space: Option<SpaceId>,
    spaces: HashMap<String, SpaceState>,
}

impl ChatWatch {
    pub(super) fn new(fixed_space: Option<SpaceId>) -> Self {
        Self {
            fixed_space,
            spaces: HashMap::new(),
        }
    }

    pub(super) async fn poll(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<ChatPoll, CliError> {
        let space_ids = match &self.fixed_space {
            Some(space) => vec![space.clone()],
            None => match list_space_ids(client, deadline).await? {
                SpaceListStep::Ready(ids) => ids,
                SpaceListStep::Retry => return Ok(ChatPoll::Retry),
                SpaceListStep::TimedOut => return Ok(ChatPoll::TimedOut),
            },
        };
        let current: HashSet<&str> = space_ids.iter().map(SpaceId::as_str).collect();
        self.spaces.retain(|id, _| current.contains(id.as_str()));
        let fixed = self.fixed_space.is_some();
        let items: Vec<(SpaceId, SpaceState)> = space_ids
            .into_iter()
            .map(|space| {
                let state = self.spaces.remove(space.as_str()).unwrap_or_default();
                (space, state)
            })
            .collect();
        let results = stream::iter(items)
            .map(|(space, state)| async move {
                let (state, outcome) =
                    chat_space_step(client, &space, state, deadline, fixed).await;
                (space.as_str().to_owned(), state, outcome)
            })
            .buffer_unordered(TARGET_READ_CONCURRENCY)
            .collect::<Vec<_>>()
            .await;

        let mut matches = Vec::new();
        let mut newest_cursors = Vec::new();
        let mut progress = false;
        let mut retry = false;
        let mut timed_out = false;
        for (id, state, outcome) in results {
            match outcome {
                Ok(ChatSpaceOutcome::Progress) => progress = true,
                Ok(ChatSpaceOutcome::Ready(messages)) => {
                    if let Some(newest) = messages.first().map(space_cursor_of) {
                        newest_cursors.push((id.clone(), newest));
                    }
                    matches.extend(messages.into_iter().filter(mentions_owner_or_admin));
                }
                Ok(ChatSpaceOutcome::Retry) => retry = true,
                Ok(ChatSpaceOutcome::TimedOut) => timed_out = true,
                Err(error) => return Err(error),
            }
            self.spaces.insert(id, state);
        }
        if !matches.is_empty() {
            return Ok(ChatPoll::Ready(matches));
        }
        // Nothing mentioned the Owner: move each baseline past the scanned peer chatter so
        // a long-running watch does not rescan the same messages on every poll.
        for (id, cursor) in newest_cursors {
            if let Some(state) = self.spaces.get_mut(&id) {
                state.cursor = Some(cursor);
            }
        }
        if timed_out {
            return Ok(ChatPoll::TimedOut);
        }
        if progress {
            return Ok(ChatPoll::Progress);
        }
        if retry {
            return Ok(ChatPoll::Retry);
        }
        Ok(ChatPoll::Ready(Vec::new()))
    }
}

enum SpaceListStep {
    Ready(Vec<SpaceId>),
    Retry,
    TimedOut,
}

async fn list_space_ids(
    client: &Client,
    deadline: Option<Instant>,
) -> Result<SpaceListStep, CliError> {
    let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
    let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
    match tokio::time::timeout_at(end, client.list_spaces()).await {
        Ok(Ok(response)) => Ok(SpaceListStep::Ready(
            response.spaces.into_iter().map(|space| space.id).collect(),
        )),
        Ok(Err(error)) if error.is_retryable() => Ok(SpaceListStep::Retry),
        Ok(Err(error)) => Err(runtime(error)),
        Err(_) => {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                Ok(SpaceListStep::TimedOut)
            } else {
                Ok(SpaceListStep::Retry)
            }
        }
    }
}

async fn chat_space_step(
    client: &Client,
    space: &SpaceId,
    mut state: SpaceState,
    deadline: Option<Instant>,
    fixed: bool,
) -> (SpaceState, Result<ChatSpaceOutcome, CliError>) {
    let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
    let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
    let read = tokio::time::timeout_at(
        end,
        client.list_space_messages(
            space,
            Some(MAX_SPACE_MESSAGE_LIMIT as u8),
            state.scan_before.as_deref(),
        ),
    )
    .await;
    let page = match read {
        Ok(Ok(page)) => page,
        Ok(Err(error)) if error.is_retryable() => {
            return (state, Ok(ChatSpaceOutcome::Retry));
        }
        Ok(Err(error)) if !fixed && is_not_found(&error) => {
            return (state, Ok(ChatSpaceOutcome::Retry));
        }
        Ok(Err(error)) => return (state, Err(runtime(error))),
        Err(_) => {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return (state, Ok(ChatSpaceOutcome::TimedOut));
            }
            return (state, Ok(ChatSpaceOutcome::Retry));
        }
    };

    if !state.armed {
        state.cursor = page.messages.first().map(space_cursor_of);
        state.armed = true;
        state.scan_before = None;
        state.scan_messages.clear();
        return (state, Ok(ChatSpaceOutcome::Ready(Vec::new())));
    }

    let mut reached_older = false;
    for message in page.messages {
        if state
            .cursor
            .as_ref()
            .is_some_and(|cursor| !is_newer(&message, cursor))
        {
            reached_older = true;
            break;
        }
        state.scan_messages.push(message);
    }
    let repeated_cursor = match (&state.scan_before, &page.next_cursor) {
        (Some(current), Some(next)) => current == next,
        _ => false,
    };
    if reached_older || page.next_cursor.is_none() || repeated_cursor {
        state.scan_before = None;
        let messages = std::mem::take(&mut state.scan_messages);
        return (state, Ok(ChatSpaceOutcome::Ready(messages)));
    }
    state.scan_before = page.next_cursor;
    (state, Ok(ChatSpaceOutcome::Progress))
}

fn space_cursor_of(message: &SpaceMessage) -> SpaceMessageCursor {
    SpaceMessageCursor {
        created_at_ms: message.created_at_ms,
        id: message.id.clone(),
    }
}

fn is_newer(message: &SpaceMessage, cursor: &SpaceMessageCursor) -> bool {
    (message.created_at_ms, message.id.as_str()) > (cursor.created_at_ms, cursor.id.as_str())
}

/// Whether a Space Chat message explicitly mentions `@owner` or `@admin`.
pub(super) fn mentions_owner_or_admin(message: &SpaceMessage) -> bool {
    message
        .mentions
        .iter()
        .any(|target| target == "owner" || target == "admin")
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{MessageSenderKind, MessageVisibility, TaskId, WorkerId};

    fn message(mentions: &[&str]) -> SpaceMessage {
        SpaceMessage {
            id: "msg_00000000000000000000000000000001".to_owned(),
            space_id: SpaceId::new("myrlet"),
            sender_kind: MessageSenderKind::Task,
            sender_worker_id: Some(WorkerId::new("0000000000000000").unwrap()),
            task_id: Some(TaskId::new("ABCDEFGHJKMNPQRS").unwrap()),
            markdown: "hello".to_owned(),
            created_at_ms: 100,
            decision: None,
            answer: None,
            withdrawn_at_ms: None,
            mentions: mentions
                .iter()
                .map(|mention| (*mention).to_owned())
                .collect(),
            deliveries: Vec::new(),
            in_inbox: false,
            visibility: MessageVisibility::Space,
        }
    }

    #[test]
    fn recognizes_only_owner_or_admin_mentions() {
        assert!(mentions_owner_or_admin(&message(&["owner"])));
        assert!(mentions_owner_or_admin(&message(&[
            "task:ABCDEFGHJKMNPQRS",
            "admin"
        ])));
        assert!(!mentions_owner_or_admin(&message(&["review-a", "dev"])));
        assert!(!mentions_owner_or_admin(&message(&[])));
    }
}
