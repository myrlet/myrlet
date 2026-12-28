//! Inbox and Space Chat attention scan.
//!
//! A deadline may end the watch only between scans. An open multi-page walk must
//! finish: the tool arguments have no resume cursor, so the next call would
//! re-baseline at the head and drop every unpaged mention.

use std::collections::{HashMap, HashSet};

use protocol::{
    is_inbox_attention, mentions_owner_or_admin, InboxCursor, InboxMessage, SnapshotWorker,
    SpaceId, SpaceMessage, SpaceMessageCursor, TaskId, TaskStatus, WatchChatMention, WatchDecision,
    WatchInboxMessage, WatchTerminal, WatchWorkerTracker, MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT,
};

use super::super::store;
use crate::state::HubState;

pub(super) enum AttentionStep {
    /// The open scan has another page. The permit is released before it is read.
    Continue,
    /// The scan is caught up and no new signal was observed.
    Idle,
    Ready(Box<WatchDecision>),
}

/// A deadline may end the watch only between scans. An open multi-page walk must
/// finish: the tool arguments have no resume cursor, so the next call would
/// re-baseline at the head and drop every unpaged mention.
pub(super) fn deadline_stops_scan(scan_in_flight: bool, expired: bool) -> bool {
    expired && !scan_in_flight
}

struct InboxScan {
    resume: Option<String>,
    newest: Option<(i64, String)>,
    pending: Vec<InboxMessage>,
    finished: bool,
}

struct ChatScan {
    spaces: Vec<SpaceId>,
    index: usize,
    before: Option<SpaceMessageCursor>,
    newest: HashMap<String, (i64, String)>,
    pending: Vec<WatchChatMention>,
}

pub(super) struct AttentionWatcher {
    space: Option<SpaceId>,
    inbox_baseline: Option<(i64, String)>,
    failed: HashSet<TaskId>,
    workers: WatchWorkerTracker,
    chat_baselines: HashMap<String, Option<(i64, String)>>,
    inbox_scan: Option<InboxScan>,
    chat_scan: Option<ChatScan>,
    pending_terminals: Vec<WatchTerminal>,
    pending_workers: Vec<protocol::WatchWorkerEvent>,
}

impl AttentionWatcher {
    pub(super) async fn baseline(state: &HubState, space: Option<SpaceId>) -> Result<Self, String> {
        let inbox = store(
            state
                .store
                .inbox_list(super::super::coordinator(), 1, None)
                .await,
        )?;
        let inbox_baseline = inbox
            .messages
            .first()
            .map(|message| (message.created_at_ms, message.id.clone()));
        let failed = store(state.store.failed_task_ids().await)?;
        let mut workers = WatchWorkerTracker::new();
        workers.arm(&worker_snapshots(state).await?);
        let mut chat_baselines = HashMap::new();
        for space_id in tracked_spaces(state, space.as_ref()).await? {
            let newest = newest_space_message(state, &space_id).await?;
            chat_baselines.insert(space_id.as_str().to_owned(), newest);
        }
        Ok(Self {
            space,
            inbox_baseline,
            failed,
            workers,
            chat_baselines,
            inbox_scan: None,
            chat_scan: None,
            pending_terminals: Vec::new(),
            pending_workers: Vec::new(),
        })
    }

    /// Read at most one Inbox page and one Space Chat page, then either continue the
    /// same scan or publish the signals it confirmed.
    pub(super) async fn step(&mut self, state: &HubState) -> Result<AttentionStep, String> {
        self.observe_side_signals(state).await?;
        if self.inbox_scan.is_none() && self.chat_scan.is_none() {
            self.begin_scans(state).await?;
        }
        if self.inbox_scan.as_ref().is_some_and(|scan| !scan.finished) {
            self.read_inbox_page(state).await?;
        }
        if self
            .chat_scan
            .as_ref()
            .is_some_and(|scan| scan.index < scan.spaces.len())
        {
            self.read_chat_page(state).await?;
        }
        let inbox_done = self.inbox_scan.as_ref().is_some_and(|scan| scan.finished);
        let chat_done = self
            .chat_scan
            .as_ref()
            .is_some_and(|scan| scan.index >= scan.spaces.len());
        if inbox_done && chat_done {
            return self.finish_cycle();
        }
        Ok(AttentionStep::Continue)
    }

    /// Whether an Inbox or Space Chat page walk is still open.
    pub(super) fn scan_in_flight(&self) -> bool {
        self.inbox_scan.as_ref().is_some_and(|scan| !scan.finished)
            || self
                .chat_scan
                .as_ref()
                .is_some_and(|scan| scan.index < scan.spaces.len())
    }

    /// Deadline projection used when no scan is in flight.
    ///
    /// Confirmed rows are returned. A still-open scan keeps the original Inbox
    /// cursor so the unscanned tail is not reported as covered; the watch loop
    /// does not use that path and finishes the walk instead.
    pub(super) fn deadline_decision(&mut self) -> WatchDecision {
        let inbox_open = self.inbox_scan.as_ref().is_some_and(|scan| !scan.finished);
        let messages: Vec<WatchInboxMessage> = self
            .inbox_scan
            .as_mut()
            .map(|scan| std::mem::take(&mut scan.pending))
            .unwrap_or_default()
            .into_iter()
            .map(WatchInboxMessage::from)
            .collect();
        let chat_mentions = self
            .chat_scan
            .as_mut()
            .map(|scan| std::mem::take(&mut scan.pending))
            .unwrap_or_default();
        let terminal = std::mem::take(&mut self.pending_terminals);
        let workers = std::mem::take(&mut self.pending_workers);
        let cursor = if inbox_open {
            encode_inbox_position(self.inbox_baseline.as_ref())
        } else {
            encode_inbox_position(
                self.inbox_scan
                    .as_ref()
                    .and_then(|scan| scan.newest.as_ref()),
            )
        };
        if messages.is_empty()
            && chat_mentions.is_empty()
            && terminal.is_empty()
            && workers.is_empty()
        {
            return WatchDecision::timeout(Vec::new())
                .with_inbox_cursor(cursor.filter(|_| inbox_open));
        }
        let inbox_cursor = if messages.is_empty() {
            None
        } else if inbox_open {
            encode_inbox_position(self.inbox_baseline.as_ref())
        } else {
            cursor
        };
        WatchDecision::matched_attention(terminal, messages, inbox_cursor, chat_mentions, workers)
    }

    async fn observe_side_signals(&mut self, state: &HubState) -> Result<(), String> {
        let current_failed = store(state.store.failed_task_ids().await)?;
        for id in &current_failed {
            if !self.failed.contains(id) {
                self.pending_terminals
                    .push(WatchTerminal::task(id.to_string(), TaskStatus::Failed));
            }
        }
        self.failed = current_failed;
        self.pending_workers
            .extend(self.workers.observe(&worker_snapshots(state).await?));
        Ok(())
    }

    async fn begin_scans(&mut self, state: &HubState) -> Result<(), String> {
        let spaces = match &self.space {
            Some(space) => vec![space.clone()],
            None => tracked_spaces(state, None).await?,
        };
        self.inbox_scan = Some(InboxScan {
            resume: None,
            newest: None,
            pending: Vec::new(),
            finished: false,
        });
        self.chat_scan = Some(ChatScan {
            spaces,
            index: 0,
            before: None,
            newest: HashMap::new(),
            pending: Vec::new(),
        });
        Ok(())
    }

    async fn read_inbox_page(&mut self, state: &HubState) -> Result<(), String> {
        let resume = self
            .inbox_scan
            .as_ref()
            .and_then(|scan| scan.resume.clone());
        let decoded = resume
            .as_deref()
            .map(|raw| {
                InboxCursor::decode(raw)
                    .ok_or_else(|| "the Hub returned a malformed Inbox cursor".to_owned())
            })
            .transpose()?;
        let page = store(
            state
                .store
                .inbox_list(super::super::coordinator(), MAX_INBOX_LIMIT, decoded)
                .await,
        )?;
        let baseline = self.inbox_baseline.clone();
        let scan = self
            .inbox_scan
            .as_mut()
            .ok_or_else(|| "inbox scan is not open".to_owned())?;
        if scan.newest.is_none() {
            scan.newest = page
                .messages
                .first()
                .map(|message| (message.created_at_ms, message.id.clone()));
        }
        let mut reached_baseline = false;
        for message in page.messages {
            if baseline.as_ref().is_some_and(|(created, id)| {
                (message.created_at_ms, message.id.as_str()) <= (*created, id.as_str())
            }) {
                reached_baseline = true;
                break;
            }
            if is_inbox_attention(&message) {
                scan.pending.push(message);
            }
        }
        let repeated = page
            .next_cursor
            .as_ref()
            .is_some_and(|next| resume.as_deref() == Some(next.as_str()));
        if reached_baseline || page.next_cursor.is_none() || repeated {
            scan.finished = true;
        } else {
            scan.resume = page.next_cursor;
        }
        Ok(())
    }

    async fn read_chat_page(&mut self, state: &HubState) -> Result<(), String> {
        let (space_id, before) = {
            let scan = self
                .chat_scan
                .as_ref()
                .ok_or_else(|| "chat scan is not open".to_owned())?;
            let space_id = scan.spaces[scan.index].clone();
            (space_id, scan.before.clone())
        };
        let page = store(
            state
                .store
                .space_message_list(
                    super::super::coordinator(),
                    space_id.clone(),
                    MAX_SPACE_MESSAGE_LIMIT,
                    before.clone(),
                )
                .await,
        )?;
        let key = space_id.as_str().to_owned();
        let baseline = self
            .chat_baselines
            .get(&key)
            .and_then(Option::as_ref)
            .cloned();
        let scan = self
            .chat_scan
            .as_mut()
            .ok_or_else(|| "chat scan is not open".to_owned())?;
        if before.is_none() {
            if let Some(message) = page.messages.first() {
                scan.newest
                    .insert(key, (message.created_at_ms, message.id.clone()));
            }
        }
        let mut reached_baseline = false;
        for message in &page.messages {
            if !is_newer_space_message(message, baseline.as_ref()) {
                reached_baseline = true;
                break;
            }
            if mentions_owner_or_admin(message) {
                scan.pending.push(WatchChatMention::from(message.clone()));
            }
        }
        let repeated = page.next_cursor.as_ref().is_some_and(|next| {
            before
                .as_ref()
                .is_some_and(|current| current.encode() == *next)
        });
        if reached_baseline || page.next_cursor.is_none() || repeated {
            scan.index += 1;
            scan.before = None;
            return Ok(());
        }
        let raw = page
            .next_cursor
            .as_deref()
            .ok_or_else(|| "the Hub returned a malformed Space Chat cursor".to_owned())?;
        let next = SpaceMessageCursor::decode(raw)
            .ok_or_else(|| "the Hub returned a malformed Space Chat cursor".to_owned())?;
        scan.before = Some(next);
        Ok(())
    }

    fn finish_cycle(&mut self) -> Result<AttentionStep, String> {
        let inbox = self
            .inbox_scan
            .take()
            .ok_or_else(|| "inbox scan is not open".to_owned())?;
        let chat = self
            .chat_scan
            .take()
            .ok_or_else(|| "chat scan is not open".to_owned())?;
        if let Some(newest) = inbox.newest.clone() {
            if self.inbox_baseline.as_ref().is_none_or(|baseline| {
                (newest.0, newest.1.as_str()) > (baseline.0, baseline.1.as_str())
            }) {
                self.inbox_baseline = Some(newest);
            }
        }
        commit_chat_baselines(&mut self.chat_baselines, &chat);
        let messages: Vec<WatchInboxMessage> = inbox
            .pending
            .into_iter()
            .map(WatchInboxMessage::from)
            .collect();
        let inbox_cursor = (!messages.is_empty())
            .then(|| encode_inbox_position(inbox.newest.as_ref()))
            .flatten();
        let terminal = std::mem::take(&mut self.pending_terminals);
        let workers = std::mem::take(&mut self.pending_workers);
        if messages.is_empty()
            && terminal.is_empty()
            && workers.is_empty()
            && chat.pending.is_empty()
        {
            return Ok(AttentionStep::Idle);
        }
        Ok(AttentionStep::Ready(Box::new(
            WatchDecision::matched_attention(
                terminal,
                messages,
                inbox_cursor,
                chat.pending,
                workers,
            ),
        )))
    }
}

fn encode_inbox_position(position: Option<&(i64, String)>) -> Option<String> {
    position.map(|(created_at_ms, id)| {
        InboxCursor {
            created_at_ms: *created_at_ms,
            id: id.clone(),
        }
        .encode()
    })
}

fn commit_chat_baselines(baselines: &mut HashMap<String, Option<(i64, String)>>, chat: &ChatScan) {
    for space in &chat.spaces {
        let key = space.as_str();
        let Some(newest) = chat.newest.get(key) else {
            continue;
        };
        let previous = baselines.get(key).and_then(Option::as_ref);
        if previous.is_none_or(|baseline| {
            (newest.0, newest.1.as_str()) > (baseline.0, baseline.1.as_str())
        }) {
            baselines.insert(key.to_owned(), Some(newest.clone()));
        }
    }
}

fn is_newer_space_message(message: &SpaceMessage, baseline: Option<&(i64, String)>) -> bool {
    baseline.is_none_or(|baseline| {
        (message.created_at_ms, message.id.as_str()) > (baseline.0, baseline.1.as_str())
    })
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
) -> Result<Option<(i64, String)>, String> {
    let page = store(
        state
            .store
            .space_message_list(super::super::coordinator(), space.clone(), 1, None)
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
