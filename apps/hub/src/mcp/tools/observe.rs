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
    // it sleeps. Each step reads one Inbox page and one Space Chat page. An
    // in-flight multi-page scan finishes before the deadline is honored:
    // `WatchAttentionArgs` cannot resume a partial walk, and the next call
    // re-baselines at the current head, so stopping early would drop the tail.
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let mut shutdown = state.shutdown_signal();
    // Subscribe before reading the baseline so a burst right after the baseline is captured.
    let mut events = state.events.subscribe();
    let mut watcher = under_command_permit(state, AttentionWatcher::baseline(state, space)).await?;
    loop {
        if state.is_shutting_down() {
            return Err("the Hub is shutting down".to_owned());
        }
        if deadline_stops_scan(watcher.scan_in_flight(), Instant::now() >= deadline) {
            return text(&watcher.deadline_decision());
        }
        match under_command_permit(state, watcher.step(state)).await? {
            AttentionStep::Continue => continue,
            AttentionStep::Ready(decision) => return text(decision.as_ref()),
            AttentionStep::Idle => {}
        }
        if deadline_stops_scan(watcher.scan_in_flight(), Instant::now() >= deadline) {
            return text(&watcher.deadline_decision());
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

enum AttentionStep {
    /// The open scan has another page. The permit is released before it is read.
    Continue,
    /// The scan is caught up and no new signal was observed.
    Idle,
    Ready(Box<WatchDecision>),
}

/// A deadline may end the watch only between scans. An open multi-page walk must
/// finish: the tool arguments have no resume cursor, so the next call would
/// re-baseline at the head and drop every unpaged mention.
fn deadline_stops_scan(scan_in_flight: bool, expired: bool) -> bool {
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

struct AttentionWatcher {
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
            inbox_scan: None,
            chat_scan: None,
            pending_terminals: Vec::new(),
            pending_workers: Vec::new(),
        })
    }

    /// Read at most one Inbox page and one Space Chat page, then either continue the
    /// same scan or publish the signals it confirmed.
    async fn step(&mut self, state: &HubState) -> Result<AttentionStep, String> {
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
            return Ok(self.finish_cycle());
        }
        Ok(AttentionStep::Continue)
    }

    /// Whether an Inbox or Space Chat page walk is still open.
    fn scan_in_flight(&self) -> bool {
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
    fn deadline_decision(&mut self) -> WatchDecision {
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
                .inbox_list(super::coordinator(), MAX_INBOX_LIMIT, decoded)
                .await,
        )?;
        let baseline = self.inbox_baseline.clone();
        let scan = self.inbox_scan.as_mut().expect("inbox scan");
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
            let scan = self.chat_scan.as_ref().expect("chat scan");
            let space_id = scan.spaces[scan.index].clone();
            (space_id, scan.before.clone())
        };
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
        let key = space_id.as_str().to_owned();
        let baseline = self
            .chat_baselines
            .get(&key)
            .and_then(Option::as_ref)
            .cloned();
        let scan = self.chat_scan.as_mut().expect("chat scan");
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
        let next = SpaceMessageCursor::decode(&page.next_cursor.expect("cursor"))
            .ok_or_else(|| "the Hub returned a malformed Space Chat cursor".to_owned())?;
        scan.before = Some(next);
        Ok(())
    }

    fn finish_cycle(&mut self) -> AttentionStep {
        let inbox = self.inbox_scan.take().expect("inbox scan");
        let chat = self.chat_scan.take().expect("chat scan");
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
            return AttentionStep::Idle;
        }
        AttentionStep::Ready(Box::new(WatchDecision::matched_attention(
            terminal,
            messages,
            inbox_cursor,
            chat.pending,
            workers,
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
    let mentions = chat_mentions_until_idle(&mut watcher, &state).await;
    assert_eq!(mentions.len(), 1);
    assert_eq!(mentions[0].id, first.id);
    assert!(chat_mentions_until_idle(&mut watcher, &state)
        .await
        .is_empty());
}

#[cfg(test)]
async fn chat_mentions_until_idle(
    watcher: &mut AttentionWatcher,
    state: &HubState,
) -> Vec<WatchChatMention> {
    let mut mentions = Vec::new();
    for _ in 0..16 {
        match watcher.step(state).await.unwrap() {
            AttentionStep::Continue => continue,
            AttentionStep::Idle => break,
            AttentionStep::Ready(decision) => {
                mentions = decision.chat_mentions;
                break;
            }
        }
    }
    mentions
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

/// Walk one attention scan the way `watch_attention` does, expiring the deadline
/// after `steps_before_deadline` store polls. The scan must still return every
/// page opened before the deadline.
#[cfg(test)]
async fn drive_attention_past_deadline(
    watcher: &mut AttentionWatcher,
    state: &HubState,
    mut steps_before_deadline: usize,
) -> WatchDecision {
    let mut continued_after_deadline = false;
    for _ in 0..64 {
        let expired = steps_before_deadline == 0;
        if deadline_stops_scan(watcher.scan_in_flight(), expired) {
            assert!(
                continued_after_deadline,
                "deadline stopped an in-flight attention scan"
            );
            return watcher.deadline_decision();
        }
        if expired {
            continued_after_deadline = true;
        } else {
            steps_before_deadline -= 1;
        }
        match watcher.step(state).await.unwrap() {
            AttentionStep::Continue => continue,
            AttentionStep::Ready(decision) => {
                assert!(
                    continued_after_deadline,
                    "scan finished before a later page could outlive the deadline"
                );
                return *decision;
            }
            AttentionStep::Idle => {
                if expired {
                    return watcher.deadline_decision();
                }
            }
        }
    }
    panic!("attention scan did not finish");
}

#[cfg(test)]
async fn seed_attention_inbox(state: &HubState, count: usize) -> Vec<String> {
    use protocol::{ClaimTaskRequest, CreateMessageRequest, WorkerInventory};
    use store::access::Coordinator;

    let store = &state.store;
    let issued = store
        .create_enrollment_code(Some(600), None, false, 1)
        .await
        .unwrap();
    let request = serde_json::from_value(serde_json::json!({
        "enrollmentCode": issued.enrollment_code,
        "workerId": "000000000000000A",
    }))
    .unwrap();
    let (paired, _) = store.redeem_pairing_code(request, 1).await.unwrap();
    let inventory: WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap();
    store
        .record_inventory(paired.worker_id.clone(), inventory, 1)
        .await
        .unwrap();
    store
        .approve_worker(paired.worker_id.clone(), 1)
        .await
        .unwrap();
    let definition = serde_json::from_value(serde_json::json!({
        "title": "attention",
        "prompt": "do the thing"
    }))
    .unwrap();
    let task_id = store
        .create_task("attention-inbox".into(), definition, Coordinator::Admin, 2)
        .await
        .unwrap()
        .0
        .id;
    store
        .claim_task(
            paired.worker_id.clone(),
            ClaimTaskRequest {
                task_id: task_id.clone(),
                slot_id: "slot-1".into(),
                executor_kind: None,
                capabilities: Vec::new(),
            },
            3,
        )
        .await
        .unwrap();
    let caller = Coordinator::worker(paired.worker_id, &paired.credential);
    let mut ids = Vec::with_capacity(count);
    for index in 0..count {
        let (message, _, _) = store
            .inbox_create(
                format!("attention-inbox-{index}"),
                caller.clone(),
                CreateMessageRequest {
                    markdown: format!("note {index}"),
                    task_id: task_id.clone(),
                    decision: None,
                },
                10_000 + index as i64,
            )
            .await
            .unwrap();
        ids.push(message.id);
    }
    ids
}

#[tokio::test]
async fn in_flight_multi_page_inbox_scan_keeps_the_tail_when_the_deadline_expires() {
    let (state, _home) = watch_state();
    let mut watcher = AttentionWatcher::baseline(&state, None).await.unwrap();
    let ids = seed_attention_inbox(&state, MAX_INBOX_LIMIT + 1).await;
    let decision = drive_attention_past_deadline(&mut watcher, &state, 1).await;
    let got: HashSet<_> = decision
        .messages
        .iter()
        .map(|message| message.id.as_str())
        .collect();
    assert_eq!(got.len(), ids.len());
    for id in &ids {
        assert!(got.contains(id.as_str()), "dropped inbox tail {id}");
    }
}

#[tokio::test]
async fn in_flight_multi_page_chat_scan_keeps_the_tail_when_the_deadline_expires() {
    let (state, _home) = watch_state();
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
    let mut watcher = AttentionWatcher::baseline(&state, None).await.unwrap();
    let mut ids = Vec::with_capacity(MAX_SPACE_MESSAGE_LIMIT + 1);
    for index in 0..(MAX_SPACE_MESSAGE_LIMIT + 1) {
        let message = crate::http::chat::create_space_message(
            &state,
            super::coordinator(),
            format!("mention-{index}"),
            SpaceId::new("ops"),
            protocol::CreateSpaceMessageRequest {
                markdown: format!("please check @owner {index}"),
                from_task_id: None,
                decision: None,
            },
            None,
        )
        .await
        .unwrap();
        ids.push(message.id);
    }
    let decision = drive_attention_past_deadline(&mut watcher, &state, 1).await;
    let got: HashSet<_> = decision
        .chat_mentions
        .iter()
        .map(|message| message.id.as_str())
        .collect();
    assert_eq!(got.len(), ids.len());
    for id in &ids {
        assert!(got.contains(id.as_str()), "dropped chat tail {id}");
    }
}
