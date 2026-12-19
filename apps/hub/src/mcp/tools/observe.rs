//! Attention watch, stats, Worker, and Role observation MCP tools.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use protocol::{
    InboxCursor, InboxMessage, SnapshotWorker, SpaceId, TaskId, TaskStatus, WorkerApprovalStatus,
    WorkerId, WorkerListResponse,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::time::Instant;

use super::{parse_space, store, text};
use crate::state::{now_ms, HubState};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct WatchAttentionArgs {
    space_id: Option<String>,
    timeout_seconds: Option<u64>,
}

pub(super) async fn watch_attention(
    state: &HubState,
    args: Result<WatchAttentionArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let space = args.space_id.as_deref().map(parse_space).transpose()?;
    let timeout = args.timeout_seconds.unwrap_or(300);
    if !(1..=86_400).contains(&timeout) {
        return Err(format!(
            "timeout_seconds must be between 1 and 86400, got {timeout}"
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut watcher = AttentionWatcher::baseline(state, space).await?;
    loop {
        if let Some(decision) = watcher.poll(state).await? {
            return text(&decision);
        }
        if Instant::now() >= deadline {
            return text(&json!({"outcome": "timeout", "terminal": [], "remaining": []}));
        }
        tokio::time::sleep_until((Instant::now() + Duration::from_secs(1)).min(deadline)).await;
    }
}

#[derive(Clone, Copy)]
struct WorkerBaseline {
    online: bool,
    revoked: bool,
    approval: WorkerApprovalStatus,
}

impl From<&SnapshotWorker> for WorkerBaseline {
    fn from(worker: &SnapshotWorker) -> Self {
        Self {
            online: worker.online,
            revoked: worker.revoked,
            approval: worker.approval,
        }
    }
}

struct AttentionWatcher {
    space: Option<SpaceId>,
    inbox_baseline: Option<(i64, String)>,
    failed: HashSet<TaskId>,
    workers: HashMap<WorkerId, WorkerBaseline>,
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
        let workers = worker_baselines(state).await?;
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

    async fn poll(&mut self, state: &HubState) -> Result<Option<Value>, String> {
        let mut messages: Vec<Value> = Vec::new();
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
            let cursor = InboxCursor {
                created_at_ms: message.created_at_ms,
                id: message.id.clone(),
            }
            .encode();
            inbox_cursor = Some(cursor);
            messages.push(json!({
                "id": message.id,
                "senderWorkerId": message.sender_worker_id,
                "taskId": message.task_id,
                "createdAtMs": message.created_at_ms,
            }));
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
        let terminals: Vec<Value> = current_failed
            .iter()
            .filter(|id| !self.failed.contains(*id))
            .map(|id| json!({"id": id, "kind": "execution", "status": "failed"}))
            .collect();
        self.failed = current_failed;

        let worker_events = self.poll_workers(state).await?;
        let chat_mentions = self.poll_chat(state).await?;

        if messages.is_empty()
            && terminals.is_empty()
            && worker_events.is_empty()
            && chat_mentions.is_empty()
        {
            return Ok(None);
        }
        let mut decision = json!({
            "outcome": "attention",
            "terminal": terminals,
            "remaining": [],
        });
        if !messages.is_empty() {
            decision["messages"] = Value::Array(messages);
        }
        if let Some(cursor) = inbox_cursor {
            decision["inboxCursor"] = Value::String(cursor);
        }
        if !chat_mentions.is_empty() {
            decision["chatMentions"] = Value::Array(chat_mentions);
        }
        if !worker_events.is_empty() {
            decision["workers"] = Value::Array(worker_events);
        }
        Ok(Some(decision))
    }

    fn is_new_inbox(&self, message: &InboxMessage) -> bool {
        match &self.inbox_baseline {
            Some((created, id)) => {
                (message.created_at_ms, message.id.as_str()) > (*created, id.as_str())
            }
            None => true,
        }
    }

    async fn poll_workers(&mut self, state: &HubState) -> Result<Vec<Value>, String> {
        let current = worker_baselines(state).await?;
        let mut events = Vec::new();
        for (worker_id, now) in &current {
            match self.workers.get(worker_id) {
                Some(previous) => {
                    if !previous.revoked
                        && previous.approval == WorkerApprovalStatus::Approved
                        && previous.online
                        && now.approval == WorkerApprovalStatus::Approved
                        && !now.revoked
                        && !now.online
                    {
                        events.push(json!({"workerId": worker_id, "event": "offline"}));
                    }
                    if !now.revoked
                        && now.approval == WorkerApprovalStatus::Pending
                        && (previous.revoked || previous.approval != WorkerApprovalStatus::Pending)
                    {
                        events.push(json!({"workerId": worker_id, "event": "pending_approval"}));
                    }
                }
                None => {
                    if !now.revoked && now.approval == WorkerApprovalStatus::Pending {
                        events.push(json!({"workerId": worker_id, "event": "pending_approval"}));
                    }
                }
            }
        }
        self.workers = current;
        Ok(events)
    }

    async fn poll_chat(&mut self, state: &HubState) -> Result<Vec<Value>, String> {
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
                let newer = baseline.as_ref().is_none_or(|baseline| {
                    (message.created_at_ms, message.id.as_str()) > (baseline.0, baseline.1.as_str())
                });
                if newer
                    && message
                        .mentions
                        .iter()
                        .any(|mention| mention == "owner" || mention == "admin")
                {
                    mentions.push(json!({
                        "id": message.id,
                        "spaceId": message.space_id,
                        "senderKind": message.sender_kind,
                        "senderWorkerId": message.sender_worker_id,
                        "taskId": message.task_id,
                        "mentions": message.mentions,
                        "inInbox": message.in_inbox,
                        "createdAtMs": message.created_at_ms,
                    }));
                }
            }
            if let Some(newest) = newest {
                if baseline.is_none_or(|baseline| {
                    (newest.0, newest.1.as_str()) > (baseline.0, baseline.1.as_str())
                }) {
                    self.chat_baselines.insert(key, Some(newest));
                }
            }
        }
        Ok(mentions)
    }
}

fn is_inbox_attention(message: &InboxMessage) -> bool {
    message.read_at_ms.is_none() || message.is_decision_pending()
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

async fn worker_baselines(state: &HubState) -> Result<HashMap<WorkerId, WorkerBaseline>, String> {
    let workers = store(
        state
            .store
            .list_workers(state.online_map(), state.metrics.all())
            .await,
    )?;
    Ok(workers
        .into_iter()
        .map(|worker| (worker.worker_id.clone(), WorkerBaseline::from(&worker)))
        .collect())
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EmptyArgs {}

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
    let workers = store(
        state
            .store
            .list_workers(state.online_map(), state.metrics.all())
            .await,
    )?;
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
