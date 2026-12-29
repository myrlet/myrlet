//! Inbox and Space Chat attention scan.
//!
//! A deadline may end the watch only between scans. An open multi-page walk must
//! finish: the tool arguments have no resume cursor, so the next call would
//! re-baseline at the head and drop every unpaged mention.

use std::collections::{HashMap, HashSet};

use protocol::{
    is_inbox_attention, mentions_owner_or_admin, InboxCursor, SnapshotWorker, SpaceId,
    SpaceMessageCursor, TaskId, TaskStatus, WatchChatMention, WatchDecision, WatchInboxMessage,
    WatchTerminal, WatchWorkerTracker, MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT,
};

use super::super::{scoped_coordinator, store};
use crate::state::HubState;

pub(super) enum AttentionStep {
    /// The open scan has another page. The permit is released before it is read.
    Continue,
    /// The scan is caught up and no new signal was observed.
    Idle,
    Ready(Box<WatchDecision>),
}

pub(super) fn deadline_stops_scan(scan_in_flight: bool, expired: bool) -> bool {
    expired && !scan_in_flight
}

type Position = (i64, String);

#[derive(Default)]
struct Scan {
    inbox_resume: Option<String>,
    inbox_newest: Option<Position>,
    inbox_finished: bool,
    spaces: Vec<SpaceId>,
    index: usize,
    before: Option<SpaceMessageCursor>,
    chat_newest: HashMap<String, Position>,
    messages: Vec<WatchInboxMessage>,
    mentions: Vec<WatchChatMention>,
    terminals: Vec<WatchTerminal>,
    workers: Vec<protocol::WatchWorkerEvent>,
}

pub(super) struct AttentionWatcher {
    space: Option<SpaceId>,
    inbox_baseline: Option<Position>,
    failed: HashSet<TaskId>,
    workers: WatchWorkerTracker,
    chat_baselines: HashMap<String, Position>,
    scan: Option<Scan>,
}

impl AttentionWatcher {
    pub(super) async fn baseline(state: &HubState, space: Option<SpaceId>) -> Result<Self, String> {
        let inbox = store(state.store.inbox_list(scoped_coordinator()?, 1, None).await)?;
        let inbox_baseline = inbox
            .messages
            .first()
            .map(|message| (message.created_at_ms, message.id.clone()));
        let failed = store(state.store.failed_task_ids().await)?;
        let mut workers = WatchWorkerTracker::new();
        workers.arm(&worker_snapshots(state).await?);
        let mut chat_baselines = HashMap::new();
        for space_id in tracked_spaces(state, space.as_ref()).await? {
            if let Some(newest) = newest_space_message(state, &space_id).await? {
                chat_baselines.insert(space_id.as_str().to_owned(), newest);
            }
        }
        Ok(Self {
            space,
            inbox_baseline,
            failed,
            workers,
            chat_baselines,
            scan: None,
        })
    }

    /// Read at most one Inbox page and one Space Chat page, then either continue the
    /// same scan or publish the signals it confirmed.
    pub(super) async fn step(&mut self, state: &HubState) -> Result<AttentionStep, String> {
        let scan = match &mut self.scan {
            Some(scan) => scan,
            None => self.scan.insert(Scan {
                spaces: tracked_spaces(state, self.space.as_ref()).await?,
                ..Scan::default()
            }),
        };
        let current_failed = store(state.store.failed_task_ids().await)?;
        for id in current_failed.difference(&self.failed) {
            scan.terminals
                .push(WatchTerminal::task(id.to_string(), TaskStatus::Failed));
        }
        self.failed = current_failed;
        scan.workers
            .extend(self.workers.observe(&worker_snapshots(state).await?));

        if !scan.inbox_finished {
            scan.read_inbox_page(state, self.inbox_baseline.as_ref())
                .await?;
        }
        if let Some(space) = scan.spaces.get(scan.index).cloned() {
            let baseline = self.chat_baselines.get(space.as_str());
            scan.read_chat_page(state, space, baseline).await?;
        }
        if !scan.inbox_finished || scan.index < scan.spaces.len() {
            return Ok(AttentionStep::Continue);
        }

        let decision = scan.take_decision(scan.inbox_newest.as_ref().map(encode_inbox_position));
        self.inbox_baseline = self.inbox_baseline.take().max(scan.inbox_newest.take());
        for (space, newest) in scan.chat_newest.drain() {
            if self
                .chat_baselines
                .get(&space)
                .is_none_or(|previous| newest > *previous)
            {
                self.chat_baselines.insert(space, newest);
            }
        }
        self.scan = None;
        Ok(match decision {
            Some(decision) => AttentionStep::Ready(Box::new(decision)),
            None => AttentionStep::Idle,
        })
    }

    pub(super) fn scan_in_flight(&self) -> bool {
        self.scan.is_some()
    }

    pub(super) fn deadline_decision(&mut self) -> WatchDecision {
        let Some(scan) = &mut self.scan else {
            return WatchDecision::timeout(Vec::new());
        };
        // A partial walk can only report the last fully covered Inbox position.
        let position = if scan.inbox_finished {
            &scan.inbox_newest
        } else {
            &self.inbox_baseline
        };
        let cursor = position.as_ref().map(encode_inbox_position);
        scan.take_decision(cursor.clone()).unwrap_or_else(|| {
            WatchDecision::timeout(Vec::new())
                .with_inbox_cursor(cursor.filter(|_| !scan.inbox_finished))
        })
    }
}

impl Scan {
    fn take_decision(&mut self, cursor: Option<String>) -> Option<WatchDecision> {
        if self.messages.is_empty()
            && self.mentions.is_empty()
            && self.terminals.is_empty()
            && self.workers.is_empty()
        {
            return None;
        }
        let cursor = cursor.filter(|_| !self.messages.is_empty());
        Some(WatchDecision::matched_attention(
            std::mem::take(&mut self.terminals),
            std::mem::take(&mut self.messages),
            cursor,
            std::mem::take(&mut self.mentions),
            std::mem::take(&mut self.workers),
        ))
    }

    async fn read_inbox_page(
        &mut self,
        state: &HubState,
        baseline: Option<&Position>,
    ) -> Result<(), String> {
        let decoded = self
            .inbox_resume
            .as_deref()
            .map(|raw| {
                InboxCursor::decode(raw)
                    .ok_or_else(|| "the Hub returned a malformed Inbox cursor".to_owned())
            })
            .transpose()?;
        let page = store(
            state
                .store
                .inbox_list(scoped_coordinator()?, MAX_INBOX_LIMIT, decoded)
                .await,
        )?;
        if self.inbox_newest.is_none() {
            self.inbox_newest = page
                .messages
                .first()
                .map(|message| (message.created_at_ms, message.id.clone()));
        }
        for message in page.messages {
            if at_or_before(message.created_at_ms, &message.id, baseline) {
                self.inbox_finished = true;
                return Ok(());
            }
            if is_inbox_attention(&message) {
                self.messages.push(message.into());
            }
        }
        self.inbox_finished = page.next_cursor.is_none() || page.next_cursor == self.inbox_resume;
        self.inbox_resume = page.next_cursor;
        Ok(())
    }

    async fn read_chat_page(
        &mut self,
        state: &HubState,
        space: SpaceId,
        baseline: Option<&Position>,
    ) -> Result<(), String> {
        let page = store(
            state
                .store
                .space_message_list(
                    scoped_coordinator()?,
                    space.clone(),
                    MAX_SPACE_MESSAGE_LIMIT,
                    self.before.clone(),
                )
                .await,
        )?;
        if let (None, Some(first)) = (&self.before, page.messages.first()) {
            self.chat_newest.insert(
                space.as_str().to_owned(),
                (first.created_at_ms, first.id.clone()),
            );
        }
        let mut next = page.next_cursor;
        for message in page.messages {
            if at_or_before(message.created_at_ms, &message.id, baseline) {
                next = None;
                break;
            }
            if mentions_owner_or_admin(&message) {
                self.mentions.push(message.into());
            }
        }
        if let Some(raw) = next.filter(|raw| {
            self.before
                .as_ref()
                .is_none_or(|current| current.encode() != *raw)
        }) {
            self.before = Some(
                SpaceMessageCursor::decode(&raw)
                    .ok_or_else(|| "the Hub returned a malformed Space Chat cursor".to_owned())?,
            );
        } else {
            self.index += 1;
            self.before = None;
        }
        Ok(())
    }
}

fn at_or_before(created: i64, id: &str, baseline: Option<&Position>) -> bool {
    baseline.is_some_and(|(time, key)| (created, id) <= (*time, key.as_str()))
}

fn encode_inbox_position((created_at_ms, id): &Position) -> String {
    InboxCursor {
        created_at_ms: *created_at_ms,
        id: id.clone(),
    }
    .encode()
}

pub(super) async fn worker_snapshots(state: &HubState) -> Result<Vec<SnapshotWorker>, String> {
    store(
        state
            .store
            .list_workers(state.online_map(), state.metrics.all())
            .await,
    )
}

async fn tracked_spaces(state: &HubState, fixed: Option<&SpaceId>) -> Result<Vec<SpaceId>, String> {
    if let Some(space) = fixed {
        return Ok(vec![space.clone()]);
    }
    let spaces = store(state.store.list_spaces().await)?;
    Ok(spaces.spaces.into_iter().map(|space| space.id).collect())
}

async fn newest_space_message(
    state: &HubState,
    space: &SpaceId,
) -> Result<Option<Position>, String> {
    let page = store(
        state
            .store
            .space_message_list(scoped_coordinator()?, space.clone(), 1, None)
            .await,
    )?;
    Ok(page
        .messages
        .first()
        .map(|message| (message.created_at_ms, message.id.clone())))
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
