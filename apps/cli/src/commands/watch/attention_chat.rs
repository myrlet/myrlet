//! Space Chat mention polling for the high-signal `watch --until attention` wait.

use std::collections::{HashMap, HashSet};

use futures::stream::{self, StreamExt};
use tokio::time::Instant;

use client::Client;
use protocol::{SpaceId, SpaceMessage, SpaceMessageCursor, MAX_SPACE_MESSAGE_LIMIT};

use super::{is_not_found, runtime, TARGET_POLL_INTERVAL, TARGET_READ_CONCURRENCY};
use crate::CliError;

const MAX_SCAN_PAGES: usize = 10;
const MAX_SCAN_RECORDS: usize = 500;
const MAX_SCAN_MATCHES: usize = 50;
const MAX_SCAN_BYTES: usize = 64 * 1024;

/// One poll result across every tracked Space.
pub(super) enum ChatPoll {
    /// At least one Space has more pages newer than its baseline to scan.
    Progress,
    /// One or more confirmed messages that mention `@owner` or `@admin`.
    Ready(Vec<SpaceMessage>),
    /// A transient read failed; the wait retries with bounded backoff.
    Retry,
    /// The whole-command deadline interrupted polling.
    TimedOut,
}

enum ChatSpaceOutcome {
    /// More pages fit in this scan batch; continue immediately.
    Continue,
    /// One bounded scan batch ended without a match; poll other sources before continuing.
    Progress,
    Ready {
        mentions: Vec<SpaceMessage>,
        newest: Option<SpaceMessageCursor>,
        complete: bool,
    },
    /// The read failed transiently; any confirmed mentions from earlier pages are retained.
    Retry(Vec<SpaceMessage>),
    /// The deadline interrupted reading; any confirmed mentions from earlier pages are retained.
    TimedOut(Vec<SpaceMessage>),
    /// The poll cycle's time budget ended before this Space could be read.
    Skipped,
}

#[derive(Default)]
struct SpaceState {
    /// Whether the first successful read has established a baseline cursor.
    armed: bool,
    /// Newest message present when the baseline was established.
    cursor: Option<SpaceMessageCursor>,
    /// Continuation cursor while walking pages newer than the baseline.
    scan_before: Option<String>,
    /// Only messages that actually mention the Owner are retained while scanning.
    scan_messages: Vec<SpaceMessage>,
    /// Newest message observed by the current scan, including filtered peer chatter.
    scan_newest: Option<SpaceMessageCursor>,
    /// Retained mention bytes for the current scan.
    scan_bytes: usize,
    /// Messages inspected during the current budget batch.
    scan_records: usize,
    /// Pages inspected during the current budget batch.
    scan_pages: usize,
    /// Scan messages created at or after this timestamp before re-arming the live baseline.
    resume_since_ms: Option<i64>,
}

impl SpaceState {
    /// Take confirmed Owner mentions from pages already scanned before a failure or deadline.
    fn take_scanned_mentions(&mut self) -> Vec<SpaceMessage> {
        std::mem::take(&mut self.scan_messages)
    }

    fn reset_scan_batch(&mut self) {
        self.scan_bytes = 0;
        self.scan_records = 0;
        self.scan_pages = 0;
    }

    fn finish_scan(&mut self) {
        self.scan_before = None;
        self.resume_since_ms = None;
        if let Some(newest) = self.scan_newest.take() {
            self.cursor = Some(newest);
        }
        self.scan_bytes = 0;
        self.scan_records = 0;
        self.scan_pages = 0;
    }
}

/// Space Chat mention polling over the authoritative `GET /v1/spaces/{id}/messages` route.
///
/// With an explicit `--space` only that Space is polled. Without one the visible catalog is
/// read on each poll and every discovered Space is tracked with its own baseline cursor.
pub(super) struct ChatWatch {
    fixed_space: Option<SpaceId>,
    spaces: HashMap<String, SpaceState>,
    /// Start offset into the sorted Space list, rotated after incomplete poll cycles so slow
    /// Spaces cannot permanently starve later ones.
    rotation: usize,
    /// Resume scan position for Spaces not yet present in `spaces`.
    pending_resume_since_ms: Option<i64>,
}

impl ChatWatch {
    pub(super) fn new(fixed_space: Option<SpaceId>) -> Self {
        Self {
            fixed_space,
            spaces: HashMap::new(),
            rotation: 0,
            pending_resume_since_ms: None,
        }
    }

    /// Scan messages created at or after `since_ms` as new attention candidates before
    /// returning to the ordinary live baseline. A scan already in progress keeps its page
    /// progress and merges a lower timestamp instead of restarting.
    pub(super) fn resume_from_ms(&mut self, since_ms: i64) {
        self.pending_resume_since_ms = Some(
            self.pending_resume_since_ms
                .map_or(since_ms, |previous| previous.min(since_ms)),
        );
        for state in self.spaces.values_mut() {
            if let Some(previous) = state.resume_since_ms {
                state.resume_since_ms = Some(previous.min(since_ms));
            } else {
                state.resume_since_ms = Some(since_ms);
                state.armed = false;
                state.cursor = None;
                state.scan_before = None;
                state.scan_messages.clear();
                state.scan_newest = None;
                state.scan_bytes = 0;
                state.scan_records = 0;
                state.scan_pages = 0;
            }
        }
    }

    /// Whether this watch tracks Space Chat attention for `space_id`.
    pub(super) fn tracks_space(&self, space_id: &str) -> bool {
        self.fixed_space
            .as_ref()
            .is_none_or(|fixed| fixed.as_str() == space_id)
    }

    /// Whether any Space still has an unfinished resumed scan.
    pub(super) fn has_pending_resume(&self) -> bool {
        self.pending_resume_since_ms.is_some()
            || self
                .spaces
                .values()
                .any(|state| state.resume_since_ms.is_some())
    }

    /// Confirmed Space Chat mentions from partially scanned pages.
    ///
    /// A wait ending because another source matched or its deadline elapsed must not lose
    /// mentions already confirmed on earlier pages.
    pub(super) fn take_confirmed_mentions(&mut self) -> Vec<SpaceMessage> {
        self.spaces
            .values_mut()
            .flat_map(SpaceState::take_scanned_mentions)
            .collect()
    }

    pub(super) async fn poll(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<ChatPoll, CliError> {
        // Bound the whole multi-Space poll to one interval so slow Spaces cannot delay
        // evaluating the other attention sources (for example an Inbox decision).
        let cycle_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(cycle_end, |deadline| deadline.min(cycle_end));
        let mut space_ids = match &self.fixed_space {
            Some(space) => vec![space.clone()],
            None => match list_space_ids(client, end, deadline).await? {
                SpaceListStep::Ready(ids) => ids,
                SpaceListStep::Retry => return Ok(ChatPoll::Retry),
                SpaceListStep::TimedOut => return Ok(ChatPoll::TimedOut),
            },
        };
        space_ids.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        let space_count = space_ids.len();
        if space_count > 0 {
            let offset = self.rotation % space_count;
            space_ids.rotate_left(offset);
        }
        let current: HashSet<&str> = space_ids.iter().map(SpaceId::as_str).collect();
        self.spaces.retain(|id, _| current.contains(id.as_str()));
        let fixed = self.fixed_space.is_some();
        let pending_resume = self.pending_resume_since_ms;
        let items: Vec<(SpaceId, SpaceState)> = space_ids
            .into_iter()
            .map(|space| {
                let mut state = self.spaces.remove(space.as_str()).unwrap_or_default();
                if let Some(since) = pending_resume {
                    if let Some(previous) = state.resume_since_ms {
                        state.resume_since_ms = Some(previous.min(since));
                    } else {
                        state.resume_since_ms = Some(since);
                        state.armed = false;
                        state.cursor = None;
                        state.scan_before = None;
                        state.scan_messages.clear();
                        state.scan_newest = None;
                        state.scan_bytes = 0;
                        state.scan_records = 0;
                        state.scan_pages = 0;
                    }
                }
                (space, state)
            })
            .collect();
        if pending_resume.is_some() {
            self.pending_resume_since_ms = None;
        }
        let results = stream::iter(items)
            .map(|(space, state)| async move {
                let (state, outcome) =
                    chat_space_step(client, &space, state, end, deadline, fixed).await;
                (space.as_str().to_owned(), state, outcome)
            })
            .buffer_unordered(TARGET_READ_CONCURRENCY)
            .collect::<Vec<_>>()
            .await;

        let mut matches = Vec::new();
        let mut newest_cursors = Vec::new();
        let mut all_completed = true;
        let mut progress = false;
        let mut retry = false;
        let mut timed_out = false;
        for (id, state, outcome) in results {
            match outcome {
                Ok(ChatSpaceOutcome::Continue) => progress = true,
                Ok(ChatSpaceOutcome::Progress) => progress = true,
                Ok(ChatSpaceOutcome::Ready {
                    mentions,
                    newest,
                    complete,
                }) => {
                    if complete {
                        if let Some(newest) = newest {
                            newest_cursors.push((id.clone(), newest));
                        }
                    } else {
                        progress = true;
                    }
                    matches.extend(mentions);
                }
                Ok(ChatSpaceOutcome::Retry(confirmed)) => {
                    all_completed = false;
                    retry = true;
                    matches.extend(confirmed);
                }
                Ok(ChatSpaceOutcome::TimedOut(confirmed)) => {
                    all_completed = false;
                    timed_out = true;
                    matches.extend(confirmed);
                }
                Ok(ChatSpaceOutcome::Skipped) => all_completed = false,
                Err(error) => return Err(error),
            }
            self.spaces.insert(id, state);
        }
        if !all_completed && space_count > 0 {
            self.rotation =
                (self.rotation + TARGET_READ_CONCURRENCY.min(space_count)) % space_count;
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
    end: Instant,
    deadline: Option<Instant>,
) -> Result<SpaceListStep, CliError> {
    if Instant::now() >= end {
        return Ok(
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                SpaceListStep::TimedOut
            } else {
                SpaceListStep::Retry
            },
        );
    }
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

fn failed_step(state: &mut SpaceState, deadline: Option<Instant>) -> ChatSpaceOutcome {
    let mentions = state.take_scanned_mentions();
    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
        ChatSpaceOutcome::TimedOut(mentions)
    } else {
        ChatSpaceOutcome::Retry(mentions)
    }
}

/// Follow one Space's resumed pagination to completion within the poll's original time
/// budget before aggregating with the other Spaces, so a mention in one Space never
/// finalizes a decision while another Space still has a fast next page to read.
async fn chat_space_step(
    client: &Client,
    space: &SpaceId,
    mut state: SpaceState,
    end: Instant,
    deadline: Option<Instant>,
    fixed: bool,
) -> (SpaceState, Result<ChatSpaceOutcome, CliError>) {
    loop {
        let (next, outcome) =
            chat_space_page_step(client, space, state, end, deadline, fixed).await;
        state = next;
        match outcome {
            Ok(ChatSpaceOutcome::Continue) => {
                if Instant::now() < end {
                    continue;
                }
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    let mentions = state.take_scanned_mentions();
                    return (state, Ok(ChatSpaceOutcome::TimedOut(mentions)));
                }
                return (state, Ok(ChatSpaceOutcome::Progress));
            }
            Ok(ChatSpaceOutcome::Progress) => {
                return (state, Ok(ChatSpaceOutcome::Progress));
            }
            other => return (state, other),
        }
    }
}

async fn chat_space_page_step(
    client: &Client,
    space: &SpaceId,
    mut state: SpaceState,
    end: Instant,
    deadline: Option<Instant>,
    fixed: bool,
) -> (SpaceState, Result<ChatSpaceOutcome, CliError>) {
    if Instant::now() >= end {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            let mentions = state.take_scanned_mentions();
            return (state, Ok(ChatSpaceOutcome::TimedOut(mentions)));
        }
        return (state, Ok(ChatSpaceOutcome::Skipped));
    }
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
            let outcome = failed_step(&mut state, deadline);
            return (state, Ok(outcome));
        }
        Ok(Err(error)) if !fixed && is_not_found(&error) => {
            let outcome = failed_step(&mut state, deadline);
            return (state, Ok(outcome));
        }
        Ok(Err(error)) => return (state, Err(runtime(error))),
        Err(_) => {
            let outcome = failed_step(&mut state, deadline);
            return (state, Ok(outcome));
        }
    };

    if !state.armed {
        state.armed = true;
        state.scan_before = None;
        state.scan_messages.clear();
        state.scan_bytes = 0;
        state.scan_records = 0;
        state.scan_pages = 0;
        state.scan_newest = None;
        state.cursor = page.messages.first().map(space_cursor_of);
        if state.resume_since_ms.is_none() {
            return (
                state,
                Ok(ChatSpaceOutcome::Ready {
                    mentions: Vec::new(),
                    newest: None,
                    complete: true,
                }),
            );
        }
    }

    state.scan_pages = state.scan_pages.saturating_add(1);
    let requested_before = state.scan_before.clone();
    let mut before_current = requested_before.clone();
    let mut reached_older = false;
    for message in page.messages {
        let past_boundary = match state.resume_since_ms {
            Some(since) => message.created_at_ms < since,
            None => state
                .cursor
                .as_ref()
                .is_some_and(|cursor| !is_newer(&message, cursor)),
        };
        if past_boundary {
            reached_older = true;
            break;
        }
        if state.scan_records >= MAX_SCAN_RECORDS {
            state.scan_before = before_current;
            if !state.scan_messages.is_empty() {
                let mentions = state.take_scanned_mentions();
                state.reset_scan_batch();
                return (
                    state,
                    Ok(ChatSpaceOutcome::Ready {
                        mentions,
                        newest: None,
                        complete: false,
                    }),
                );
            }
            state.reset_scan_batch();
            return (state, Ok(ChatSpaceOutcome::Progress));
        }
        let matches_owner = mentions_owner_or_admin(&message);
        let bytes = retained_message_bytes(&message);
        if matches_owner
            && !state.scan_messages.is_empty()
            && (state.scan_messages.len() >= MAX_SCAN_MATCHES
                || state.scan_bytes.saturating_add(bytes) > MAX_SCAN_BYTES)
        {
            state.scan_before = before_current;
            let mentions = state.take_scanned_mentions();
            state.reset_scan_batch();
            return (
                state,
                Ok(ChatSpaceOutcome::Ready {
                    mentions,
                    newest: None,
                    complete: false,
                }),
            );
        }

        state.scan_records = state.scan_records.saturating_add(1);
        let cursor = space_cursor_of(&message);
        if state.scan_newest.is_none() {
            state.scan_newest = Some(cursor.clone());
        }
        before_current = Some(cursor.encode());
        if matches_owner {
            state.scan_bytes = state.scan_bytes.saturating_add(bytes);
            state.scan_messages.push(message);
            if state.scan_messages.len() >= MAX_SCAN_MATCHES {
                state.scan_before = before_current;
                let mentions = state.take_scanned_mentions();
                state.reset_scan_batch();
                return (
                    state,
                    Ok(ChatSpaceOutcome::Ready {
                        mentions,
                        newest: None,
                        complete: false,
                    }),
                );
            }
        }
    }
    let repeated_cursor = match (&state.scan_before, &page.next_cursor) {
        (Some(current), Some(next)) => current == next,
        _ => false,
    };
    if reached_older || page.next_cursor.is_none() || repeated_cursor {
        state.finish_scan();
        let mentions = std::mem::take(&mut state.scan_messages);
        let newest = state.cursor.clone();
        return (
            state,
            Ok(ChatSpaceOutcome::Ready {
                mentions,
                newest,
                complete: true,
            }),
        );
    }
    state.scan_before = page.next_cursor;
    if state.scan_pages >= MAX_SCAN_PAGES || state.scan_records >= MAX_SCAN_RECORDS {
        if !state.scan_messages.is_empty() {
            let mentions = state.take_scanned_mentions();
            state.reset_scan_batch();
            return (
                state,
                Ok(ChatSpaceOutcome::Ready {
                    mentions,
                    newest: None,
                    complete: false,
                }),
            );
        }
        state.reset_scan_batch();
        return (state, Ok(ChatSpaceOutcome::Progress));
    }
    (state, Ok(ChatSpaceOutcome::Continue))
}

fn retained_message_bytes(message: &SpaceMessage) -> usize {
    let mentions: usize = message.mentions.iter().map(|mention| mention.len()).sum();
    message
        .markdown
        .len()
        .saturating_add(mentions)
        .saturating_add(128)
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
    protocol::mentions_owner_or_admin(message)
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
    fn a_further_resume_hint_keeps_in_progress_chat_page_state() {
        let mut watch = ChatWatch::new(None);
        watch.spaces.insert(
            "myrlet".to_owned(),
            SpaceState {
                armed: true,
                cursor: Some(SpaceMessageCursor {
                    created_at_ms: 200,
                    id: "msg_00000000000000000000000000000002".to_owned(),
                }),
                scan_before: Some("page-two-cursor".to_owned()),
                scan_messages: vec![message(&["owner"])],
                scan_newest: None,
                scan_bytes: 0,
                scan_records: 0,
                scan_pages: 0,
                resume_since_ms: Some(100),
            },
        );
        watch.resume_from_ms(50);
        let state = watch.spaces.get("myrlet").unwrap();
        assert_eq!(state.resume_since_ms, Some(50));
        assert_eq!(state.scan_before.as_deref(), Some("page-two-cursor"));
        assert_eq!(state.scan_messages.len(), 1);
        assert!(watch.has_pending_resume());
    }
}
