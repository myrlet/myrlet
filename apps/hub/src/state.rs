//! Shared Hub state: store handle, credentials, live Worker connections, and event fan-out.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use protocol::{
    ControlAnswer, ControlOutcome, ControlReason, ExecutionState, ExecutionStateSample,
    TaskControlPayload, TaskId, WorkerId, CONTROL_REPLY_TIMEOUT_MS,
};
use store::HubStore;
use tokio::sync::{mpsc, watch, Mutex as AsyncMutex, Notify, Semaphore};

use protocol::HubEventEnvelope;

use crate::config::{HubConfig, MAX_CONCURRENT_REQUESTS, MAX_CONCURRENT_WEB_LOGINS};
use crate::control_relay::{ControlGuard, ControlRelay, ControlWaiter};
use crate::wakeup::{OversizedContexts, WakeupRotation, WakeupScanCursor};

/// Outbound frame queue depth of one live Worker session.
pub const CONNECTION_QUEUE: usize = 256;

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
    /// The concrete origin this Hub is reached at, used to build Device Authorization
    /// verification URLs. Never secret.
    pub public_origin: String,
    /// A commit wakes subscribers to re-read the ordered event log.
    pub events_tx: watch::Sender<u64>,
    connections: Arc<RwLock<HashMap<WorkerId, LiveWorker>>>,
    /// One fence per Worker, created on first use and retained for the process lifetime so
    /// a frame and a concurrent `register_connection` always contend on the same lock.
    fences: Arc<Mutex<HashMap<WorkerId, Fence>>>,
    pub command_permits: Arc<Semaphore>,
    /// Bounds how many large download responses can be buffered at once.
    pub download_permits: Arc<Semaphore>,
    /// Bounds concurrent costed passphrase verifications during Web login.
    pub web_login_permits: Arc<Semaphore>,
    /// `false` while serving, `true` once a shutdown drain has begun.
    shutdown: watch::Sender<bool>,
    pub config: HubConfig,
    /// In-memory rotation cursor for wakeup hints; never persisted.
    pub(crate) wakeup_rotation: Arc<WakeupRotation>,
    /// In-memory page cursor of the bounded wakeup scan; never persisted.
    pub(crate) wakeup_cursor: Arc<AsyncMutex<WakeupScanCursor>>,
    /// Claims refused as oversized, so wakeups stop until the Context fits; never persisted.
    pub(crate) oversized_contexts: Arc<OversizedContexts>,
    /// Coalesced wakeup signal; a burst of commands leaves at most one pending scan.
    pub(crate) wakeup_notify: Arc<Notify>,
    /// Outstanding live control requests; in memory only, never persisted.
    pub control: Arc<ControlRelay>,
    /// Latest connection-local execution observation per Worker; operation-scoped (never
    /// persisted) and cleared when the connection is replaced or lost.
    execution_states: Arc<RwLock<HashMap<WorkerId, ConnectionExecutionStates>>>,
}

/// One connection's execution-state sample, tagged with the connection that supplied it so
/// a superseded connection's sample can never be read.
pub struct ConnectionExecutionStates {
    pub connection_id: String,
    pub states: Vec<ExecutionStateSample>,
}

impl HubState {
    /// Build the shared state. Admin credentials live in the store, never in this struct.
    pub fn new(config: HubConfig, store: Arc<HubStore>) -> Self {
        let (events_tx, _) = watch::channel(0u64);
        Self {
            store,
            public_origin: format!("http://{}", config.bind_addr),
            events_tx,
            connections: Arc::default(),
            fences: Arc::default(),
            command_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            download_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
            web_login_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_WEB_LOGINS)),
            shutdown: watch::Sender::new(false),
            config,
            wakeup_rotation: Arc::new(WakeupRotation::default()),
            wakeup_cursor: Arc::new(AsyncMutex::new(WakeupScanCursor::default())),
            oversized_contexts: Arc::new(OversizedContexts::default()),
            wakeup_notify: Arc::new(Notify::new()),
            control: Arc::new(ControlRelay::new(std::time::Duration::from_millis(
                CONTROL_REPLY_TIMEOUT_MS,
            ))),
            execution_states: Arc::default(),
        }
    }

    /// Signal live subscribers that the event log advanced to `event.seq`.
    ///
    /// The notification carries no order: subscribers re-read committed rows from their own
    /// cursor, so concurrent handlers publishing out of commit order cannot hide a row.
    pub fn publish_event(&self, event: Option<HubEventEnvelope>) {
        if let Some(event) = event {
            self.events_tx.send_replace(event.seq);
        }
    }

    /// Signal live subscribers once for a transaction's committed events.
    ///
    /// Only the newest sequence is announced; the durable log is the source of truth, so a
    /// coalesced or reordered wakeup still reveals every committed row after the cursor.
    pub fn publish_events(&self, events: impl IntoIterator<Item = HubEventEnvelope>) {
        if let Some(seq) = events.into_iter().map(|event| event.seq).max() {
            self.events_tx.send_replace(seq);
        }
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

    /// Replace one connection's execution-state sample; `None` drops it (connection lost,
    /// replaced, or any entry the Worker stopped reporting).
    pub fn set_execution_states(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        states: Option<Vec<ExecutionStateSample>>,
    ) {
        let mut guard = self
            .execution_states
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        match states {
            Some(states) => {
                guard.insert(
                    worker_id.clone(),
                    ConnectionExecutionStates {
                        connection_id: connection_id.to_owned(),
                        states,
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

    /// The latest observation for `task_id` from the named connection, when it still holds
    /// one. A superseded connection's sample is never returned.
    pub fn execution_state(
        &self,
        worker_id: &WorkerId,
        connection_id: &str,
        task_id: &TaskId,
    ) -> Option<ExecutionState> {
        let guard = self
            .execution_states
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        guard.get(worker_id).and_then(|sample| {
            (sample.connection_id == connection_id)
                .then(|| {
                    sample
                        .states
                        .iter()
                        .find(|entry| &entry.task_id == task_id)
                        .map(|entry| entry.state)
                })
                .flatten()
        })
    }

    /// Install a session for a Worker; the caller must already hold the per-Worker fence.
    ///
    /// A handshake uses this after re-authenticating and storing the reported inventory
    /// inside the same fence, so inventory and current connection always come from one
    /// session and a rotate/revoke that committed first is observed before admission.
    pub(crate) fn install_connection(&self, worker_id: WorkerId, live: LiveWorker) {
        let replaced = {
            let mut guard = self
                .connections
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            guard.insert(worker_id.clone(), live)
        };
        if let Some(replaced) = replaced {
            self.control
                .connection_ended(&worker_id, &replaced.connection_id);
            self.set_execution_states(&worker_id, &replaced.connection_id, None);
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
        {
            let mut guard = self
                .connections
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            if guard
                .get(worker_id)
                .is_some_and(|live| live.connection_id == connection_id)
            {
                drop(guard.remove(worker_id));
            }
        }
        self.control.connection_ended(worker_id, connection_id);
        self.set_execution_states(worker_id, connection_id, None);
    }

    /// Drop a Worker's session so its WSS loop closes cleanly.
    pub fn disconnect_worker(&self, worker_id: &WorkerId) {
        let removed = {
            let mut guard = self
                .connections
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            guard.remove(worker_id)
        };
        if let Some(removed) = removed {
            self.control
                .connection_ended(worker_id, &removed.connection_id);
            self.set_execution_states(worker_id, &removed.connection_id, None);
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
        let removed = {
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
            guard.remove(worker_id)
        };
        if let Some(removed) = removed {
            self.control
                .connection_ended(worker_id, &removed.connection_id);
            self.set_execution_states(worker_id, &removed.connection_id, None);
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
        let (control, waiter) =
            self.control
                .begin(worker_id, &live.connection_id, request, message_id)?;
        let outbound = Outbound {
            frame,
            control: Some(control),
        };
        if live.tx.try_send(outbound).is_err() {
            drop(waiter); // removes the entry
            return Err(offline());
        }
        Ok(waiter)
    }

    /// Begin the shutdown drain: refuse new mutations and end open SSE streams.
    pub fn begin_shutdown(&self) {
        self.shutdown.send_replace(true);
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
        };
        let state = HubState::new(config, Arc::new(HubStore::open_in_memory().unwrap()));
        (home, state)
    }

    #[test]
    fn unregister_drops_only_the_departing_execution_sample() {
        let (_home, state) = state();
        let worker = WorkerId::new("0000000000000000");
        let task = TaskId::new("0000000000000001");
        let (tx, _rx) = mpsc::channel(CONNECTION_QUEUE);
        state.install_connection(
            worker.clone(),
            LiveWorker {
                connection_id: "current".into(),
                tx,
            },
        );
        state.set_execution_states(
            &worker,
            "current",
            Some(vec![ExecutionStateSample {
                task_id: task.clone(),
                state: ExecutionState::Idle,
            }]),
        );
        state.unregister_connection(&worker, "previous");
        assert_eq!(
            state.execution_state(&worker, "current", &task),
            Some(ExecutionState::Idle)
        );
        state.unregister_connection(&worker, "current");
        assert!(!state.is_online(&worker));
        assert_eq!(state.execution_state(&worker, "current", &task), None);
    }

    /// A poisoned connection map must still drop the revoked Worker instead of silently
    /// keeping the stale session alive.
    #[test]
    fn poisoning_the_connection_lock_does_not_disable_disconnect() {
        let (_home, state) = state();
        let worker_id = WorkerId::new("0000000000000000");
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
        let worker_id = WorkerId::new("0000000000000000");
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
        let worker_id = WorkerId::new("0000000000000000");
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

        let (_guard, waiter) = state
            .control
            .begin(
                &worker_id,
                "conn_live",
                &TaskControlPayload {
                    task_id: TaskId::new("task_1"),
                    request_id: "req_1".to_string(),
                    operation: ControlOperation::Append,
                    message: Some("more".into()),
                    delivery: None,
                },
                "msg_control",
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
