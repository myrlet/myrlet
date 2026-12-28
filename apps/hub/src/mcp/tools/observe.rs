//! Attention watch, stats, Worker, and Role observation MCP tools.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use protocol::{
    build_owner_brief, is_inbox_attention, mentions_owner_or_admin, Document, DocumentSlot,
    EmptyArgs, EventName, InboxCursor, InboxMessage, OwnerBriefArgs, OwnerBriefInboxScan,
    OwnerBriefInboxStep, SnapshotWorker, SpaceId, SpaceMessage, SpaceMessageCursor, TaskId,
    TaskStatus, WatchAttentionArgs, WatchChatMention, WatchDecision, WatchInboxMessage,
    WatchTerminal, WatchWorkerTracker, WorkerListResponse, MAX_INBOX_LIMIT,
    MAX_SPACE_MESSAGE_LIMIT, OWNER_BRIEF_INBOX_TIME_BUDGET_MS,
};
use tokio::sync::broadcast;
use tokio::time::Instant;

use super::{api, store, text};
use crate::state::{now_ms, HubState};

/// Borrow one command permit for a single store poll, never for the watch sleep.
async fn under_command_permit<T>(
    state: &HubState,
    work: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let permit = state
        .command_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| api(crate::error::ApiError::service_unavailable()))?;
    let outcome = work.await;
    drop(permit);
    outcome
}

pub(super) async fn watch_attention(
    state: &HubState,
    args: Result<WatchAttentionArgs, String>,
) -> Result<String, String> {
    let (space, timeout) = args?.into_parts()?;
    // A watch may block for up to a day. Hold a command permit only around each
    // store poll so a readonly caller cannot starve Owner and Admin writes while
    // it sleeps. No extra queue or rate limiter: the existing pool still bounds
    // the polls themselves.
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut shutdown = state.shutdown_signal();
    // Subscribe before reading the baseline so a burst right after the baseline is captured.
    let mut events = state.events.subscribe();
    let mut watcher = under_command_permit(state, AttentionWatcher::baseline(state, space)).await?;
    loop {
        if state.is_shutting_down() {
            return Err("the Hub is shutting down".to_owned());
        }
        if let Some(decision) = under_command_permit(state, watcher.poll(state)).await? {
            return text(&decision);
        }
        if Instant::now() >= deadline {
            return text(&WatchDecision::timeout(Vec::new()));
        }
        let fallback = (Instant::now() + Duration::from_secs(1)).min(deadline);
        let mut wake_at = fallback;
        loop {
            let sleep = tokio::time::sleep_until(wake_at);
            tokio::pin!(sleep);
            tokio::select! {
                _ = &mut sleep => break,
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Err("the Hub is shutting down".to_owned());
                    }
                }
                received = events.recv() => match received {
                    Ok(event) if EventName::parse(&event.kind).is_some() => {
                        // Coalesce a rapid notification burst so one authoritative poll
                        // observes the whole burst instead of only its first message. The
                        // regular 1-second fallback check bounds the wait.
                        wake_at = (Instant::now() + Duration::from_millis(50)).min(fallback);
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        wake_at = (Instant::now() + Duration::from_millis(50)).min(fallback);
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        tokio::select! {
                            _ = tokio::time::sleep_until(wake_at) => {}
                            changed = shutdown.changed() => {
                                if changed.is_err() || *shutdown.borrow() {
                                    return Err("the Hub is shutting down".to_owned());
                                }
                            }
                        }
                        break;
                    }
                },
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
        })
    }

    async fn poll(&mut self, state: &HubState) -> Result<Option<WatchDecision>, String> {
        let mut messages: Vec<WatchInboxMessage> = Vec::new();
        let (attention, newest_inbox) =
            new_inbox_attention(state, self.inbox_baseline.as_ref()).await?;
        let inbox_cursor = (!attention.is_empty()).then(|| {
            newest_inbox.as_ref().map(|(created_at_ms, id)| {
                InboxCursor {
                    created_at_ms: *created_at_ms,
                    id: id.clone(),
                }
                .encode()
            })
        });
        let inbox_cursor = inbox_cursor.flatten();
        messages.extend(attention.into_iter().map(WatchInboxMessage::from));
        if let Some(newest) = newest_inbox {
            if self.inbox_baseline.as_ref().is_none_or(|baseline| {
                (newest.0, newest.1.as_str()) > (baseline.0, baseline.1.as_str())
            }) {
                self.inbox_baseline = Some(newest);
            }
        }

        let current_failed = store(state.store.failed_task_ids().await)?;
        let terminals: Vec<WatchTerminal> = current_failed
            .iter()
            .filter(|id| !self.failed.contains(*id))
            .map(|id| WatchTerminal::task(id.to_string(), TaskStatus::Failed))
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

    async fn poll_chat(&mut self, state: &HubState) -> Result<Vec<WatchChatMention>, String> {
        let spaces = match &self.space {
            Some(space) => vec![space.clone()],
            None => tracked_spaces(state, None).await?,
        };
        let mut mentions = Vec::new();
        for space_id in spaces {
            let key = space_id.as_str().to_owned();
            // The baseline covered the entire catalog. A Space added since then had no
            // previous messages, just like an initially empty Space.
            let baseline = self.chat_baselines.get(&key).and_then(Option::as_ref);
            let mut before: Option<SpaceMessageCursor> = None;
            let mut newest: Option<(i64, String)> = None;
            loop {
                let page = store(
                    state
                        .store
                        .space_message_list(
                            super::coordinator(),
                            space_id.clone(),
                            MAX_SPACE_MESSAGE_LIMIT,
                            before.clone(),
                        )
                        .await,
                )?;
                if newest.is_none() {
                    newest = page
                        .messages
                        .first()
                        .map(|message| (message.created_at_ms, message.id.clone()));
                }
                let mut reached_baseline = false;
                for message in &page.messages {
                    if !is_newer_space_message(message, baseline) {
                        reached_baseline = true;
                        break;
                    }
                    if mentions_owner_or_admin(message) {
                        mentions.push(WatchChatMention::from(message.clone()));
                    }
                }
                if reached_baseline {
                    break;
                }
                let Some(next_text) = page.next_cursor else {
                    break;
                };
                let next = SpaceMessageCursor::decode(&next_text)
                    .ok_or_else(|| "the Hub returned a malformed Space Chat cursor".to_owned())?;
                if before
                    .as_ref()
                    .is_some_and(|current| current.encode() == next_text)
                {
                    break;
                }
                before = Some(next);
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

/// Walk authoritative Inbox pages newer than `baseline`, returning every attention signal
/// without dropping a burst that spans more than one page.
async fn new_inbox_attention(
    state: &HubState,
    baseline: Option<&(i64, String)>,
) -> Result<(Vec<InboxMessage>, Option<(i64, String)>), String> {
    let mut attention = Vec::new();
    let mut newest: Option<(i64, String)> = None;
    let mut cursor: Option<String> = None;
    loop {
        let decoded = cursor
            .as_deref()
            .map(|raw| {
                InboxCursor::decode(raw)
                    .ok_or_else(|| "the Hub returned a malformed Inbox cursor".to_owned())
            })
            .transpose()?;
        let page = store(
            state
                .store
                .inbox_list(super::coordinator(), MAX_INBOX_LIMIT, decoded)
                .await,
        )?;
        if newest.is_none() {
            newest = page
                .messages
                .first()
                .map(|message| (message.created_at_ms, message.id.clone()));
        }
        let mut reached_baseline = false;
        for message in page.messages {
            if baseline.is_some_and(|(created, id)| {
                (message.created_at_ms, message.id.as_str()) <= (*created, id.as_str())
            }) {
                reached_baseline = true;
                break;
            }
            if is_inbox_attention(&message) {
                attention.push(message);
            }
        }
        if reached_baseline {
            break;
        }
        let Some(next) = page.next_cursor else {
            break;
        };
        if cursor.as_deref() == Some(next.as_str()) {
            break;
        }
        cursor = Some(next);
    }
    Ok((attention, newest))
}

fn is_newer_space_message(message: &SpaceMessage, baseline: Option<&(i64, String)>) -> bool {
    baseline.is_none_or(|baseline| {
        (message.created_at_ms, message.id.as_str()) > (baseline.0, baseline.1.as_str())
    })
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

#[tokio::test]
async fn a_new_space_reports_its_first_mention_once_without_replaying_history() {
    let home = tempfile::tempdir().unwrap();
    let config = crate::config::HubConfig::load(Some(home.path())).unwrap();
    let state = HubState::new(
        config,
        std::sync::Arc::new(store::HubStore::open_in_memory().unwrap()),
    );
    let post = |space: &str| {
        crate::http::chat::create_space_message(
            &state,
            super::coordinator(),
            format!("mention-{space}"),
            SpaceId::new(space),
            protocol::CreateSpaceMessageRequest {
                markdown: "please check @owner".into(),
                from_task_id: None,
                decision: None,
            },
            None,
        )
    };
    post("general").await.unwrap();
    let mut watcher = AttentionWatcher::baseline(&state, None).await.unwrap();
    state
        .store
        .create_space(
            protocol::CreateSpaceRequest {
                id: SpaceId::new("ops"),
                name: "Operations".into(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    let first = post("ops").await.unwrap();
    let mentions = watcher.poll_chat(&state).await.unwrap();
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].id, first.id);
    assert!(watcher.poll_chat(&state).await.unwrap().is_empty());
}

#[cfg(test)]
fn watch_state() -> (HubState, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    let config = crate::config::HubConfig::load(Some(home.path())).unwrap();
    let state = HubState::new(
        config,
        std::sync::Arc::new(store::HubStore::open_in_memory().unwrap()),
    );
    (state, home)
}

#[tokio::test]
async fn watch_attention_does_not_hold_a_command_permit_while_waiting() {
    let (state, _home) = watch_state();
    let capacity = state.command_permits.available_permits();
    let mut watch = Box::pin(watch_attention(
        &state,
        Ok(WatchAttentionArgs {
            space_id: None,
            timeout_seconds: Some(30),
        }),
    ));
    let waiting = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let pending = futures::poll!(&mut watch).is_pending();
            if pending && state.command_permits.available_permits() == capacity {
                return;
            }
            assert!(pending, "watch returned before entering its wait");
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(
        waiting.is_ok(),
        "watch held a command permit across its wait"
    );
    let _pool = state
        .command_permits
        .try_acquire_many(capacity as u32)
        .expect("a waiting watch must not occupy the command pool");
    drop(watch);
}

#[tokio::test]
async fn watch_attention_fails_fast_when_the_command_pool_is_full() {
    let (state, _home) = watch_state();
    let _pool = state
        .command_permits
        .try_acquire_many(state.command_permits.available_permits() as u32)
        .unwrap();
    let error = tokio::time::timeout(
        Duration::from_secs(2),
        watch_attention(
            &state,
            Ok(WatchAttentionArgs {
                space_id: None,
                timeout_seconds: Some(30),
            }),
        ),
    )
    .await
    .expect("a full command pool must not make the watch wait")
    .expect_err("baseline cannot poll without a command permit");
    assert!(error.contains("not accepting new commands"), "{error}");
}
