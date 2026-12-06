//! Worker daemon runtime: outbound WSS session, per-Task local store, HTTP reporting.
//!
//! Invariants: a claimed Task is registered durably **before** the Harness starts, a
//! replayed claim reply never runs twice, a post-registration submit failure is reported
//! through Finish, no terminal verdict is ever fabricated, and no Harness-owned file is ever
//! written here.
//!
//! State ownership:
//!
//! - [`session_coordinator::SessionCoordinator`] owns the current connection token, the one
//!   pending claim, its attempt state, and the drain flag.
//! - [`registry::ActiveTaskRegistry`] owns per-Task adapter, Activity, start stamp, and one
//!   independent reconciliation lock per Task.
//!
//! Neither shares a mutex with the other or with unrelated Task state.
//!
//! `worker.yaml` is watched locally. A scheduling-relevant change reconnects so the next
//! `worker.hello` carries the new inventory; a local-only change (`shutdownTimeoutMs`,
//! Executor `path` / `args`) applies without reconnecting.
//!
//! `RuntimeCore` methods live beside their concern under `runtime/`: session, claims,
//! reports, progress, results, recovery, maintenance, cancel, shutdown, local, config_watch,
//! and the shared pending-intent/stamp rules in `intent`.

mod activity;
mod archive_sync;
mod blocking;
mod cancel;
mod claims;
mod config_watch;
mod deliverables;
mod intent;
mod local;
mod maintenance;
mod progress;
mod recovery;
mod registry;
mod reports;
mod results;
mod session;
mod session_coordinator;
mod shutdown;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use myrlet_protocol::{ensure_private_dir, MyrletHome, PathError};
use myrlet_protocol::{ExecutorKind, WorkerInventory};
use myrlet_protocol::{InstanceLock, WorkerId};
use myrlet_worker::{ExecutorAdapter, HandlingEnded, StoreError, TaskStore};
use tokio::sync::{mpsc, watch, Notify};

use crate::boundary::{self, Boundary};
use crate::config::WorkerConfig;
use crate::credentials::WorkerCredentials;
use crate::reporting::HubReporter;
use crate::tls::{self, TlsError};
use crate::wss::WssError;

use registry::ActiveTaskRegistry;
use session_coordinator::SessionCoordinator;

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

/// The live, reloadable half of the runtime: current config, reported inventory, adapters.
///
/// Claim admission reads this one snapshot, so the Slot selected for a claim and the
/// adapters used to admit it always come from the same configuration.
pub(super) struct RuntimeState {
    pub(super) config: WorkerConfig,
    pub(super) inventory: WorkerInventory,
    pub(super) adapters: HashMap<ExecutorKind, Arc<dyn ExecutorAdapter>>,
}

pub(super) struct RuntimeCore {
    pub(super) home: MyrletHome,
    /// The startup execution-boundary decision, re-checked before the first session is used.
    pub(super) boundary: Boundary,
    /// Held for the runtime's lifetime so a second Worker on this `MYRLET_HOME` fails closed.
    pub(super) _lock: InstanceLock,
    pub(super) state: RwLock<RuntimeState>,
    pub(super) creds: WorkerCredentials,
    pub(super) store: Arc<TaskStore>,
    pub(super) reporter: Arc<HubReporter>,
    pub(super) tls: Arc<rustls::ClientConfig>,
    /// Current connection token, pending claim, and drain flag, decided as one step.
    pub(super) session: SessionCoordinator,
    pub(super) reconnect: Notify,
    pub(super) shutting_down: AtomicBool,
    /// Per-Task adapter, Activity, start stamp, and reconciliation lock.
    pub(super) registry: ActiveTaskRegistry,
    /// Bounded: end-of-handling is never dropped under backpressure.
    pub(super) on_exit: mpsc::Sender<HandlingEnded>,
    pub(super) on_exit_rx: Mutex<Option<mpsc::Receiver<HandlingEnded>>>,
}

impl WorkerRuntime {
    /// Prepare managed directories, the per-Task store, adapters, and verified transport.
    ///
    /// The one-time `TaskStore::open` scan runs here at process construction. In the
    /// production `run` command this happens before the Tokio runtime starts, so it never
    /// occupies a Tokio worker thread; all later durable writes and recursive prunes run on
    /// the blocking pool (see [`blocking`]).
    ///
    /// `boundary` is the daemon's already-resolved execution-boundary decision; [`run`] only
    /// re-evaluates it, so a caller can never construct a runtime that skips the first check.
    pub fn new(
        home: MyrletHome,
        config: WorkerConfig,
        credentials: WorkerCredentials,
        boundary: Boundary,
    ) -> Result<Self, RuntimeError> {
        // The lock precedes every other Worker path: directories, store, and socket.
        let lock = InstanceLock::acquire(&home.worker_lock())?;
        ensure_private_dir(&home.worker_dir())?;
        let store = TaskStore::open(home.worker_tasks_dir())?;
        store.reconcile_deliverables()?;
        let inventory = config.inventory();
        let adapters = config.build_adapters().into_iter().collect();
        tls::warn_plaintext_hub(&config.hub);
        let ca_file = config.hub_ca_file.clone();
        let reporter = HubReporter::new(
            config.hub.clone(),
            credentials.credential.clone(),
            tls::build_http_client(ca_file.as_deref())?,
        );
        let tls_config = tls::build_tls_config(ca_file.as_deref())?;
        let (on_exit, on_exit_rx) = mpsc::channel(myrlet_worker::EXIT_CHANNEL_CAPACITY);
        Ok(Self {
            core: Arc::new(RuntimeCore {
                home,
                boundary,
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
                session: SessionCoordinator::default(),
                reconnect: Notify::new(),
                shutting_down: AtomicBool::new(false),
                registry: ActiveTaskRegistry::default(),
                on_exit,
                on_exit_rx: Mutex::new(Some(on_exit_rx)),
            }),
        })
    }

    /// Run until `shutdown` is signalled: connect, serve, reconnect on loss, drain on exit.
    ///
    /// Startup is fail-closed. Reporting, maintenance, restart recovery, the local control
    /// socket, and the session itself all wait for one authenticated `hub.welcome`; only the
    /// configuration watcher and the drain listener run earlier, because the first can reveal
    /// a scheduling race in the handshake and the second must exist before `SIGUSR1`. A refused
    /// connect, TLS or DNS failure, an authentication failure, a mismatched Hub or Worker
    /// identity, a missing or invalid welcome, a handshake timeout, or a Hub that disconnects
    /// first returns an error and a non-zero exit instead of retrying. Only after that first
    /// session does an ordinary disconnect become the existing reconnecting runtime state.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) -> Result<(), RuntimeError> {
        // Phase A — startup. Nothing operational exists yet: no reporting, maintenance, or
        // recovery task, no control socket, and no Task work, until one authenticated
        // `hub.welcome` is accepted.
        let mut background = Background::start(&self.core);
        let first = match self.core.establish_initial(&mut shutdown).await {
            Ok(Some(handshake)) => match self.core.recheck_boundary() {
                // A Hub created under this data root during the handshake is a footprint the
                // first guard could not see; re-apply the rule before serving.
                Ok(()) => handshake,
                Err(error) => {
                    background.stop();
                    return Err(error);
                }
            },
            // A signal during the handshake is a clean shutdown, like any other.
            Ok(None) => {
                background.stop();
                return Ok(());
            }
            Err(error) => {
                background.stop();
                return Err(error);
            }
        };

        // Phase B — normal runtime. The first session exists, so an ordinary disconnect keeps
        // the process and its background work alive and reconnects with the existing backoff.
        background.start_reporting(&self.core);
        let listener = match local::bind(&self.core.home.worker_control_socket()) {
            Ok(listener) => listener,
            Err(error) => {
                background.stop();
                return Err(error);
            }
        };
        Arc::clone(&self.core).recover().await;
        let mut control = tokio::spawn({
            let core = Arc::clone(&self.core);
            async move { local::serve(core, listener).await }
        });
        let result = tokio::select! {
            result = self.core.connect_loop(&mut shutdown, Some(first)) => result,
            // The control channel is part of the Worker's fail-closed surface: losing it
            // stops the runtime instead of leaving a Worker without its local channel.
            _ = &mut control => Err(RuntimeError::ControlTask(
                "control socket task stopped".to_owned(),
            )),
        };
        if result.is_ok() {
            self.core.drain().await;
        }
        control.abort();
        background.stop();
        result
    }

    /// Operator-configured graceful shutdown drain bound.
    pub fn shutdown_timeout_ms(&self) -> u64 {
        self.core.shutdown_timeout_ms()
    }
}

/// The runtime tasks that do not own the session, kept in one place so every exit path stops
/// exactly the same set and a new task cannot be forgotten.
struct Background {
    maintenance: Option<tokio::task::JoinHandle<()>>,
    config_watch: tokio::task::JoinHandle<()>,
    drain_signal: tokio::task::JoinHandle<()>,
    exit: Option<tokio::task::JoinHandle<()>>,
    poller: Option<tokio::task::JoinHandle<()>>,
    probe: Option<tokio::task::JoinHandle<()>>,
}

impl Background {
    /// Start only the tasks that must observe the handshake itself.
    ///
    /// The configuration watcher makes a scheduling change that lands between `worker.hello`
    /// and `hub.welcome` visible, and the drain listener must be installed before a `SIGUSR1`
    /// can arrive (its default action would otherwise terminate the process). Neither exposes
    /// readiness, so both run during startup.
    fn start(core: &Arc<RuntimeCore>) -> Self {
        let config_watch = tokio::spawn({
            let core = Arc::clone(core);
            async move { core.watch_config().await }
        });
        let drain_signal = tokio::spawn({
            let core = Arc::clone(core);
            async move { core.watch_drain_signal().await }
        });
        Self {
            maintenance: None,
            config_watch,
            drain_signal,
            exit: None,
            poller: None,
            probe: None,
        }
    }

    /// Start the reporting, maintenance, and Slot-probe tasks of an established Worker.
    fn start_reporting(&mut self, core: &Arc<RuntimeCore>) {
        let (exit, poller, probe) = Arc::clone(core).spawn_reports();
        self.maintenance = Some(tokio::spawn({
            let core = Arc::clone(core);
            async move { core.run_maintenance().await }
        }));
        self.exit = Some(exit);
        self.poller = Some(poller);
        self.probe = Some(probe);
    }

    fn stop(self) {
        self.config_watch.abort();
        self.drain_signal.abort();
        for task in [self.maintenance, self.exit, self.poller, self.probe]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
    }
}

impl RuntimeCore {
    /// Establish the first session, retrying only a local configuration race.
    ///
    /// A scheduling change that lands between `worker.hello` and `hub.welcome` makes that
    /// handshake report stale inventory. That is not a Hub availability failure, so startup
    /// reconnects once with the new inventory instead of exiting. The retry is bounded to that
    /// one race: a repeated stale inventory (a configuration still changing under a slow Hub)
    /// is reported as a startup error rather than an unbounded loop. Every Hub, TLS,
    /// authentication, identity, and timeout failure still fails startup on its first attempt.
    ///
    /// `None` means shutdown was requested during the handshake; that is a clean exit, not a
    /// failed connection.
    pub(super) async fn establish_initial(
        &self,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<Option<session::Handshake>, RuntimeError> {
        match self.establish(shutdown).await {
            Err(RuntimeError::InventoryChanged) => self.establish(shutdown).await,
            result => result,
        }
    }

    /// Re-apply the execution-boundary rule immediately before the first authenticated session
    /// is treated as ready.
    ///
    /// The daemon checks once before it starts; a Hub created under the same `MYRLET_HOME`
    /// while the Worker was connecting would otherwise make the first check obsolete. A root
    /// that gained a footprint and never had the explicit consent must fail startup, not run
    /// with an unacknowledged shared boundary.
    pub(super) fn recheck_boundary(&self) -> Result<(), RuntimeError> {
        // A footprint that appeared without consent fails startup here, with the same block
        // the initial check gives. Losing a footprint is benign — the root became standalone —
        // so it is reported but does not stop a Worker that was already acceptable.
        let current = boundary::resolve(&self.home).map_err(RuntimeError::Boundary)?;
        if current != self.boundary {
            tracing::info!(
                ?current,
                "the MYRLET_HOME execution boundary changed during startup"
            );
        }
        if current == Boundary::Shared {
            boundary::warn_shared();
        }
        Ok(())
    }
}

/// Resolve when the process receives `SIGTERM` or `SIGINT`.
///
/// A signal registration failure must never turn into an immediate clean shutdown: that would
/// make the Worker exit without draining and without an error. Log the failure and stay
/// pending so the process keeps running until an operator intervenes.
pub async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) {
            (Ok(mut terminate), Ok(mut interrupt)) => {
                tokio::select! {
                    _ = terminate.recv() => {}
                    _ = interrupt.recv() => {}
                }
            }
            (Err(error), _) | (_, Err(error)) => {
                tracing::error!(
                    %error,
                    "shutdown signal registration failed; the Worker keeps running"
                );
                std::future::pending::<()>().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(
                %error,
                "shutdown signal registration failed; the Worker keeps running"
            );
            std::future::pending::<()>().await;
        }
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

    /// Enter drain mode: stop taking new work, keep serving existing work.
    ///
    /// The flag is set under the same coordinator lock that decides whether a claim is sent.
    /// That makes "drain is set" and "this claim was chosen to be sent" mutually ordered:
    /// either the decision happened first (the claim is attempted and, if it wins, adopted),
    /// or drain happened first (the decision drops a never-attempted claim and sends none).
    pub(super) fn begin_drain(&self) {
        if self.session.begin_drain() {
            tracing::info!("worker is draining: no new wakeup or claim, in-flight work continues");
        }
    }

    /// Put the Worker into drain mode when the process receives `SIGUSR1`.
    ///
    /// Drain is a lighter step than shutdown: the Worker stays connected and finishes its
    /// in-flight Tasks, but takes no new ones. `SIGTERM` / `SIGINT` still ends the process.
    pub(super) async fn watch_drain_signal(self: Arc<Self>) {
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

    /// A write was rejected with `409 StaleWrite` for `used`: if that token is still the
    /// current one, it is superseded, so drop it and reconnect to obtain the new token.
    pub(super) fn stale_write(&self, used: &str) {
        if self.session.stale_write(used) {
            self.reconnect.notify_one();
        }
    }

    /// Connect, serve one session, and back off before reconnecting.
    async fn connect_loop(
        &self,
        shutdown: &mut watch::Receiver<bool>,
        mut first: Option<session::Handshake>,
    ) -> Result<(), RuntimeError> {
        let mut backoff = INITIAL_BACKOFF;
        loop {
            if *shutdown.borrow() {
                return Ok(());
            }
            let outcome = match first.take() {
                Some(handshake) => self.serve_session(handshake, shutdown).await,
                None => self.session(shutdown).await,
            };
            match outcome {
                Ok(session::Outcome::Shutdown) => return Ok(()),
                Ok(session::Outcome::Lost) => backoff = INITIAL_BACKOFF,
                Err(
                    error
                    @ (RuntimeError::HubMismatch { .. } | RuntimeError::WorkerMismatch { .. }),
                ) => {
                    return Err(error);
                }
                Err(error) => tracing::warn!(%error, "worker session ended with an error"),
            }
            self.session.clear_connection();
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
    #[error("no authenticated Hub session within the handshake bound")]
    HandshakeTimeout,

    #[error("worker.yaml changed during the handshake; reconnecting to report the new inventory")]
    InventoryChanged,
    #[error("worker control socket {path:?} is unusable: {source}")]
    ControlSocket {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("worker control socket task failed: {0}")]
    ControlTask(String),
    #[error("{0}")]
    Boundary(String),
}
