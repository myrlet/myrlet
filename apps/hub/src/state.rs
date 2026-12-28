//! Shared Hub state: store handle, credentials, live Worker connections, and event fan-out.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};

use protocol::{
    ControlAnswer, ControlOutcome, ControlReason, EventOccurrence, EventWebhookBody,
    RuntimeSettings, RuntimeSettingsDefaults, TaskControlPayload, TaskId, WorkerId,
    CONTROL_REPLY_TIMEOUT_MS,
};
use store::HubStore;
use tokio::sync::{mpsc, watch, Mutex as AsyncMutex, Notify, Semaphore};

use protocol::HubEventEnvelope;

use crate::event_stream::EventBroadcaster;

use crate::chat_rate::ChatRateLimiter;
use crate::config::{HubConfig, MAX_CONCURRENT_REQUESTS, MAX_CONCURRENT_WEB_LOGINS};
use crate::control_relay::{ControlGuard, ControlRelay, ControlWaiter};
use crate::wakeup::WakeupSignals;
use crate::webhooks::Webhooks;

/// Outbound frame queue depth of one live Worker session.
pub const CONNECTION_QUEUE: usize = 256;

/// SSE invalidation hint emitted when a Worker's presence (online/offline) changes. A
/// replacement connection keeps the Worker online, so it emits no hint.
pub use store::workers::EVENT_WORKER_PRESENCE;

/// Concurrent large downloads (raw archive and Artifact bytes). These responses may hold
/// up to the fixed 128 MiB artifact/archive bounds in memory each, so they get their own
/// smaller budget instead of sharing the 128-command pool.
pub const MAX_CONCURRENT_DOWNLOADS: usize = 4;

/// One live Worker WSS session. Its opaque `connection_id` is the current connection token
/// every Worker HTTP write must present; a superseded session is dropped and closed.
pub struct LiveWorker {
    pub connection_id: String,
    pub tx: mpsc::Sender<Outbound>,
}

/// One queued outbound frame. A live control request carries its [`ControlGuard`], so the
/// socket discards the frame instead of writing it once its pending entry is gone.
pub struct Outbound {
    pub frame: String,
    pub control: Option<ControlGuard>,
}

impl Outbound {
    /// Whether this frame may be written now (always, unless it is a stale control frame).
    pub fn writable(&self) -> bool {
        self.control.as_ref().is_none_or(ControlGuard::claim_write)
    }
}

impl From<String> for Outbound {
    fn from(frame: String) -> Self {
        Self {
            frame,
            control: None,
        }
    }
}

/// Per-Worker serialization fence that orders connection replacement against a session's
/// own observation of "am I still current?" and its state mutation.
///
/// `register_connection` and every state-mutating WSS frame take the same per-Worker lock,
/// so a frame that read "current" can never be interleaved after a newer connection has
/// installed itself. Frame handling holds the fence across exactly one current-connection
/// re-check plus one Hub mutation, and never across reply I/O, so a superseded session
/// cannot mutate Hub state and a new connection is never blocked by a slow socket.
type Fence = Arc<AsyncMutex<()>>;

/// Cloneable Hub state shared by every HTTP and WSS handler.
#[derive(Clone)]
pub struct HubState {
    pub store: Arc<HubStore>,
    /// The concrete origin this Hub is reached at. Never secret.
    pub public_origin: String,
    /// Monotonic positioned events with the bounded replay ring and live fan-out.
    pub events: Arc<EventBroadcaster>,
    connections: Arc<RwLock<HashMap<WorkerId, LiveWorker>>>,
    /// One fence per Worker, created on first use and retained for the process lifetime so
    /// a frame and a concurrent `register_connection` always contend on the same lock.
    fences: Arc<Mutex<HashMap<WorkerId, Fence>>>,
    /// Per-Inbox-message serialization for the one durable answer and withdrawal race;
    /// weak entries are pruned so the map stays bounded by active mutations.
    inbox_gates: Arc<Mutex<HashMap<String, Weak<AsyncMutex<()>>>>>,
    /// Only currently transferring Artifact IDs. DELETE defers while an earlier
    /// publication is unresolved, even when the caller abandoned its response.
    pub(crate) uploads: Arc<Mutex<HashSet<(TaskId, String)>>>,
    pub command_permits: Arc<Semaphore>,
    pub(crate) read_permits: Arc<Semaphore>,
    /// Bounds how many large download responses can be buffered at once.
    pub download_permits: Arc<Semaphore>,
    /// Bounds concurrent costed passphrase verifications during Web login.
    pub web_login_permits: Arc<Semaphore>,
    /// `false` while serving, `true` once a shutdown drain has begun.
    shutdown: watch::Sender<bool>,
    pub config: HubConfig,
    /// Cached OIDC discovery/JWKS verifier when Remote MCP OAuth is configured.
    pub(crate) mcp_oauth: Option<Arc<crate::mcp::oauth::OAuthVerifier>>,
    /// Remote MCP Events verification cache and durable delivery runtime.
    pub(crate) mcp_events: Arc<crate::mcp::events::McpEvents>,
    /// Signals for the wakeup loop, which owns all scheduling state; never persisted.
    pub(crate) wakeup_signals: Arc<Mutex<WakeupSignals>>,
    /// Coalesced wakeup signal; a burst of commands leaves at most one pending scan.
    pub(crate) wakeup_notify: Arc<Notify>,
    /// Outstanding live control requests; in memory only, never persisted.
    pub control: Arc<ControlRelay>,
    /// Lightweight in-memory task-to-task Space Chat anti-ping-pong guard.
    pub(crate) chat_rate: Arc<ChatRateLimiter>,
    /// Outbound webhook dispatcher; the queue is in memory only and delivery is best-effort.
    pub(crate) webhooks: Arc<Webhooks>,
    /// Latest in-memory resource-metric snapshot per connected Worker; never persisted.
    pub metrics: Arc<store::metrics::MetricSnapshots>,
    /// Latest connection-local set of Task IDs the Worker still holds a usable interactive
    /// execution for, bounded and kept as reported; never persisted, cleared when the
    /// connection is replaced or lost. This is freshness data only: it proves a live control
    /// channel, never a business state.
    live_presence: Arc<RwLock<HashMap<WorkerId, ConnectionPresence>>>,
}

/// One connection's reported live-interactive-execution set, tagged with the connection that
/// supplied it so a superseded connection's sample can never be read.
pub struct ConnectionPresence {
    pub connection_id: String,
    pub live_task_ids: Vec<TaskId>,
}

impl HubState {
    /// Build the shared state. Admin credentials live in the store, never in this struct.
    pub fn new(config: HubConfig, store: Arc<HubStore>) -> Self {
        let webhooks = Arc::new(Webhooks::new(
            config.webhooks.clone(),
            store.clone(),
            config.mcp.clone(),
        ));
        let mcp_oauth = config
            .mcp
            .oauth
            .clone()
            .map(|oauth| Arc::new(crate::mcp::oauth::OAuthVerifier::new(oauth)));
        let mcp_events = Arc::new(crate::mcp::events::McpEvents::new());
        Self {
            store,
            public_origin: format!("http://{}", config.bind_addr),
            events: Arc::new(EventBroadcaster::new()),
            connections: Arc::default(),
            fences: Arc::default(),
            inbox_gates: Arc::default(),
            uploads: Arc::default(),
            command_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            read_permits: Arc::new(Semaphore::new(8)),
            download_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
            web_login_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_WEB_LOGINS)),
            shutdown: watch::Sender::new(false),
            config,
            mcp_oauth,
            mcp_events,
            wakeup_signals: Arc::default(),
            wakeup_notify: Arc::new(Notify::new()),
            control: Arc::new(ControlRelay::new(std::time::Duration::from_millis(
                CONTROL_REPLY_TIMEOUT_MS,
            ))),
            chat_rate: Arc::new(ChatRateLimiter::default()),
            webhooks,
            live_presence: Arc::default(),
            metrics: Arc::default(),
        }
    }

    /// Startup defaults for runtime-overridable settings, resolved from `hub.yaml`.
    pub fn runtime_defaults(&self) -> RuntimeSettingsDefaults {
        self.config.runtime_defaults()
    }

    /// Current effective runtime settings, resolving stored overrides over startup defaults.
    pub async fn runtime_settings(&self) -> Result<RuntimeSettings, store::StoreError> {
        self.store
            .load_runtime_settings(self.runtime_defaults())
            .await
    }

    pub fn publish_event(&self, event: Option<HubEventEnvelope>) {
        self.publish_events(event);
    }
    pub fn publish_events(&self, events: impl IntoIterator<Item = HubEventEnvelope>) {
        for event in events {
            self.note_queue_order_change(&event);
            self.events.publish(event);
        }
    }

    /// The one post-commit notification outlet: publish the unified notification event to
    /// the shared broadcaster for SSE/live consumers and enqueue it on the unified Standard
    /// Webhooks dispatcher.
    pub(crate) fn notify(&self, occurrence: EventOccurrence) {
        let body = EventWebhookBody::from_occurrence(&occurrence);
        let payload = serde_json::to_value(&body).unwrap_or(serde_json::Value::Null);
        self.events.publish(HubEventEnvelope {
            kind: body.name.as_str().to_owned(),
            created_at_ms: occurrence.occurred_at_ms,
            payload,
        });
        self.webhooks.notify(occurrence);
    }

    /// A created, queued, or edited Task may have entered the claim order or moved within it.
    /// The wakeup loop records its ID and rewinds its scan cursor if the Task now sorts at or
    /// before that cursor, so a new or reprioritized higher-priority Task is not delayed
    /// behind the rest of the sweep.
    fn note_queue_order_change(&self, event: &HubEventEnvelope) {
        if !matches!(
            event.kind.as_str(),
            store::tasks::EVENT_TASK_CREATED
                | store::tasks::EVENT_TASK_QUEUED
                | store::tasks::EVENT_TASK_UPDATED
        ) {
            return;
        }
        let Some(task_id) = event
            .payload
            .get("taskId")
            .and_then(serde_json::Value::as_str)
            .and_then(|raw| TaskId::new(raw).ok())
        else {
            return;
        };
        crate::wakeup::queued_task_changed(self, task_id);
    }

    /// Live Worker IDs, used to derive connectivity.
    pub fn online_map(&self) -> HashSet<WorkerId> {
        self.connections
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect()
    }

    /// Every `(workerId, taskId)` association a *current* connection reports as still holding
    /// a usable interactive execution. This is freshness data for read projections; it is
    /// never a status and never drives a business transition. A live ID reported for another
    /// Worker never makes a foreign Task controllable.
    pub fn live_controls(&self) -> HashSet<(WorkerId, TaskId)> {
        let connections = self
            .connections
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let presence = self
            .live_presence
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let mut live = HashSet::new();
        for (worker_id, sample) in presence.iter() {
            let current = connections
                .get(worker_id)
                .is_some_and(|live| live.connection_id == sample.connection_id);
            if current {
                live.extend(
                    sample
                        .live_task_ids
                        .iter()
                        .map(|task_id| (worker_id.clone(), task_id.clone())),
                );
            }
        }
        live
    }

    /// Whether the Worker's *current* connection proves a live interactive control channel
    /// for `task_id`. A superseded or removed connection never proves it.
    #[cfg(test)]
    fn proves_live_control(&self, worker_id: &WorkerId, task_id: &TaskId) -> bool {
        let connections = self
            .connections
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let presence = self
            .live_presence
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        match (connections.get(worker_id), presence.get(worker_id)) {
            (Some(live), Some(sample)) if live.connection_id == sample.connection_id => {
                sample.live_task_ids.contains(task_id)
            }
            _ => false,
        }
    }

    /// Whether `worker_id` holds a live connection.
    pub fn is_online(&self, worker_id: &WorkerId) -> bool {
        self.connections
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(worker_id)
    }

    /// The `connection_id` of a Worker's current connection, when it is online.
    pub fn current_connection(&self, worker_id: &WorkerId) -> Option<String> {
        self.connections
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(worker_id)
            .map(|live| live.connection_id.clone())
    }

    /// Whether `connection_id` is the Worker's current connection token.
    pub fn is_current_connection(&self, worker_id: &WorkerId, connection_id: &str) -> bool {
        self.current_connection(worker_id)
            .is_some_and(|current| current == connection_id)
    }

    /// Serialize answer and withdrawal mutations for one Inbox message without holding a
    /// global lock across a relay wait. Dead weak entries are pruned on each call.
    pub(crate) async fn inbox_gate(&self, message_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let name = format!("message:{message_id}");
        self.inbox_named_gate(&name).await
    }

    /// Serialize one Space Chat create preflight -> Append -> record path by
    /// `(caller, Idempotency-Key)` so a conflicting key reuse is rejected before any Append
    /// is sent.
    pub(crate) async fn space_message_idempotency_gate(
        &self,
        caller: &str,
        key: &str,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let name = format!("space_message:{caller}:{key}");
        self.inbox_named_gate(&name).await
    }

    /// Serialize the full answer preflight -> Append -> record path by
    /// `(caller, operation, Idempotency-Key)` so a conflicting key reuse is rejected before
    /// any Append is sent, even across different Inbox messages. This is always acquired
    /// before [`Self::inbox_gate`] to keep lock ordering acyclic.
    pub(crate) async fn inbox_idempotency_gate(
        &self,
        caller: &str,
        key: &str,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let name = format!("answer:{caller}:{key}");
        self.inbox_named_gate(&name).await
    }

    async fn inbox_named_gate(&self, name: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let gate = {
            let mut gates = self
                .inbox_gates
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            gates.retain(|_, gate| gate.strong_count() > 0);
            if let Some(gate) = gates.get(name).and_then(Weak::upgrade) {
                gate
            } else {
                let gate = Arc::new(AsyncMutex::new(()));
                gates.insert(name.to_owned(), Arc::downgrade(&gate));
                gate
            }
        };
        gate.lock_owned().await
    }

    /// The per-Worker serialization fence. The returned guard must enclose both the
    /// current-connection re-check and the Hub mutation it guards; a long unrelated await
    /// must never be held under it.
    pub(crate) async fn fence(&self, worker_id: &WorkerId) -> tokio::sync::OwnedMutexGuard<()> {
        let fence = self
            .fences
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(worker_id.clone())
            .or_default()
            .clone();
        fence.lock_owned().await
    }

    /// Install the newest session for a Worker; the superseded session is dropped (fenced).
    ///
    /// The install is serialized by the per-Worker fence, so no in-flight frame on the old
    /// session can observe "current" and then mutate after this replacement commits.
    pub async fn register_connection(&self, worker_id: WorkerId, live: LiveWorker) {
        let _fence = self.fence(&worker_id).await;
        self.install_connection(worker_id, live);
    }

    /// Queue overflow and shutdown can disconnect a Worker even while a heartbeat
    /// holds its async fence. Serialize both snapshots with connection cleanup.
    pub(crate) fn record_heartbeat(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        live_task_ids: Vec<TaskId>,
        metrics: Option<protocol::WorkerMetricSample>,
        now: i64,
    ) -> bool {
        let connections = self
            .connections
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        if !connections
            .get(worker_id)
            .is_some_and(|live| live.connection_id == connection_id)
        {
            return false;
        }
        self.set_live_presence(worker_id, connection_id, Some(live_task_ids));
        if let Some(sample) = metrics {
            self.metrics.record(worker_id.clone(), sample, now);
        }
        true
    }

    /// Replace one connection's live-presence set. `None` drops it (connection lost,
    /// replaced, or a heartbeat the Worker stopped reporting). A `Some` value proves the
    /// Worker still holds a usable interactive execution for each named Task.
    pub fn set_live_presence(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        live_task_ids: Option<Vec<TaskId>>,
    ) {
        let mut guard = self
            .live_presence
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        match live_task_ids {
            Some(live_task_ids) => {
                guard.insert(
                    worker_id.clone(),
                    ConnectionPresence {
                        connection_id: connection_id.to_owned(),
                        live_task_ids,
                    },
                );
            }
            None => {
                // Only remove the exact connection's entry, never a replacement's.
                if guard
                    .get(worker_id)
                    .is_some_and(|sample| sample.connection_id == connection_id)
                {
                    guard.remove(worker_id);
                }
            }
        }
    }

    /// Whether the named Task currently has a proven live interactive execution on the
    /// Worker's current connection. A superseded connection's presence is never returned.
    pub fn has_live_control(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        task_id: &TaskId,
    ) -> bool {
        let guard = self
            .live_presence
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        guard.get(worker_id).is_some_and(|sample| {
            sample.connection_id == connection_id && sample.live_task_ids.contains(task_id)
        })
    }

    /// Install a session for a Worker; the caller must already hold the per-Worker fence.
    ///
    /// A handshake uses this after re-authenticating and storing the reported inventory
    /// inside the same fence, so inventory and current connection always come from one
    /// session and a rotate/revoke that committed first is observed before admission.
    pub(crate) fn install_connection(&self, worker_id: WorkerId, live: LiveWorker) -> bool {
        let mut guard = self
            .connections
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        // A handshake can finish after shutdown has drained the map. Check under
        // the same write lock so it is either included in that drain or refused.
        if self.is_shutting_down() {
            return false;
        }
        let registered = !guard.contains_key(&worker_id);
        let replaced = guard.insert(worker_id.clone(), live);
        if let Some(replaced) = replaced {
            self.cleanup_connection(&worker_id, &replaced, false);
        }
        // Presence changed only when this Worker went from offline to online; a replacement
        // keeps it online, so it does not flood a presence invalidation.
        if registered {
            self.publish_presence(&worker_id, true);
        }
        true
    }

    /// Finish one already-removed connection's cleanup while the caller holds the connections
    /// write lock. That serializes this old session's cleanup with any replacement install, so
    /// its presence/metrics cleanup can never touch a newer connection.
    fn cleanup_connection(&self, worker_id: &WorkerId, removed: &LiveWorker, offline: bool) {
        self.control
            .connection_ended(worker_id, &removed.connection_id);
        self.set_live_presence(worker_id, &removed.connection_id, None);
        self.metrics.forget(worker_id);
        if offline {
            self.publish_presence(worker_id, false);
        }
    }

    /// Publish one presence invalidation. It is a hint to refresh fleet and Task detail; the
    /// payload carries only connectivity and proves nothing about execution.
    fn publish_presence(&self, worker_id: &WorkerId, online: bool) {
        let now_ms = now_ms();
        self.events.publish(HubEventEnvelope {
            kind: EVENT_WORKER_PRESENCE.to_owned(),
            created_at_ms: now_ms,
            payload: serde_json::json!({
                "workerId": worker_id.as_str(),
                "online": online,
            }),
        });
        // A graceful Hub shutdown disconnects every online Worker; that planned loss of
        // presence is not the worker.offline anomaly an operator wants to page on.
        if !online && !self.is_shutting_down() {
            self.notify(EventOccurrence::worker_offline(worker_id.clone(), now_ms));
        }
    }

    /// Run `f` while holding the per-Worker fence and confirming `connection_id` is still
    /// the Worker's current connection. `None` means a newer connection was installed.
    ///
    /// This is the one fence entry shared by Worker HTTP writes and state-mutating WSS
    /// frames: the current-connection re-check and the mutation are one critical section
    /// with `register_connection`, so a superseded session can never commit.
    pub async fn fenced<T, F, Fut>(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        mutate: F,
    ) -> Option<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T>,
    {
        let _fence = self.fence(worker_id).await;
        if !self.is_current_connection(worker_id, connection_id) {
            return None;
        }
        Some(mutate().await)
    }

    /// Remove a session only while it is still the Worker's current one.
    ///
    /// Live control requests queued on that session settle either way: the session ended.
    pub fn unregister_connection(&self, worker_id: &WorkerId, connection_id: &str) {
        let mut guard = self
            .connections
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if !guard
            .get(worker_id)
            .is_some_and(|live| live.connection_id == connection_id)
        {
            // A replacement owns the Worker now; dropping this departed session must never
            // publish an offline hint or clear a replacement's presence or metrics.
            return;
        }
        let Some(removed) = guard.remove(worker_id) else {
            return;
        };
        self.cleanup_connection(worker_id, &removed, true);
    }

    /// Drop a Worker's session so its WSS loop closes cleanly.
    pub fn disconnect_worker(&self, worker_id: &WorkerId) {
        let mut guard = self
            .connections
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(removed) = guard.remove(worker_id) {
            self.cleanup_connection(worker_id, &removed, true);
        }
    }

    /// Queue one frame for the Worker's current connection; `false` means no bytes were sent.
    pub fn send_to_worker(&self, worker_id: &WorkerId, frame: String) -> bool {
        let guard = self
            .connections
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        match guard.get(worker_id) {
            Some(live) => live.tx.try_send(frame.into()).is_ok(),
            None => false,
        }
    }

    /// Queue one frame for the Worker's current connection, forcing a reconnect when its
    /// outbound queue is full.
    ///
    /// The lookup, the `try_send`, and (when the queue is full) the removal of that exact
    /// live entry happen under one write of the connection map, so a concurrent replacement
    /// can never be the entry removed. Dropping the entry ends the stale session, and the
    /// reconnecting Worker's `worker.hello` replay redelivers the durable state the frame
    /// represented. `false` means the frame was not queued: the Worker is offline or its
    /// connection was just forced to reconnect.
    pub fn send_or_reconnect(&self, worker_id: &WorkerId, frame: String) -> bool {
        let mut guard = self
            .connections
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(live) = guard.get(worker_id) else {
            return false;
        };
        if live.tx.try_send(frame.into()).is_ok() {
            return true;
        }
        if let Some(removed) = guard.remove(worker_id) {
            self.cleanup_connection(worker_id, &removed, true);
        }
        false
    }

    /// Register one live control request and queue its frame on the Worker's current
    /// connection only. The connection is read, the entry registered and the frame queued
    /// under one read of the connection map, so a replacement installed afterwards always
    /// settles this entry. A frame that cannot be queued answers `unavailable`: nothing
    /// was sent.
    pub(crate) fn queue_control(
        &self,
        worker_id: &WorkerId,
        request: &TaskControlPayload,
        message_id: &str,
        frame: String,
    ) -> Result<ControlWaiter, ControlAnswer> {
        let offline =
            || ControlAnswer::bare(ControlOutcome::Unavailable, ControlReason::WorkerOffline);
        let guard = self
            .connections
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(live) = guard.get(worker_id) else {
            return Err(offline());
        };
        self.control.submit(
            worker_id,
            &live.connection_id,
            live.tx.clone(),
            request,
            message_id,
            frame,
        )
    }

    /// Refuse new mutations, stop the background loops and close SSE and WSS sessions.
    pub fn begin_shutdown(&self) {
        self.shutdown.send_replace(true);
        self.wakeup_notify.notify_one();
        let mut connections = self
            .connections
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        for (worker_id, live) in connections.drain() {
            self.cleanup_connection(&worker_id, &live, true);
        }
    }

    /// A signal that fires once [`HubState::begin_shutdown`] has been called.
    pub fn shutdown_signal(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe()
    }

    /// Whether the Hub has stopped admitting new mutations.
    pub fn is_shutting_down(&self) -> bool {
        *self.shutdown.borrow()
    }
}

/// Current Unix time in milliseconds, shared with the Worker binary.
pub use protocol::now_ms;

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{ControlOperation, MyrletHome, TaskId};
    use std::panic::{catch_unwind, AssertUnwindSafe};

    fn state() -> (tempfile::TempDir, HubState) {
        let home = tempfile::tempdir().unwrap();
        let config = HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
            archive_retention_days: None,
            webhooks: Vec::new(),
            mcp: Default::default(),
        };
        let state = HubState::new(config, Arc::new(HubStore::open_in_memory().unwrap()));
        (home, state)
    }

    #[test]
    fn shutdown_closes_sessions_and_refuses_late_handshakes() {
        let (_home, state) = state();
        let worker = WorkerId::new("0000000000000000").unwrap();
        let install = |connection: &str| {
            let (tx, rx) = mpsc::channel(CONNECTION_QUEUE);
            state.install_connection(
                worker.clone(),
                LiveWorker {
                    connection_id: connection.into(),
                    tx,
                },
            );
            rx
        };
        let current = install("current");
        state.begin_shutdown();
        assert!(current.is_closed());
        let late = install("late");
        assert!(late.is_closed());
        assert!(!state.is_online(&worker));
    }

    #[test]
    fn unregister_drops_only_the_departing_presence_sample() {
        let (_home, state) = state();
        let worker = WorkerId::new("0000000000000000").unwrap();
        let task = TaskId::new("0000000000000001").unwrap();
        let (tx, _rx) = mpsc::channel(CONNECTION_QUEUE);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: "current".into(),
                tx,
            },
        );
        state.set_live_presence(&worker, "current", Some(vec![task.clone()]));
        state.unregister_connection(&worker, "previous");
        assert!(state.proves_live_control(&worker, &task));
        state.unregister_connection(&worker, "current");
        assert!(!state.is_online(&worker));
        assert!(
            !state.proves_live_control(&worker, &task),
            "a departed connection proves no live control"
        );
    }

    fn sample(seq: u64) -> protocol::WorkerMetricSample {
        serde_json::from_value(serde_json::json!({
            "sampleSeq": seq,
            "sampledAtMs": 1_000,
            "intervalMs": 10_000,
            "scope": "container",
            "cpu": {"usageCores": 1.0, "capacityCores": 2.0},
            "memory": {"usedBytes": 1, "capacityBytes": 2},
            "disk": {
                "totalBytes": 10,
                "availableBytes": 5,
                "readBytesPerSecond": 1.0,
                "writeBytesPerSecond": 2.0
            }
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn a_heartbeat_cannot_restore_snapshots_after_a_forced_disconnect() {
        let (_home, state) = state();
        let worker = WorkerId::new("0000000000000000").unwrap();
        let task = TaskId::new("0000000000000001").unwrap();
        let (tx, _rx) = mpsc::channel(1);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: "old".into(),
                tx,
            },
        );
        assert!(state.send_or_reconnect(&worker, "queued".into()));
        // A cancellation overflows the queue while the heartbeat is waiting on the store.
        state
            .fenced(&worker, "old", || async {
                assert!(!state.send_or_reconnect(&worker, "overflow".into()));
                assert!(!state.record_heartbeat(&worker, "old", vec![task], Some(sample(5)), 5));
            })
            .await
            .expect("the heartbeat entered the fence");
        assert!(state.metrics.latest(&worker).is_none());
        assert!(state.live_presence.read().unwrap().is_empty());
    }

    /// Old unregister cleanup after a replacement is installed must leave the replacement
    /// online, keep its presence and metrics, and publish no stale offline invalidation.
    #[test]
    fn old_unregister_cleanup_cannot_touch_the_replacement_connection() {
        let (_home, state) = state();
        let worker = WorkerId::new("0000000000000000").unwrap();
        let task = TaskId::new("0000000000000001").unwrap();
        let (old_tx, _old_rx) = mpsc::channel(CONNECTION_QUEUE);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: "old".into(),
                tx: old_tx,
            },
        );
        state.set_live_presence(&worker, "old", Some(vec![task.clone()]));
        state.metrics.record(worker.clone(), sample(1), 1);

        let mut events = state.events.subscribe();
        let (new_tx, _new_rx) = mpsc::channel(CONNECTION_QUEUE);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: "new".into(),
                tx: new_tx,
            },
        );
        state.set_live_presence(&worker, "new", Some(vec![task.clone()]));
        state.metrics.record(worker.clone(), sample(2), 2);

        state.unregister_connection(&worker, "old");
        assert!(state.is_online(&worker), "the replacement stays online");
        assert!(
            state.proves_live_control(&worker, &task),
            "the replacement keeps its live-presence sample"
        );
        assert_eq!(
            state.metrics.latest(&worker).unwrap().sample.sample_seq,
            2,
            "the replacement keeps its metric sample"
        );
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
    }

    /// A live Task ID is paired with the Worker that reported it: a foreign Worker's live ID
    /// never makes another Worker's Task controllable, and a superseded connection's sample is
    /// never read.
    #[test]
    fn live_control_is_keyed_by_the_reporting_worker() {
        let (_home, state) = state();
        let owner = WorkerId::new("0000000000000000").unwrap();
        let stranger = WorkerId::new("0000000000000009").unwrap();
        let task = TaskId::new("0000000000000001").unwrap();
        for (worker, connection) in [(&owner, "owner_conn"), (&stranger, "stranger_conn")] {
            let (tx, _rx) = mpsc::channel(CONNECTION_QUEUE);
            state.install_connection(
                worker.clone(),
                LiveWorker {
                    connection_id: connection.into(),
                    tx,
                },
            );
        }
        // Only the stranger reports the Task live.
        state.set_live_presence(&stranger, "stranger_conn", Some(vec![task.clone()]));
        assert!(
            !state.proves_live_control(&owner, &task),
            "the claiming Worker does not prove live control"
        );
        let pairs = state.live_controls();
        assert!(pairs.contains(&(stranger.clone(), task.clone())));
        assert!(!pairs.contains(&(owner.clone(), task.clone())));

        // A superseded connection's stale sample never counts even before removal.
        state.set_live_presence(&stranger, "old_conn", Some(vec![task.clone()]));
        assert!(!state.proves_live_control(&stranger, &task));
    }

    #[tokio::test]
    async fn worker_offline_notification_is_emitted_once_and_suppressed_on_replacement_or_shutdown()
    {
        let (_home, state) = state();
        let worker = WorkerId::new("0000000000000000").unwrap();
        let (tx, _rx) = mpsc::channel(CONNECTION_QUEUE);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: "current".into(),
                tx,
            },
        );
        let mut events = state.events.subscribe();
        state.unregister_connection(&worker, "current");
        let mut found_offline = false;
        while let Ok(event) = events.try_recv() {
            if event.kind == "worker.offline" {
                assert_eq!(event.payload["name"], "worker.offline");
                assert_eq!(event.payload["data"]["worker_id"], worker.as_str());
                assert!(event.payload["eventId"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("evt_")));
                found_offline = true;
            }
        }
        assert!(
            found_offline,
            "disconnect publishes one unified worker.offline notification"
        );

        // A replacement connection keeps the Worker online; the old session emits nothing.
        let (old_tx, _old_rx) = mpsc::channel(CONNECTION_QUEUE);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: "old".into(),
                tx: old_tx,
            },
        );
        let mut events = state.events.subscribe();
        let (new_tx, _new_rx) = mpsc::channel(CONNECTION_QUEUE);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: "new".into(),
                tx: new_tx,
            },
        );
        while let Ok(event) = events.try_recv() {
            assert_ne!(
                event.kind, "worker.offline",
                "replacement connection must not emit worker.offline"
            );
        }

        // Graceful shutdown disconnects every Worker without the offline anomaly.
        let mut events = state.events.subscribe();
        state.begin_shutdown();
        state.unregister_connection(&worker, "new");
        while let Ok(event) = events.try_recv() {
            assert_ne!(
                event.kind, "worker.offline",
                "graceful shutdown suppresses worker.offline"
            );
        }
    }

    /// A poisoned connection map must still drop the revoked Worker instead of silently
    /// keeping the stale session alive.
    #[test]
    fn poisoning_the_connection_lock_does_not_disable_disconnect() {
        let (_home, state) = state();
        let worker_id = WorkerId::new("0000000000000000").unwrap();
        let (tx, _rx) = mpsc::channel::<Outbound>(CONNECTION_QUEUE);
        state.install_connection(
            worker_id.clone(),
            LiveWorker {
                connection_id: "conn_live".to_string(),
                tx,
            },
        );
        assert!(state.is_online(&worker_id));

        let poisoned = catch_unwind(AssertUnwindSafe(|| {
            let _guard = state.connections.write().unwrap();
            panic!("poison the connection lock");
        }));
        assert!(poisoned.is_err());

        state.disconnect_worker(&worker_id);
        assert!(
            !state.is_online(&worker_id),
            "revoke still removes the entry from a poisoned map"
        );
    }

    /// A send that fits the outbound queue keeps the connection installed.
    #[test]
    fn a_send_to_a_live_connection_keeps_it_online() {
        let (_home, state) = state();
        let worker_id = WorkerId::new("0000000000000000").unwrap();
        let (tx, mut rx) = mpsc::channel::<Outbound>(CONNECTION_QUEUE);
        state.install_connection(
            worker_id.clone(),
            LiveWorker {
                connection_id: "conn_live".to_string(),
                tx,
            },
        );

        assert!(state.send_or_reconnect(&worker_id, "frame".into()));
        assert!(state.is_online(&worker_id));
        assert_eq!(rx.try_recv().unwrap().frame, "frame");
    }

    /// A full outbound queue removes exactly the live connection so the Worker reconnects
    /// and `worker.hello` replay redelivers the durable state; pending controls settle as
    /// offline instead of waiting for a socket that is being closed.
    #[tokio::test]
    async fn a_full_outbound_queue_forces_the_connection_to_reconnect() {
        let (_home, state) = state();
        let worker_id = WorkerId::new("0000000000000000").unwrap();
        let (tx, mut rx) = mpsc::channel::<Outbound>(1);
        state.install_connection(
            worker_id.clone(),
            LiveWorker {
                connection_id: "conn_live".to_string(),
                tx,
            },
        );
        assert!(state.send_or_reconnect(&worker_id, "queued".into()));
        assert!(state.is_online(&worker_id));

        let waiter = state
            .queue_control(
                &worker_id,
                &TaskControlPayload {
                    task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
                    request_id: "req_1".to_string(),
                    operation: ControlOperation::Append,
                    message: Some("more".into()),
                    after_round: None,
                },
                "msg_control",
                "control".into(),
            )
            .unwrap();

        // The one-slot queue is full: that same connection is removed, never a replacement.
        assert!(!state.send_or_reconnect(&worker_id, "overflow".into()));
        assert!(!state.is_online(&worker_id));
        let answer = waiter.wait().await;
        assert_eq!(answer.outcome, ControlOutcome::Unavailable);
        assert_eq!(answer.reason, Some(ControlReason::WorkerOffline));

        // Only the first frame was queued; the overflow frame is never delivered.
        assert_eq!(rx.try_recv().unwrap().frame, "queued");
        assert!(rx.try_recv().is_err());
        // With no live connection left there is nothing more to force.
        assert!(!state.send_or_reconnect(&worker_id, "late".into()));
    }
}
