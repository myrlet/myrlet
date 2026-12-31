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
use crate::config::{
    HubConfig, MAX_CONCURRENT_REQUESTS, MAX_CONCURRENT_STREAMS, MAX_CONCURRENT_TRANSFERS,
};
use crate::control_relay::{ControlGuard, ControlRelay, ControlWaiter};
use crate::wakeup::WakeupSignals;
use crate::webhooks::Webhooks;

mod events;
mod gates;
mod outbound;
mod presence;
mod session;

#[cfg(test)]
mod tests;

pub use outbound::{ConnectionPresence, LiveWorker, Outbound, CONNECTION_QUEUE};
/// SSE invalidation hint emitted when a Worker's presence (online/offline) changes. A
/// replacement connection keeps the Worker online, so it emits no hint.
pub use store::workers::EVENT_WORKER_PRESENCE;

/// Per-Worker serialization fence that orders connection replacement against a session's
/// own observation of "am I still current?" and its state mutation.
///
/// `register_connection` and every state-mutating WSS frame take the same per-Worker lock,
/// so a frame that read "current" can never be interleaved after a newer connection has
/// installed itself. Frame handling holds the fence across exactly one current-connection
/// re-check plus one Hub mutation, and never across reply I/O, so a superseded session
/// cannot mutate Hub state and a new connection is never blocked by a slow socket.
type Fence = Weak<AsyncMutex<()>>;

/// Cloneable Hub state shared by every HTTP and WSS handler.
#[derive(Clone)]
pub struct HubState {
    pub store: Arc<HubStore>,
    /// The concrete origin this Hub is reached at. Never secret.
    pub public_origin: String,
    /// Monotonic positioned events with the bounded replay ring and live fan-out.
    pub events: Arc<EventBroadcaster>,
    connections: Arc<RwLock<HashMap<WorkerId, LiveWorker>>>,
    /// One weak fence per Worker, created on first use and pruned once no caller holds a
    /// strong reference; active callers keep the lock alive through their guard.
    fences: Arc<Mutex<HashMap<WorkerId, Fence>>>,
    /// Per-Inbox-message serialization for the one durable answer and withdrawal race;
    /// weak entries are pruned so the map stays bounded by active mutations.
    inbox_gates: Arc<Mutex<HashMap<String, Weak<AsyncMutex<()>>>>>,
    /// Only currently transferring Artifact IDs. DELETE defers while an earlier
    /// publication is unresolved, even when the caller abandoned its response.
    pub(crate) uploads: Arc<Mutex<HashSet<(TaskId, String)>>>,
    pub command_permits: Arc<Semaphore>,
    pub stream_permits: Arc<Semaphore>,
    pub transfer_permits: Arc<Semaphore>,
    #[cfg(test)]
    pub(crate) response_test_gate: Arc<Semaphore>,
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
    pub(crate) connection_ended: Arc<Notify>,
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
            stream_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_STREAMS)),
            transfer_permits: Arc::new(Semaphore::new(MAX_CONCURRENT_TRANSFERS)),
            #[cfg(test)]
            response_test_gate: Arc::new(Semaphore::new(1)),
            shutdown: watch::Sender::new(false),
            config,
            mcp_oauth,
            mcp_events,
            wakeup_signals: Arc::default(),
            wakeup_notify: Arc::new(Notify::new()),
            connection_ended: Arc::default(),
            control: Arc::new(ControlRelay::new(std::time::Duration::from_millis(
                CONTROL_REPLY_TIMEOUT_MS,
            ))),
            chat_rate: Arc::new(ChatRateLimiter::default()),
            webhooks,
            live_presence: Arc::default(),
            metrics: Arc::default(),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn use_local_mcp_event_callbacks_for_test(&mut self, attempt_timeout: std::time::Duration) {
        self.mcp_events = Arc::new(crate::mcp::events::McpEvents::for_test(attempt_timeout));
    }
}

/// Current Unix time in milliseconds, shared with the Worker binary.
pub use protocol::now_ms;
