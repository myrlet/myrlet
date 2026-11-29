//! Shared Hub state: store handle, credentials, live Worker sessions, and event fan-out.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use myrlet_protocol::{HubEventEnvelope, WorkerId};
use myrlet_store::HubStore;
use tokio::sync::{broadcast, mpsc, watch, Semaphore};

use crate::auth::AdminVerifier;
use crate::config::{HubConfig, MAX_CONCURRENT_REQUESTS};
use crate::wakeup::WakeupRotation;

/// Capacity of the in-process Hub event broadcast channel.
const EVENTS_CHANNEL_CAPACITY: usize = 1024;
/// Outbound frame queue depth of one live Worker session.
pub const CONNECTION_QUEUE: usize = 256;

/// One live Worker WSS session bound to a single `connectionEpoch`.
pub struct LiveWorker {
    pub connection_id: String,
    pub epoch: u64,
    pub tx: mpsc::Sender<String>,
}

/// Cloneable Hub state shared by every HTTP and WSS handler.
#[derive(Clone)]
pub struct HubState {
    pub hub_id: String,
    pub store: Arc<HubStore>,
    pub admin: AdminVerifier,
    pub events_tx: broadcast::Sender<HubEventEnvelope>,
    pub connections: Arc<RwLock<HashMap<WorkerId, LiveWorker>>>,
    pub command_permits: Arc<Semaphore>,
    /// `false` while serving, `true` once a shutdown drain has begun.
    shutdown: watch::Sender<bool>,
    pub config: HubConfig,
    /// In-memory rotation cursor for wakeup hints; never persisted.
    pub(crate) wakeup_rotation: Arc<WakeupRotation>,
}

impl HubState {
    /// Build the shared state, including the constant-time Admin verifier.
    pub fn new(config: HubConfig, store: Arc<HubStore>, hub_id: String) -> Self {
        let (events_tx, _) = broadcast::channel(EVENTS_CHANNEL_CAPACITY);
        Self {
            hub_id,
            store,
            admin: AdminVerifier::new(&config.admin_token),
            events_tx,
            connections: Arc::default(),
            command_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            shutdown: watch::Sender::new(false),
            config,
            wakeup_rotation: Arc::new(WakeupRotation::default()),
        }
    }

    /// Fan one committed event out to live subscribers; no receivers is not an error.
    pub fn publish_event(&self, event: Option<HubEventEnvelope>) {
        if let Some(event) = event {
            let _ = self.events_tx.send(event);
        }
    }

    /// Live `(workerId, connectionEpoch)` map used to derive Worker connectivity.
    pub fn online_map(&self) -> HashMap<WorkerId, u64> {
        match self.connections.read() {
            Ok(guard) => guard
                .iter()
                .map(|(id, live)| (id.clone(), live.epoch))
                .collect(),
            Err(_) => HashMap::new(),
        }
    }

    /// Install the newest session for a Worker; any older session is dropped (fenced).
    pub fn register_connection(&self, worker_id: WorkerId, live: LiveWorker) {
        if let Ok(mut guard) = self.connections.write() {
            let _previous = guard.insert(worker_id, live);
        }
    }

    /// Remove a session only while it is still the session for `epoch`.
    pub fn unregister_connection(&self, worker_id: &WorkerId, epoch: u64) {
        if let Ok(mut guard) = self.connections.write() {
            if guard.get(worker_id).is_some_and(|live| live.epoch == epoch) {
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

    /// Queue one frame for a current-epoch session; `false` means no bytes were handed off.
    pub fn send_to_worker(&self, worker_id: &WorkerId, epoch: u64, frame: String) -> bool {
        let Ok(guard) = self.connections.read() else {
            return false;
        };
        match guard.get(worker_id) {
            Some(live) if live.epoch == epoch => live.tx.try_send(frame).is_ok(),
            _ => false,
        }
    }

    /// Begin the shutdown drain: refuse new mutations and end open SSE streams.
    pub fn begin_shutdown(&self) {
        // `send_replace` stores the value even when no SSE stream is subscribed, so
        // `is_shutting_down` and later subscribers always observe the drain.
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
