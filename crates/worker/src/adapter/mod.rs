//! The minimal Harness Adapter contract: `submit`, `cancel`, and the one live native
//! `control` operation authorized by `harness-integration.md#interactive-execution`
//! (append only). Capability probing, reconciliation, reattach, pause/resume, and native
//! user-input requests are deliberately absent.
//!
//! Every adapter publishes the Round lifecycle it observes through the [`LifecycleSender`]
//! the runtime hands it. The serialized driver emits each interactive transition; a plain
//! process execution opens its Round at a successful spawn and settles it when the group is
//! observed gone. `Finish` is never emitted by an adapter: the runtime owns it once handling
//! has conclusively ended.

use async_trait::async_trait;
use protocol::{
    CancelState, ControlAnswer, ControlOutcome, ControlReason, RoundEndReason, TaskControlPayload,
    TaskDefinition,
};
use protocol::{ExecutionRef, TaskId};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::mpsc::Sender;

use crate::activity::tail::RoundBoundaryStore;
use crate::config::{ExecutorConfig, ExecutorKey};
use crate::harness::HarnessKind;
use crate::harness::RoundSignal;
use crate::task_store::LocalTaskRecord;
use harness::HarnessCliAdapter;
use process::ProcessAdapter;

pub mod harness;
pub mod process;
pub mod runner;

/// Capacity of the bounded watcher-outcome channel.
///
/// Derivation: the runtime holds at most one adapter execution per Slot, and a Worker is
/// capped at `MAX_SLOTS` (256) Slots. Recovery may re-adopt one execution per retained Task
/// before any new claim, and retained Task IDs are themselves bounded by the same Slot
/// ceiling (a non-terminal Task occupies a Slot). Two events per execution leaves headroom
/// for the exit handler briefly lagging a burst of simultaneous exits, so nothing is dropped
/// and producers never block on a consumer that is merely a tick behind.
pub const EXIT_CHANNEL_CAPACITY: usize = 2 * protocol::MAX_SLOTS as usize;

/// The ordered, unbounded channel an adapter publishes Round lifecycle signals on.
///
/// The runtime consumes it in order and durably checkpoints each signal before
/// acknowledging it through [`RoundSignal::persisted`]; a signal is therefore never lost to a
/// crash between observation and storage. The channel is unbounded so the serialized driver
/// never blocks on a slow disk while it owns native control.
pub type LifecycleSender = tokio::sync::mpsc::UnboundedSender<RoundSignal>;

/// Per-Task shim metadata recorded alongside the Harness process identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShimInfo {
    /// `worker/tasks/<taskId>/shim.sock`.
    pub socket: PathBuf,
    /// PID of the thin shim process holding the Harness stdin.
    pub pid: u32,
}

/// The durable identity facts captured immediately after spawn.
#[derive(Debug, Clone)]
pub struct SpawnInfo {
    pub execution_ref: ExecutionRef,
    pub shim: Option<ShimInfo>,
}

/// Durable hook invoked with the process identity after `ProcessRunner::spawn` creates the
/// execution and before the Adapter waits on a slow native Session open.
///
/// The hook is awaited before the Adapter waits for the open result. Awaiting lets an
/// already-spawned native driver hand over the startup prompt concurrently while the Worker
/// persists the identity, and keeps the identity recovery record ahead of a crash during a
/// long open.
pub type SpawnFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

#[derive(Clone)]
pub struct SpawnCallback(Arc<dyn Fn(SpawnInfo) -> SpawnFuture + Send + Sync>);

impl SpawnCallback {
    pub fn new<F, Fut>(callback: F) -> Self
    where
        F: Fn(SpawnInfo) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        Self(Arc::new(move |info| Box::pin(callback(info))))
    }

    pub async fn record(&self, execution_ref: &ExecutionRef) {
        self.record_with_shim(execution_ref, None).await;
    }

    pub async fn record_with_shim(&self, execution_ref: &ExecutionRef, shim: Option<ShimInfo>) {
        (self.0)(SpawnInfo {
            execution_ref: execution_ref.clone(),
            shim,
        })
        .await;
    }
}

impl std::fmt::Debug for SpawnCallback {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SpawnCallback")
    }
}

/// One claimed Task handed to an Adapter, with its private per-Task directory and the exact
/// startup prompt the adapter passes to the Harness.
#[derive(Debug, Clone)]
pub struct SubmitRequest {
    pub task_id: TaskId,
    pub task: TaskDefinition,
    /// `worker/tasks/<taskId>/`; the Harness writes `result.md` here and per-Round files
    /// under `rounds/<number>/`.
    pub task_dir: PathBuf,
    /// The exact startup prompt passed to the Harness; it is not an Activity item.
    pub startup_prompt: String,
    /// The live Worker connection settings for Myrlet CLI calls in the Harness.
    pub hub_url: Option<String>,
    pub hub_ca_file: Option<PathBuf>,
    /// Where the adapter publishes the Round lifecycle it observes.
    pub lifecycle: LifecycleSender,
    /// One-way immutable Round boundaries for Activity provenance. Absent in plain tests or
    /// non-Harness executions; Lifecycle never waits on it.
    pub activity_boundaries: Option<Arc<RoundBoundaryStore>>,
    /// Persist the spawned process identity before waiting on any slow Session open.
    pub on_spawn: Option<SpawnCallback>,
}

/// Everything a restarted Worker hands an adapter to reconnect a live execution.
#[derive(Debug)]
pub struct RecoverRequest {
    pub record: LocalTaskRecord,
    pub lifecycle: LifecycleSender,
    pub activity_boundaries: Option<Arc<RoundBoundaryStore>>,
}

/// What one recovery attempt observed about a recorded execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryOutcome {
    /// This adapter has no recoverable native control channel.
    Unsupported,
    /// The shim socket is missing, unreachable, or its status is unusable.
    Unreachable,
    /// The shim answered for a different execution identity.
    Mismatched,
    /// The shim reported the Harness exited (optionally with its exit code).
    Exited { exit_code: Option<i32> },
    /// The shim reported exit, but its recorded process group is not proven gone.
    Unresolved,
    /// The shim is monitored and cancellable. Only a rebuilt driver advertises control.
    Live,
}

/// The generic Harness Adapter surface: submit one Task, cancel one execution.
#[async_trait]
pub trait ExecutorAdapter: Send + Sync {
    /// Start handling one Task. `on_exit` fires once when the managed watcher ends;
    /// [`HandlingEnded::group_gone`] distinguishes proven termination from ownership handback.
    ///
    /// The channel is bounded: a producer that cannot get capacity must wait for it, never
    /// drop a watcher outcome.
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError>;

    /// Signal the backend and relay its answer without claiming physical termination.
    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState;

    /// Reconnect a live native control channel and driver after a Worker restart.
    async fn recover(
        &self,
        _request: RecoverRequest,
        _on_exit: Sender<HandlingEnded>,
    ) -> RecoveryOutcome {
        RecoveryOutcome::Unsupported
    }

    /// Stop local driver tasks at Worker shutdown without signalling their Harness process
    /// groups; a preserved shim keeps the native stdin alive for the next Worker process.
    fn abort_drivers(&self) {}

    /// Apply one live native append request to a running execution and answer honestly
    /// within `NATIVE_CONTROL_BOUND_MS`. Executors without a native interactive interface
    /// answer `unsupported`.
    async fn control(
        &self,
        _execution_ref: &ExecutionRef,
        _request: &TaskControlPayload,
    ) -> ControlAnswer {
        ControlAnswer::bare(ControlOutcome::Unsupported, ControlReason::NotInteractive)
    }

    /// The Tasks whose live native control channel is usable right now, sampled by the
    /// Worker heartbeat.
    ///
    /// Only a `manual` execution with a reachable control channel can be actionable for new
    /// input, so only those are returned. `control_lost` reports Tasks whose native control
    /// pipe was lost (a restart), and they are never reported. Sampling must not block on
    /// native I/O and never infers a state from Progress, text or process existence.
    fn live_control_task_ids(&self, _control_lost: &dyn Fn(&TaskId) -> bool) -> Vec<TaskId> {
        Vec::new()
    }
}

/// Sent when the Adapter's managed watcher ends. A proven group exit settles the open Round
/// and reports Finish; an unresolved outcome hands Slot ownership back to the probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlingEnded {
    pub reason: protocol::RoundEndReason,
    /// Whether the observed natural process exit was successful; `None` when the
    /// execution ended by cancellation, timeout, or an unobservable wait.
    pub exit_success: Option<bool>,
    pub task_id: TaskId,
    pub execution_ref: ExecutionRef,
    /// False when the watcher stopped without proving the whole original process group gone.
    pub group_gone: bool,
}

/// What the child's stdin is connected to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StdinMode<'a> {
    /// `/dev/null`.
    Null,
    /// The startup prompt is written once and stdin is closed (plain Process Executor).
    Prompt(&'a str),
    /// A native control channel returned to the caller; closing it requests an orderly
    /// Harness exit (or through the Task shim when configured).
    Control,
}

/// How to start one execution: the command line, stdin mode, working directory, output
/// files, and the Task's own execution timeout.
#[derive(Debug, Clone, Copy)]
pub struct SpawnSpec<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    pub stdin: StdinMode<'a>,
    /// Working directory of the child; `None` inherits the Worker's.
    pub current_dir: Option<&'a Path>,
    /// Harness stdout is captured here (a file, never a pipe).
    pub stdout_path: &'a Path,
    /// Harness stderr is captured here.
    pub stderr_path: &'a Path,
    /// Only ever the Task's `execution.timeoutSeconds`.
    pub timeout: Option<Duration>,
    pub hub_url: Option<&'a str>,
    pub hub_ca_file: Option<&'a Path>,
}

/// Local submission failure observed before any execution handle exists.
#[derive(Debug, Error)]
pub enum AdapterError {
    /// The shim started but did not establish whether it launched the Harness. The
    /// registered Task must retain its Slot, just as after a crash before identity capture.
    #[error("shim did not confirm the launch outcome for executor {executor}")]
    Uncertain { executor: String },
    #[error("failed to spawn executor {executor}: {source}")]
    Spawn {
        executor: String,
        #[source]
        source: std::io::Error,
    },
    /// The Harness process started but did not open its Session, and the Runner observed the
    /// execution end. The authoritative end reason and natural-exit classification travel
    /// with the failure so finalization never hardcodes an abnormal termination.
    #[error("executor {executor} did not start: {diagnostic}")]
    Start {
        executor: String,
        diagnostic: String,
        reason: RoundEndReason,
        exit_success: Option<bool>,
        /// The Session open itself failed (rejected, unanswered, undelivered, or timed out)
        /// rather than the process ending naturally; finalization must report a zero-round
        /// terminated failure even when the Runner classified cancellation.
        start_failure: bool,
    },
}

/// The exact startup prompt: read Context and execute the Task in the same turn
/// (`harness-integration.md#startup-prompt`). All reusable behavior and the Task assignment
/// come from that Context, never from adapter text.
pub fn build_startup_prompt(task_id: &TaskId) -> String {
    format!(
        "Run myrlet context {task_id}.\n\
         Follow the returned instructions and execute the assigned Task in this turn.\n"
    )
}

/// One adapter per configured Executor instance: the native Harness Adapter for a kind
/// with a native interactive interface, the plain Process Adapter otherwise. The key
/// includes the optional ACP alias so named ACP instances launch independently.
pub fn build_adapters(
    executors: &[ExecutorConfig],
) -> HashMap<ExecutorKey, Arc<dyn ExecutorAdapter>> {
    executors
        .iter()
        .map(|executor| {
            let path = executor.path.clone();
            let args = executor.args.clone().unwrap_or_default();
            let adapter: Arc<dyn ExecutorAdapter> = match HarnessKind::for_kind(executor.kind) {
                Some(kind) => Arc::new(HarnessCliAdapter::with_args_and_shim(
                    kind,
                    path,
                    args,
                    crate::shim::shim_program(),
                )),
                None => Arc::new(ProcessAdapter::new(path, args)),
            };
            (executor.key(), adapter)
        })
        .collect()
}
