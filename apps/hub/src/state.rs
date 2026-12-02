//! Shared Hub state: store handle, credentials, live Worker connections, and event fan-out.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use myrlet_protocol::WorkerId;
use myrlet_store::HubStore;
use tokio::sync::{mpsc, watch, Mutex as AsyncMutex, Semaphore};

use myrlet_protocol::HubEventEnvelope;

use crate::auth::AdminVerifier;
use crate::config::{HubConfig, MAX_CONCURRENT_REQUESTS};
use crate::wakeup::{WakeupRotation, WakeupScanCursor};

/// Outbound frame queue depth of one live Worker session.
pub const CONNECTION_QUEUE: usize = 256;

/// One live Worker WSS session. Its opaque `connection_id` is the current connection token
/// every Worker HTTP write must present; a superseded session is dropped and closed.
pub struct LiveWorker {
    pub connection_id: String,
    pub tx: mpsc::Sender<String>,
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
    pub hub_id: String,
    pub store: Arc<HubStore>,
    pub admin: AdminVerifier,
    /// A commit wakes subscribers to re-read the ordered event log.
    pub events_tx: watch::Sender<u64>,
    connections: Arc<RwLock<HashMap<WorkerId, LiveWorker>>>,
    /// One fence per Worker, created on first use and retained for the process lifetime so
    /// a frame and a concurrent `register_connection` always contend on the same lock.
    fences: Arc<Mutex<HashMap<WorkerId, Fence>>>,
    pub command_permits: Arc<Semaphore>,
    /// `false` while serving, `true` once a shutdown drain has begun.
    shutdown: watch::Sender<bool>,
    pub config: HubConfig,
    /// In-memory rotation cursor for wakeup hints; never persisted.
    pub(crate) wakeup_rotation: Arc<WakeupRotation>,
    /// In-memory page cursor of the bounded wakeup scan; never persisted.
    pub(crate) wakeup_cursor: Arc<AsyncMutex<WakeupScanCursor>>,
}

impl HubState {
    /// Build the shared state, including the constant-time Admin verifier.
    pub fn new(config: HubConfig, store: Arc<HubStore>, hub_id: String) -> Self {
        let (events_tx, _) = watch::channel(0u64);
        Self {
            hub_id,
            store,
            admin: AdminVerifier::new(&config.admin_token),
            events_tx,
            connections: Arc::default(),
            fences: Arc::default(),
            command_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            shutdown: watch::Sender::new(false),
            config,
            wakeup_rotation: Arc::new(WakeupRotation::default()),
            wakeup_cursor: Arc::new(AsyncMutex::new(WakeupScanCursor::default())),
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
        match self.connections.read() {
            Ok(guard) => guard.keys().cloned().collect(),
            Err(_) => HashSet::new(),
        }
    }

    /// Whether `worker_id` holds a live connection.
    pub fn is_online(&self, worker_id: &WorkerId) -> bool {
        self.connections
            .read()
            .map(|guard| guard.contains_key(worker_id))
            .unwrap_or(false)
    }

    /// The `connection_id` of a Worker's current connection, when it is online.
    pub fn current_connection(&self, worker_id: &WorkerId) -> Option<String> {
        self.connections
            .read()
            .ok()?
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

    /// Install a session for a Worker; the caller must already hold the per-Worker fence.
    ///
    /// A handshake uses this after re-authenticating and storing the reported inventory
    /// inside the same fence, so inventory and current connection always come from one
    /// session and a rotate/revoke that committed first is observed before admission.
    pub(crate) fn install_connection(&self, worker_id: WorkerId, live: LiveWorker) {
        if let Ok(mut guard) = self.connections.write() {
            let _previous = guard.insert(worker_id, live);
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
    pub fn unregister_connection(&self, worker_id: &WorkerId, connection_id: &str) {
        if let Ok(mut guard) = self.connections.write() {
            if guard
                .get(worker_id)
                .is_some_and(|live| live.connection_id == connection_id)
            {
                guard.remove(worker_id);
            }
        }
    }

    /// Drop a Worker's session so its WSS loop closes cleanly.
    pub fn disconnect_worker(&self, worker_id: &WorkerId) {
        let _removed = match self.connections.write() {
            Ok(mut guard) => guard.remove(worker_id),
            Err(_) => None,
        };
    }

    /// Queue one frame for the Worker's current connection; `false` means no bytes were sent.
    pub fn send_to_worker(&self, worker_id: &WorkerId, frame: String) -> bool {
        let Ok(guard) = self.connections.read() else {
            return false;
        };
        match guard.get(worker_id) {
            Some(live) => live.tx.try_send(frame).is_ok(),
            None => false,
        }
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

/// Current Unix time in milliseconds.
pub fn now_ms() -> i64 {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    i64::try_from(millis).unwrap_or(i64::MAX)
}
