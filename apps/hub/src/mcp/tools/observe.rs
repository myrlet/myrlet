//! Attention watch, stats, Worker, and Role observation MCP tools.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use protocol::{
    build_owner_brief, is_inbox_attention, mentions_owner_or_admin, Document, DocumentSlot,
    EmptyArgs, InboxCursor, InboxMessage, OwnerBriefArgs, OwnerBriefInboxScan, OwnerBriefInboxStep,
    SnapshotWorker, SpaceId, SpaceMessage, TaskId, TaskState, TaskStatus, WatchAttentionArgs,
    WatchChatMention, WatchDecision, WatchInboxMessage, WatchTerminal, WatchWorkerTracker,
    WorkerListResponse, MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT, OWNER_BRIEF_INBOX_TIME_BUDGET_MS,
};
use tokio::time::Instant;

use super::{api, store, text};
use crate::state::{now_ms, HubState};

pub(super) async fn watch_attention(
    state: &HubState,
    args: Result<WatchAttentionArgs, String>,
) -> Result<String, String> {
    let (space, timeout) = args?.into_parts()?;
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut shutdown = state.shutdown_signal();
    let mut watcher = AttentionWatcher::baseline(state, space).await?;
    loop {
        if state.is_shutting_down() {
            return Err("the Hub is shutting down".to_owned());
        }
        if let Some(decision) = watcher.poll(state).await? {
            return text(&decision);
        }
        if Instant::now() >= deadline {
            return text(&WatchDecision::timeout(Vec::new()));
        }
        let next = (Instant::now() + Duration::from_secs(1)).min(deadline);
        tokio::select! {
            _ = tokio::time::sleep_until(next) => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return Err("the Hub is shutting down".to_owned());
                }
            }
        }
    }
}

struct AttentionWatcher {
    space: Option<SpaceId>,
    inbox_baseline: Option<(i64, String)>,
    failed: HashSet<TaskId>,
    workers: WatchWorkerTracker,
    chat_baselines: HashMap<String, Option<(i64, String)>>,
}

impl AttentionWatcher {
    async fn baseline(state: &HubState, space: Option<SpaceId>) -> Result<Self, String> {
        let inbox = store(state.store.inbox_list(super::coordinator(), 1, None).await)?;
        let inbox_baseline = inbox
            .messages
            .first()
            .map(|message| (message.created_at_ms, message.id.clone()));
        let failed = failed_ids(state).await?;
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
        })
    }

    async fn poll(&mut self, state: &HubState) -> Result<Option<WatchDecision>, String> {
        let mut messages: Vec<WatchInboxMessage> = Vec::new();
        let mut inbox_cursor = None;

        let inbox = store(state.store.inbox_list(super::coordinator(), 50, None).await)?;
        let newest_inbox = inbox
            .messages
            .first()
            .map(|message| (message.created_at_ms, message.id.clone()));
        for message in inbox
            .messages
            .into_iter()
            .filter(|message| is_inbox_attention(message) && self.is_new_inbox(message))
        {
            inbox_cursor = Some(
                InboxCursor {
                    created_at_ms: message.created_at_ms,
                    id: message.id.clone(),
                }
                .encode(),
            );
            messages.push(WatchInboxMessage::from(message));
        }
        if let Some((created, id)) = newest_inbox {
            if self
                .inbox_baseline
                .as_ref()
                .is_none_or(|baseline| (created, id.as_str()) > (baseline.0, baseline.1.as_str()))
            {
                self.inbox_baseline = Some((created, id));
            }
        }

        let current_failed = failed_ids(state).await?;
        let terminals: Vec<WatchTerminal> = current_failed
            .iter()
            .filter(|id| !self.failed.contains(*id))
            .map(|id| WatchTerminal::task(id.to_string(), TaskState::Execution(TaskStatus::Failed)))
            .collect();
        self.failed = current_failed;

        let worker_events = self.workers.observe(&worker_snapshots(state).await?);
        let chat_mentions = self.poll_chat(state).await?;

        if messages.is_empty()
            && terminals.is_empty()
            && worker_events.is_empty()
            && chat_mentions.is_empty()
        {
            return Ok(None);
        }
        Ok(Some(WatchDecision::matched_attention(
            terminals,
            messages,
            inbox_cursor,
            chat_mentions,
            worker_events,
        )))
    }

    fn is_new_inbox(&self, message: &InboxMessage) -> bool {
        match &self.inbox_baseline {
            Some((created, id)) => {
                (message.created_at_ms, message.id.as_str()) > (*created, id.as_str())
            }
            None => true,
        }
    }

    async fn poll_chat(&mut self, state: &HubState) -> Result<Vec<WatchChatMention>, String> {
        let spaces = match &self.space {
            Some(space) => vec![space.clone()],
            None => tracked_spaces(state, None).await?,
        };
        let mut mentions = Vec::new();
        for space_id in spaces {
            let key = space_id.as_str().to_owned();
            let baseline = self.chat_baselines.get(&key).cloned().flatten();
            let page = store(
                state
                    .store
                    .space_message_list(super::coordinator(), space_id.clone(), 50, None)
                    .await,
            )?;
            let newest = page
                .messages
                .first()
                .map(|message| (message.created_at_ms, message.id.clone()));
            for message in &page.messages {
                if is_newer_space_message(message, baseline.as_ref())
                    && mentions_owner_or_admin(message)
                {
                    mentions.push(WatchChatMention::from(message.clone()));
                }
            }
            if let Some(newest) = newest {
                if baseline.as_ref().is_none_or(|baseline| {
                    (newest.0, newest.1.as_str()) > (baseline.0, baseline.1.as_str())
                }) {
                    self.chat_baselines.insert(key, Some(newest));
                }
            }
        }
        Ok(mentions)
    }
}

fn is_newer_space_message(message: &SpaceMessage, baseline: Option<&(i64, String)>) -> bool {
    baseline.is_none_or(|baseline| {
        (message.created_at_ms, message.id.as_str()) > (baseline.0, baseline.1.as_str())
    })
}

async fn failed_ids(state: &HubState) -> Result<HashSet<TaskId>, String> {
    let page = store(
        state
            .store
            .list_tasks(protocol::TaskListQuery {
                status: Some(TaskStatus::Failed),
                limit: Some(2_000),
                archived: protocol::TaskArchiveFilter::Include,
                ..Default::default()
            })
            .await,
    )?;
    Ok(page.tasks.into_iter().map(|task| task.id).collect())
}

async fn worker_snapshots(state: &HubState) -> Result<Vec<SnapshotWorker>, String> {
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
            .space_message_list(super::coordinator(), space.clone(), 1, None)
            .await,
    )?;
    Ok(page
        .messages
        .first()
        .map(|message| (message.created_at_ms, message.id.clone())))
}

pub(super) async fn stats(
    state: &HubState,
    args: Result<EmptyArgs, String>,
) -> Result<String, String> {
    let _ = args?;
    let overview = store(state.store.stats(state.online_map(), now_ms()).await)?;
    text(&overview)
}

pub(super) async fn list_workers(
    state: &HubState,
    args: Result<EmptyArgs, String>,
) -> Result<String, String> {
    let _ = args?;
    let workers = worker_snapshots(state).await?;
    text(&WorkerListResponse { workers })
}

pub(super) async fn list_roles(
    state: &HubState,
    args: Result<EmptyArgs, String>,
) -> Result<String, String> {
    let _ = args?;
    let roles = store(state.store.list_roles().await)?;
    text(&roles)
}

pub(super) async fn owner_brief(
    state: &HubState,
    args: Result<OwnerBriefArgs, String>,
) -> Result<String, String> {
    let inbox_cursor = args?.into_cursor()?;
    let snapshot = crate::http::events::snapshot_read(state)
        .await
        .map_err(api)?;
    let spaces = store(state.store.list_spaces().await)?;

    let mut inbox = OwnerBriefInboxScan::new();
    let mut inbox_cursor = inbox_cursor;
    let mut inbox_cursor_text = inbox_cursor.as_ref().map(InboxCursor::encode);
    let started = Instant::now();
    let mut first_page = true;
    loop {
        if !first_page
            && started.elapsed() >= Duration::from_millis(OWNER_BRIEF_INBOX_TIME_BUDGET_MS)
        {
            inbox.stop_with_cursor(inbox_cursor_text);
            break;
        }
        first_page = false;
        let page = store(
            state
                .store
                .inbox_list(super::coordinator(), MAX_INBOX_LIMIT, inbox_cursor)
                .await,
        )?;
        let next_cursor_text = page.next_cursor;
        let next_cursor = next_cursor_text
            .as_deref()
            .map(|cursor| {
                InboxCursor::decode(cursor)
                    .ok_or_else(|| "the Hub returned a malformed Inbox cursor".to_owned())
            })
            .transpose()?;
        match inbox.ingest_page(
            inbox_cursor_text.as_deref(),
            page.messages,
            next_cursor_text.clone(),
        ) {
            OwnerBriefInboxStep::Continue => {
                let Some(next_cursor) = next_cursor else {
                    break;
                };
                inbox_cursor = Some(next_cursor);
                inbox_cursor_text = next_cursor_text;
            }
            OwnerBriefInboxStep::Done | OwnerBriefInboxStep::Truncated => break,
        }
    }
    let pending_inbox = inbox.finish();

    let mut documents: Vec<Document> = Vec::with_capacity(spaces.spaces.len() * 2);
    let mut space_messages: Vec<SpaceMessage> = Vec::new();
    for space in &spaces.spaces {
        for slot in [
            DocumentSlot::SpaceMemory(space.id.clone()),
            DocumentSlot::SpaceBoard(space.id.clone()),
        ] {
            documents.push(store(
                state
                    .store
                    .get_document(slot.id(), super::coordinator())
                    .await,
            )?);
        }
        let page = store(
            state
                .store
                .space_message_list(
                    super::coordinator(),
                    space.id.clone(),
                    MAX_SPACE_MESSAGE_LIMIT,
                    None,
                )
                .await,
        )?;
        space_messages.extend(page.messages);
    }

    let brief = build_owner_brief(
        snapshot.generated_at_ms,
        &snapshot,
        &spaces.spaces,
        &documents,
        &space_messages,
        pending_inbox,
    );
    text(&brief)
}
