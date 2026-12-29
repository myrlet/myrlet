//! Worker daemon runtime: outbound WSS session, per-Task local store, HTTP reporting.
//!
//! Invariants: a claimed Task is registered durably **before** the Harness starts, a
//! replayed claim reply never runs twice, a post-registration submit failure is reported as a
//! zero-round `terminated` diagnostic followed by Finish, no terminal verdict is ever
//! fabricated, and no Harness-owned file is ever written here.
//!
//! State ownership:
//!
//! - [`session_coordinator::SessionCoordinator`] owns the current connection token, the one
//!   pending claim, its attempt state, and the drain flag.
//! - [`registry::ActiveTaskRegistry`] owns per-Task Activity, and one
//!   independent reconciliation lock per Task.
//!
//! Neither shares a mutex with the other or with unrelated Task state.
//!
//! Reload swaps settings for new claims while live Tasks retain their adapters.
//!
//! `RuntimeCore` methods live beside their concern under `runtime/`: session, claims,
//! reports, progress, results, recovery, maintenance, cancel, control, shutdown, local,
//! and the shared pending-intent/stamp rules in `intent`.

mod activity;
mod admission;
mod archive_sync;
mod blocking;
mod cancel;
mod claims;
mod context;
mod control;
mod deliverables;
mod intent;
mod lifecycle;
mod local;
mod maintenance;
mod metrics;
mod progress;
mod recovery;
mod registry;
mod reload;
mod reports;
mod results;
mod session;
mod session_coordinator;
mod shutdown;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use execution::config::{ConfigError, WorkerConfig};
use execution::ExecutorKey;
use execution::{ExecutorAdapter, HandlingEnded, StoreError, TaskStore};
use protocol::ExecutorKind;
use protocol::InstanceLock;
use protocol::{ensure_private_dir, MyrletHome, PathError};
use tokio::sync::{mpsc, watch, Notify};
use worker_sdk::credentials::WorkerCredentials;
use worker_sdk::reconnect::Backoff;
use worker_sdk::reporting::HubReporter;
use worker_sdk::session::HandshakeError;
use worker_sdk::tls::{self, TlsError};
use worker_sdk::wss::WssError;

use claims::SlotAvoidance;
use registry::ActiveTaskRegistry;
use session_coordinator::SessionCoordinator;

/// Result and Activity poll interval.
const REPORT_POLL: Duration = Duration::from_millis(500);
/// Low-frequency fallback poll for Progress, covering a missed `myrlet progress` notification.
/// It runs independently so one slow write never delays Result/Activity/Finish flushes.
const PROGRESS_FALLBACK_POLL: Duration = Duration::from_secs(2);

/// Owns one Worker's configuration, credentials, adapters, and reporting tasks.
pub struct WorkerRuntime {
    core: Arc<RuntimeCore>,
}

/// The active Worker configuration and the adapter instances it builds for new claims.
/// Reload replaces this snapshot atomically; Tasks already claimed keep their own adapter
/// reference on the registry entry.
pub(super) struct RuntimeSettings {
    pub(super) config: WorkerConfig,
    pub(super) adapters: HashMap<ExecutorKey, Arc<dyn ExecutorAdapter>>,
}

pub(super) struct RuntimeCore {
    pub(super) home: MyrletHome,
    /// Held for the runtime's lifetime so a second Worker on this `MYRLET_HOME` fails closed.
    pub(super) _lock: InstanceLock,
    pub(super) settings: RwLock<RuntimeSettings>,
    pub(super) creds: WorkerCredentials,
    pub(super) store: Arc<TaskStore>,
    pub(super) reporter: Arc<HubReporter>,
    pub(super) tls: Arc<rustls::ClientConfig>,
    /// Current connection token, pending claim, and drain flag, decided as one step.
    pub(super) session: SessionCoordinator,
    /// Process-local Slots the Hub recently refused as occupied.
    pub(super) slot_avoidance: SlotAvoidance,
    pub(super) reconnect: Notify,
    pub(super) shutting_down: AtomicBool,
    /// Per-Task Activity, and reconciliation lock.
    pub(super) registry: ActiveTaskRegistry,
    /// Bounded: watcher outcomes are never dropped under backpressure.
    pub(super) on_exit: mpsc::Sender<HandlingEnded>,
    pub(super) on_exit_rx: Mutex<Option<mpsc::Receiver<HandlingEnded>>>,
    /// Registered Tasks whose launch is still running off the session loop.
    pub(super) admitting: AtomicUsize,
    /// The latest metric sample awaiting the next heartbeat; never persisted.
    pub(super) latest_metrics: metrics::PendingMetrics,
    /// The latest inventory awaiting one heartbeat refresh after a successful reload.
    pub(super) pending_inventory: reload::PendingInventory,
    /// Wakes the live session to send the pending inventory immediately.
    pub(super) inventory_sync: Notify,
    /// Lifecycle checkpoint pumps owned by this runtime process.
    pub(super) lifecycle_tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl WorkerRuntime {
    /// Prepare managed directories, the per-Task store, adapters, and verified transport.
    ///
    /// The one-time `TaskStore::open` scan runs here at process construction. In the
    /// production `run` command this happens before the Tokio runtime starts, so it never
    /// occupies a Tokio worker thread; all later durable writes and recursive prunes run on
    /// the blocking pool (see [`blocking`]).
    pub fn new(
        home: MyrletHome,
        config: WorkerConfig,
        credentials: WorkerCredentials,
    ) -> Result<Self, RuntimeError> {
        // The lock precedes every other Worker path: directories, store, and socket.
        let lock = InstanceLock::acquire(&home.worker_lock())?;
        ensure_private_dir(&home.worker_dir())?;
        let store = TaskStore::open(home.worker_tasks_dir())?;
        store.reconcile_deliverables()?;
        let adapters = execution::build_adapters(&config.executors);
        tls::warn_plaintext_hub(&config.hub);
        let ca_file = config.hub_ca_file.clone();
        let reporter = HubReporter::new(
            config.hub.clone(),
            credentials.credential.clone(),
            tls::build_http_client(ca_file.as_deref())?,
        );
        let tls_config = tls::build_tls_config(ca_file.as_deref())?;
        let (on_exit, on_exit_rx) = mpsc::channel(execution::EXIT_CHANNEL_CAPACITY);
        Ok(Self {
            core: Arc::new(RuntimeCore {
                home,
                _lock: lock,
                settings: RwLock::new(RuntimeSettings { config, adapters }),
                creds: credentials,
                store: Arc::new(store),
                reporter: Arc::new(reporter),
                tls: tls_config,
                session: SessionCoordinator::default(),
                slot_avoidance: SlotAvoidance::default(),
                reconnect: Notify::new(),
                shutting_down: AtomicBool::new(false),
                registry: ActiveTaskRegistry::default(),
                on_exit,
                on_exit_rx: Mutex::new(Some(on_exit_rx)),
                admitting: AtomicUsize::new(0),
                latest_metrics: metrics::PendingMetrics::default(),
                pending_inventory: reload::PendingInventory::default(),
                inventory_sync: Notify::new(),
                lifecycle_tasks: Mutex::new(Vec::new()),
            }),
        })
    }

    /// Run until `shutdown` is signalled: recover, reconnect on loss, close the control
    /// surface on exit while preserving live shim/Harness executions for restart recovery.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) -> Result<(), RuntimeError> {
        let mut critical = tokio::task::JoinSet::new();
        critical.spawn(self.core.clone().run_exit_handler());
        critical.spawn(self.core.clone().run_report_loop());
        critical.spawn(self.core.clone().run_progress_loop());
        critical.spawn(self.core.clone().run_deliverables());
        critical.spawn(self.core.clone().run_maintenance());
        critical.spawn(self.core.clone().run_archives());
        // Resource metrics have their own task and never join the Task report loop.
        let metric_task = tokio::spawn(self.core.clone().run_metrics());
        let socket_path = self.core.home.worker_control_socket();
        // The control socket is part of the Worker's fail-closed surface: a bind or chmod
        // failure must stop the Worker rather than leave it running without its private
        // local channel. The join is also observed while the session loop runs.
        let control_socket = socket_path.clone();
        let mut control = tokio::spawn({
            let core = Arc::clone(&self.core);
            async move { local::serve(core, &control_socket).await }
        });
        let drain_signal = tokio::spawn(self.core.clone().watch_drain_signal());
        let reload_signal = tokio::spawn(self.core.clone().watch_reload_signal());
        Arc::clone(&self.core).recover().await;
        // The first probe ticks immediately. Let recovery replay native settlements
        // before a gone group can be checkpointed as terminated.
        critical.spawn(self.core.clone().run_slot_probe());
        let mut control_finished = false;
        let result = tokio::select! {
            result = self.core.connect_loop(&mut shutdown) => result,
            stopped = critical.join_next() => Err(RuntimeError::CriticalTask(format!("{stopped:?}"))),
            served = &mut control => {
                // The control task already completed; polling its handle again panics.
                control_finished = true;
                served.unwrap_or_else(|error| Err(RuntimeError::CriticalTask(error.to_string())))
            }
        };
        self.core.begin_drain();
        self.core.shutting_down.store(true, Ordering::SeqCst);
        self.core.session.clear_connection();
        let shutdown_summary = self.core.drain().await;
        tracing::info!("{shutdown_summary}");
        drain_signal.abort();
        reload_signal.abort();
        if !control_finished {
            control.abort();
        }
        critical.shutdown().await;
        metric_task.abort();
        // Await the aborted tasks so every `Arc<RuntimeCore>` clone is dropped before `run`
        // returns. Otherwise the single-instance lock can outlive this run and a restart on
        // the same `MYRLET_HOME` races the previous instance.
        let _ = drain_signal.await;
        let _ = reload_signal.await;
        if !control_finished {
            let _ = control.await;
        }
        self.core.detach_drivers().await;
        // The local control surface is closed with the process; remove its socket so a
        // stopped Worker is not left advertising a dead local channel.
        let _ = protocol::remove_stale_socket(&socket_path);
        let _ = metric_task.await;
        result
    }

    /// Supply an adapter before starting the runtime.
    #[doc(hidden)]
    pub fn install_adapter(&mut self, kind: ExecutorKind, adapter: Arc<dyn ExecutorAdapter>) {
        self.install_named_adapter(kind, None, adapter);
    }

    /// Supply an adapter for one named ACP Executor instance before starting the runtime.
    #[doc(hidden)]
    pub fn install_named_adapter(
        &mut self,
        kind: ExecutorKind,
        name: Option<String>,
        adapter: Arc<dyn ExecutorAdapter>,
    ) {
        self.core
            .settings
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .adapters
            .insert(ExecutorKey { kind, name }, adapter);
    }

    /// Operator-configured graceful shutdown drain bound.
    pub fn shutdown_timeout_ms(&self) -> u64 {
        self.core.shutdown_timeout_ms()
    }
}

/// Resolve when the process receives `SIGTERM` or `SIGINT`.
///
/// A signal registration failure must never turn into an immediate clean shutdown: that would
/// make the Worker exit without draining and without an error. Log the failure and stay
/// pending so the process keeps running until an operator intervenes.
pub async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    let result = {
        use tokio::signal::unix::{signal, SignalKind};
        match (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) {
            (Ok(mut terminate), Ok(mut interrupt)) => tokio::select! {
                _ = terminate.recv() => Ok(()),
                _ = interrupt.recv() => Ok(()),
            },
            (Err(error), _) | (_, Err(error)) => Err(error),
        }
    };
    #[cfg(not(unix))]
    let result = tokio::signal::ctrl_c().await;

    if let Err(error) = result {
        tracing::error!(%error, "shutdown signal registration failed; the Worker keeps running");
        std::future::pending::<()>().await;
    }
}

impl RuntimeCore {
    async fn detach_drivers(&self) {
        // Detach every live driver and its lifecycle pump without signalling the preserved
        // shim/Harness processes, so no task keeps this runtime's `Arc`/instance lock alive.
        self.registry.abort_live_drivers();
        let pumps: Vec<_> = self
            .lifecycle_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .collect();
        for pump in &pumps {
            pump.abort();
        }
        for pump in pumps {
            let _ = pump.await;
        }
    }

    fn read_settings(&self) -> std::sync::RwLockReadGuard<'_, RuntimeSettings> {
        self.settings
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn inventory(&self) -> protocol::WorkerInventory {
        self.read_settings().config.inventory()
    }

    pub(super) fn hub_url(&self) -> String {
        self.read_settings().config.hub.clone()
    }

    pub(super) fn hub_ca_file(&self) -> Option<PathBuf> {
        self.read_settings().config.hub_ca_file.clone()
    }

    pub(super) fn shutdown_timeout_ms(&self) -> u64 {
        self.read_settings().config.shutdown_timeout_ms()
    }

    pub(super) fn slot_ids(&self) -> Vec<protocol::SlotId> {
        self.read_settings().config.slot_ids()
    }

    pub(super) fn adapter_for_key(&self, key: &ExecutorKey) -> Option<Arc<dyn ExecutorAdapter>> {
        self.read_settings().adapters.get(key).cloned()
    }

    pub(super) fn adapters_snapshot(&self) -> HashMap<ExecutorKey, Arc<dyn ExecutorAdapter>> {
        self.read_settings().adapters.clone()
    }

    /// Resolve the configured Executor instance for a committed `kind` using the Task's
    /// soft ACP name and advisory model preferences, then return its adapter key.
    pub(super) fn select_executor_key(
        &self,
        kind: ExecutorKind,
        definition: &protocol::TaskDefinition,
    ) -> Option<ExecutorKey> {
        let settings = self.read_settings();
        settings
            .config
            .select_executor(
                kind,
                definition.routing.preferred_executor_name.as_deref(),
                definition.execution.preferred_model.as_deref(),
            )
            .map(|executor| executor.key())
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
        self: &Arc<Self>,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<(), RuntimeError> {
        let mut backoff = Backoff::new();
        while !*shutdown.borrow() {
            match self.session(shutdown).await {
                Ok(session::Outcome::Shutdown) => return Ok(()),
                Ok(session::Outcome::Lost) => backoff.reset(),
                // A Hub that names another Worker, or an execution-boundary violation, is
                // not a transport failure: retrying can never fix it, so the Worker stops.
                Err(RuntimeError::Handshake(error)) if error.is_fatal() => {
                    return Err(RuntimeError::Handshake(error));
                }
                Err(error @ RuntimeError::Boundary(_)) => return Err(error),
                Err(error) => tracing::warn!(%error, "worker session ended with an error"),
            }
            self.session.clear_connection();
            tokio::select! {
                () = tokio::time::sleep(backoff.next_delay()) => {}
                changed = shutdown.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Runtime failures that end a connection attempt or the whole Worker.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error(transparent)]
    Path(#[from] PathError),
    #[error(transparent)]
    Lock(#[from] protocol::LockError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Tls(#[from] TlsError),
    #[error(transparent)]
    Wss(#[from] WssError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Report(#[from] worker_sdk::reporting::ReportError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Handshake(#[from] HandshakeError),
    #[error("worker control socket {path:?} is unusable: {source}")]
    ControlSocket {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("critical worker loop stopped: {0}")]
    CriticalTask(String),
    #[error("{0}")]
    Boundary(String),
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn slot_probe_waits_for_startup_recovery() -> Result<(), Box<dyn std::error::Error>> {
    use execution::LocalTaskRecord;
    use protocol::{ExecutionRef, SlotId, TaskId, WorkerId};
    use tokio::time::{sleep, timeout};

    let directory = tempfile::tempdir()?;
    let home = MyrletHome::resolve(Some(directory.path()))?;
    ensure_private_dir(&home.worker_dir())?;
    protocol::write_private_file_atomic(
        &home.worker_config(),
        b"hub: http://127.0.0.1:1\nslots: 2\nexecutors:\n  - kind: claude\n    path: /bin/sh\n",
    )?;
    let config = WorkerConfig::load(&home.worker_config())?;
    let credentials = WorkerCredentials {
        worker_id: WorkerId::new("0000000000000000")?,
        credential: "test-worker-credential".to_owned(),
    };
    let tasks = home.worker_tasks_dir();
    ensure_private_dir(&tasks)?;
    let runtime = WorkerRuntime::new(home, config, credentials)?;
    let store = &runtime.core.store;
    let socket = directory.path().join("shim.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let first = TaskId::new("0000000000000001")?;
    let mut recovering = LocalTaskRecord::new(
        first.clone(),
        SlotId::new("slot-1"),
        ExecutorKind::Claude,
        tasks.join(first.as_str()),
    );
    recovering.execution_ref = Some(ExecutionRef::new("opaque"));
    recovering.shim_pid = Some(1);
    recovering.shim_socket = Some(socket);
    ensure_private_dir(&recovering.task_dir)?;
    store.register_if_absent(recovering)?;

    // Hold the shim status reply so recovery cannot finish its first record.
    let (shutdown, receiver) = watch::channel(false);
    let run = runtime.run(receiver);
    tokio::pin!(run);
    let (stream, _) = tokio::select! {
        result = &mut run => panic!("worker stopped during recovery: {result:?}"),
        accepted = timeout(Duration::from_secs(5), listener.accept()) => accepted??,
    };

    // Add a gone group outside recovery's snapshot so only the slot probe can conclude it.
    let id = TaskId::new("0000000000000002")?;
    let mut gone = LocalTaskRecord::new(
        id.clone(),
        SlotId::new("slot-2"),
        ExecutorKind::Claude,
        tasks.join(id.as_str()),
    );
    gone.execution_ref = Some(ExecutionRef::new("pg:previous-boot:123:1"));
    ensure_private_dir(&gone.task_dir)?;
    store.register_if_absent(gone)?;
    sleep(REPORT_POLL * 2).await;
    assert!(store.pending_group_probe(&id).is_some());

    drop(stream);
    tokio::select! {
        result = &mut run => panic!("worker stopped before probing: {result:?}"),
        result = timeout(Duration::from_secs(5), async {
            while store.pending_group_probe(&id).is_some() {
                sleep(Duration::from_millis(10)).await;
            }
        }) => result?,
    }
    shutdown.send(true)?;
    timeout(Duration::from_secs(5), run).await??;
    Ok(())
}
