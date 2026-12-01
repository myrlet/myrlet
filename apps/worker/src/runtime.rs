//! Worker daemon runtime: outbound WSS session, per-Task local store, HTTP reporting.
//!
//! Invariants: a claimed Task is registered durably **before** the Harness starts, a
//! replayed claim reply never runs twice, a post-registration submit failure stays
//! unreported, no terminal verdict is ever fabricated, and no Harness-owned file is ever
//! written here.
//!
//! `worker.yaml` is watched locally. A scheduling-relevant change reconnects so the next
//! `worker.hello` carries the new inventory; a local-only change (`shutdownTimeoutMs`,
//! Executor `path` / `args`) applies without reconnecting. Every committed Task keeps the
//! adapter that admitted it, so a config change never loses a running execution, its
//! cancellation path, or its reporting path.

mod activity;
mod cancel;
mod claims;
mod config_watch;
mod local;
mod maintenance;
mod progress;
mod recovery;
mod reports;
mod results;
mod session;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use myrlet_protocol::inventory::{ExecutorKind, WorkerInventory};
use myrlet_protocol::paths::{ensure_private_dir, MyrletHome, PathError};
use myrlet_protocol::{ClaimTaskRequest, InstanceLock, SlotId, TaskId, WorkerId};
use myrlet_worker::{ExecutorAdapter, HandlingEnded, StoreError, TaskStore};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::{watch, Notify};

use crate::config::WorkerConfig;
use crate::credentials::WorkerCredentials;
use crate::reporting::HubReporter;
use crate::tls::{self, TlsError};
use crate::wss::WssError;

/// Result and Activity poll interval.
const REPORT_POLL: Duration = Duration::from_millis(500);
/// Low-frequency fallback poll for Progress, covering a missed `progress sync` command.
/// Kept slower than the rest so a periodic read never delays Result/Activity/Finish flushes.
const PROGRESS_FALLBACK_POLL: Duration = Duration::from_secs(2);
const INITIAL_BACKOFF: Duration = Duration::from_millis(500);
const MAX_BACKOFF: Duration = Duration::from_secs(10);

/// Owns one Worker's configuration, credentials, adapters, and reporting tasks.
///
/// The handle is cloneable so an observer (tests, or a future local status surface) can
/// inspect the same runtime the run loop owns without a second copy.
#[derive(Clone)]
pub struct WorkerRuntime {
    core: Arc<RuntimeCore>,
}

impl WorkerRuntime {
    /// Pending-claim retry interval used while a lost acknowledgement is unexplained.
    pub const CLAIM_RETRY_INTERVAL: Duration = Duration::from_secs(1);
}

/// The live, reloadable half of the runtime: current config, reported inventory, adapters.
///
/// Claim admission reads this one snapshot, so the Slot selected for a claim and the
/// adapters used to admit it always come from the same configuration.
pub(super) struct RuntimeState {
    pub(super) config: WorkerConfig,
    pub(super) inventory: WorkerInventory,
    pub(super) adapters: HashMap<ExecutorKind, Arc<dyn ExecutorAdapter>>,
}

/// One claim the Worker has sent and not yet resolved: the same Task and Slot are retried
/// against the new connection token after a reconnect.
pub(super) struct PendingClaim {
    pub(super) request: ClaimTaskRequest,
    pub(super) adapter: Arc<dyn ExecutorAdapter>,
    /// The claim has reached (or is reaching) the Hub at least once. A sent claim keeps its
    /// recovery rules even after drain begins; only an unsent claim is dropped by drain.
    pub(super) sent: bool,
}

pub(super) struct RuntimeCore {
    pub(super) home: MyrletHome,
    /// Held for the runtime's lifetime so a second Worker on this `MYRLET_HOME` fails closed.
    pub(super) _lock: InstanceLock,
    pub(super) state: RwLock<RuntimeState>,
    pub(super) creds: WorkerCredentials,
    pub(super) store: Arc<TaskStore>,
    pub(super) reporter: Arc<HubReporter>,
    pub(super) tls: Arc<rustls::ClientConfig>,
    /// The current in-memory `connectionId`; `None` while no session is established.
    connection: Mutex<Option<String>>,
    pub(super) reconnect: Notify,
    pub(super) shutting_down: AtomicBool,
    /// Drain mode: no new wakeup is accepted and no new claim is admitted, while the
    /// session, heartbeats, cancellations, and in-flight reports continue normally. Set by
    /// `SIGUSR1`; never persisted, so a restart clears it.
    ///
    /// The ordering between drain and claim send is established by `pending_claim`'s own
    /// lock, not by this atomic: a claim is *decided* under that lock (see
    /// `retry_pending_claim`), and `begin_drain` flips this flag under the same lock, so the
    /// check "is draining?" and "send this claim" are one atomic step.
    pub(super) draining: AtomicBool,
    /// One async lock per Task, so a poll, exit, flush, or manual sync never overtakes
    /// another for the same Task. In memory only; a restart re-reads the store.
    pub(super) reconciliation: Mutex<HashMap<TaskId, Arc<tokio::sync::Mutex<()>>>>,
    /// The adapter that admitted each committed Task, so a config swap never strands an
    /// execution's cancellation or reporting path.
    pub(super) task_adapters: Mutex<HashMap<TaskId, Arc<dyn ExecutorAdapter>>>,
    /// Incremental Activity state for the Tasks this process is handling.
    pub(super) activity: Mutex<activity::ActivityMap>,
    /// Harness process spawn time per Task, for the run record.
    pub(super) started_at: Mutex<HashMap<TaskId, i64>>,
    pub(super) pending_claim: Mutex<Option<PendingClaim>>,
    /// A claim HTTP request is outstanding, even though the session selected its Slot.
    pub(super) claim_in_flight: AtomicBool,
    pub(super) on_exit: UnboundedSender<HandlingEnded>,
    pub(super) on_exit_rx: Mutex<Option<UnboundedReceiver<HandlingEnded>>>,
}

impl WorkerRuntime {
    /// Prepare managed directories, the per-Task store, adapters, and verified transport.
    pub fn new(
        home: MyrletHome,
        config: WorkerConfig,
        credentials: WorkerCredentials,
    ) -> Result<Self, RuntimeError> {
        // The lock precedes every other Worker path: directories, store, and socket.
        let lock = InstanceLock::acquire(&home.worker_lock())?;
        ensure_private_dir(&home.worker_dir())?;
        let store = TaskStore::open(home.worker_tasks_dir())?;
        let inventory = config.inventory();
        let adapters = config.build_adapters().into_iter().collect();
        let ca_file = config.hub_ca_file.clone();
        let reporter = HubReporter::new(
            config.hub.clone(),
            credentials.credential.clone(),
            tls::build_http_client(ca_file.as_deref())?,
        );
        let tls_config = tls::build_tls_config(ca_file.as_deref())?;
        let (on_exit, on_exit_rx) = mpsc::unbounded_channel();
        Ok(Self {
            core: Arc::new(RuntimeCore {
                home,
                _lock: lock,
                state: RwLock::new(RuntimeState {
                    config,
                    inventory,
                    adapters,
                }),
                creds: credentials,
                store: Arc::new(store),
                reporter: Arc::new(reporter),
                tls: tls_config,
                connection: Mutex::new(None),
                reconnect: Notify::new(),
                shutting_down: AtomicBool::new(false),
                draining: AtomicBool::new(false),
                reconciliation: Mutex::new(HashMap::new()),
                task_adapters: Mutex::new(HashMap::new()),
                activity: Mutex::new(HashMap::new()),
                started_at: Mutex::new(HashMap::new()),
                pending_claim: Mutex::new(None),
                claim_in_flight: AtomicBool::new(false),
                on_exit,
                on_exit_rx: Mutex::new(Some(on_exit_rx)),
            }),
        })
    }

    /// Run until `shutdown` is signalled: recover, reconnect on loss, drain on exit.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) -> Result<(), RuntimeError> {
        let (exit_task, report_task, probe_task) = Arc::clone(&self.core).spawn_reports();
        let maintenance = tokio::spawn({
            let core = Arc::clone(&self.core);
            async move { core.run_maintenance().await }
        });
        let socket_path = self.core.home.worker_control_socket();
        let control = tokio::spawn({
            let core = Arc::clone(&self.core);
            async move { local::serve(core, &socket_path).await }
        });
        let watcher = tokio::spawn({
            let core = Arc::clone(&self.core);
            async move { core.watch_config().await }
        });
        let drain_signal = tokio::spawn({
            let core = Arc::clone(&self.core);
            async move { core.watch_drain_signal().await }
        });
        Arc::clone(&self.core).recover().await;
        let result = self.core.connect_loop(&mut shutdown).await;
        if result.is_ok() {
            self.core.drain().await;
        }
        watcher.abort();
        drain_signal.abort();
        control.abort();
        exit_task.abort();
        report_task.abort();
        probe_task.abort();
        maintenance.abort();
        result
    }

    /// Operator-configured graceful shutdown drain bound.
    pub fn shutdown_timeout_ms(&self) -> u64 {
        self.core.shutdown_timeout_ms()
    }

    /// Registered Task records (observability + tests).
    #[doc(hidden)]
    pub fn retained_task_count(&self) -> usize {
        self.core.store.load_all().len()
    }

    /// Put the Worker into drain mode without exiting it (observability + tests).
    #[doc(hidden)]
    pub fn begin_drain(&self) {
        self.core.begin_drain();
    }

    /// Whether the Worker is currently draining (observability + tests).
    #[doc(hidden)]
    pub fn is_draining(&self) -> bool {
        self.core.is_draining()
    }

    /// Whether a claim is currently pending, and whether it already reached the Hub
    /// (observability + tests, for the drain/claim race).
    #[doc(hidden)]
    pub fn pending_claim_sent(&self) -> Option<bool> {
        self.core
            .pending_claim
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|pending| pending.sent)
    }

    /// Occupied Slots (observability + tests).
    #[doc(hidden)]
    pub fn occupied_slots(&self) -> Vec<SlotId> {
        self.core.store.occupied_slots()
    }

    /// Number of adapters still pinned to committed Tasks (observability + tests).
    #[doc(hidden)]
    pub fn pinned_adapter_count(&self) -> usize {
        self.core
            .task_adapters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }
}

/// Resolve when the process receives `SIGTERM` or `SIGINT`.
pub async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let (Ok(mut terminate), Ok(mut interrupt)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) else {
            return;
        };
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

impl RuntimeCore {
    /// The live config/inventory/adapters. Callers never hold this guard across an await.
    pub(super) fn state(&self) -> std::sync::RwLockReadGuard<'_, RuntimeState> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn inventory(&self) -> WorkerInventory {
        self.state().inventory.clone()
    }

    pub(super) fn hub_url(&self) -> String {
        self.state().config.hub.clone()
    }

    pub(super) fn shutdown_timeout_ms(&self) -> u64 {
        self.state().config.shutdown_timeout_ms()
    }

    /// The current connection token, or `None` while no session is established.
    pub(super) fn connection_id(&self) -> Option<String> {
        self.connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Record the token `hub.welcome` provided.
    pub(super) fn set_connection(&self, connection_id: String) {
        *self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(connection_id);
    }

    /// Drop the session token. Reports then wait for the next `hub.welcome`.
    pub(super) fn clear_connection(&self) {
        *self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Enter drain mode: stop taking new work, keep serving existing work.
    ///
    /// The flag is set while holding the `pending_claim` lock — the same lock
    /// `retry_pending_claim` uses to *decide* whether a claim may be sent. That makes "drain
    /// is set" and "this claim was chosen to be sent" mutually ordered: either the decision
    /// happened first (the claim is sent and, if it wins, adopted), or drain happened first
    /// (the decision observes it and no new claim leaves).
    pub(super) fn begin_drain(&self) {
        let _pending = self
            .pending_claim
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !self
            .draining
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            tracing::info!("worker is draining: no new wakeup or claim, in-flight work continues");
        }
    }

    /// Whether the Worker is draining new work.
    pub(super) fn is_draining(&self) -> bool {
        self.draining.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Put the Worker into drain mode when the process receives `SIGUSR1`.
    ///
    /// Drain is a lighter step than shutdown: the Worker stays connected and finishes its
    /// in-flight Tasks, but takes no new ones. `SIGTERM` / `SIGINT` still ends the process.
    pub(super) async fn watch_drain_signal(self: Arc<Self>) {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            match signal(SignalKind::user_defined1()) {
                Ok(mut drain) => {
                    while drain.recv().await.is_some() {
                        self.begin_drain();
                    }
                }
                Err(error) => tracing::warn!(%error, "SIGUSR1 listener unavailable"),
            }
        }
        #[cfg(not(unix))]
        {
            std::future::pending::<()>().await;
        }
    }

    /// A write was rejected with `409 StaleWrite` for `used`: if that token is still the
    /// current one, it is superseded, so drop it and reconnect to obtain the new token.
    pub(super) fn stale_write(&self, used: &str) {
        let mut connection = self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if connection.as_deref() == Some(used) {
            *connection = None;
            drop(connection);
            self.reconnect.notify_one();
        }
    }

    /// The adapter that admitted one Task, if this process pinned it.
    pub(super) fn pinned_adapter(&self, task_id: &TaskId) -> Option<Arc<dyn ExecutorAdapter>> {
        self.task_adapters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(task_id)
            .cloned()
    }

    pub(super) fn release_adapter(&self, task_id: &TaskId) {
        self.task_adapters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(task_id);
    }

    /// Connect, serve one session, and back off before reconnecting.
    async fn connect_loop(&self, shutdown: &mut watch::Receiver<bool>) -> Result<(), RuntimeError> {
        let mut backoff = INITIAL_BACKOFF;
        loop {
            if *shutdown.borrow() {
                return Ok(());
            }
            match self.session(shutdown).await {
                Ok(session::Outcome::Shutdown) => return Ok(()),
                Ok(session::Outcome::Lost) => backoff = INITIAL_BACKOFF,
                Err(error) => tracing::warn!(%error, "worker session ended with an error"),
            }
            self.clear_connection();
            let closed = tokio::select! {
                () = tokio::time::sleep(backoff) => {
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                    false
                }
                changed = shutdown.changed() => changed.is_err(),
            };
            if closed || *shutdown.borrow() {
                return Ok(());
            }
        }
    }
}

/// Runtime failures that end a connection attempt or the whole Worker.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Path(#[from] PathError),
    #[error(transparent)]
    Lock(#[from] myrlet_protocol::LockError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Tls(#[from] TlsError),
    #[error(transparent)]
    Wss(#[from] WssError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Report(#[from] crate::reporting::ReportError),
    #[error(transparent)]
    Config(#[from] crate::config::ConfigError),
    #[error("hub.welcome named worker {reported} but this Worker is {expected}")]
    WorkerMismatch {
        reported: WorkerId,
        expected: WorkerId,
    },
    #[error("hub.welcome named hub {reported:?} but the credential is bound to {expected:?}")]
    HubMismatch { reported: String, expected: String },
    #[error("hub.welcome issued no connection id")]
    NoConnectionId,
    #[error("the Hub closed the connection before hub.welcome")]
    NoWelcome,
}
