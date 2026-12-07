//! The minimal Harness Adapter contract: `submit`, `cancel`, and the one live native
//! `control` operation authorized by `harness-integration.md#interactive-execution`
//! (Pause, Resume, Append Message, and a live status read). Capability probing,
//! reconciliation, reattach, and native user-input requests are deliberately absent.

use async_trait::async_trait;
use myrlet_protocol::ExecutorKind;
use myrlet_protocol::{
    CancelState, ControlAnswer, ControlOutcome, ControlReason, TaskControlPayload, TaskDefinition,
};
use myrlet_protocol::{ExecutionRef, TaskId};
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::mpsc::Sender;

pub mod harness;
pub mod native;
pub mod process;
pub mod runner;

/// Capacity of the bounded end-of-handling channel.
///
/// Derivation: the runtime holds at most one adapter execution per Slot, and a Worker is
/// capped at `MAX_SLOTS` (256) Slots. Recovery may re-adopt one execution per retained Task
/// before any new claim, and retained Task IDs are themselves bounded by the same Slot
/// ceiling (a non-terminal Task occupies a Slot). Two events per execution leaves headroom
/// for the exit handler briefly lagging a burst of simultaneous exits, so nothing is dropped
/// and producers never block on a consumer that is merely a tick behind.
pub const EXIT_CHANNEL_CAPACITY: usize = 2 * myrlet_protocol::MAX_SLOTS as usize;

/// One claimed Task handed to an Adapter, with its private per-Task directory and the exact
/// startup prompt the adapter passes to the Harness.
#[derive(Debug, Clone)]
pub struct SubmitRequest {
    pub task_id: TaskId,
    pub task: TaskDefinition,
    /// `worker/tasks/<taskId>/`; the Harness writes `progress.json` and `result.md` here.
    pub task_dir: PathBuf,
    pub executor_kind: ExecutorKind,
    /// The exact startup prompt passed to the Harness; it is not an Activity item.
    pub startup_prompt: String,
    /// The live Worker connection settings for Myrlet CLI calls in the Harness.
    pub hub_url: Option<String>,
    pub hub_ca_file: Option<PathBuf>,
    /// How the native Session starts: fresh, or restored from a locally verified Session.
    pub native_session: NativeSessionStart,
    /// An authorized earlier Task the startup prompt may name, so the Harness can decide
    /// whether to reuse its files. Myrlet never copies or moves that directory.
    pub previous_task: Option<PreviousTask>,
}

/// How a Harness execution obtains its native Session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum NativeSessionStart {
    /// Start a new native Session (the default for every Task).
    #[default]
    Fresh,
    /// Restore one locally verified native Session into the new Task directory (Claude
    /// `--resume`, Codex `thread/resume`; Pi never restores across directories).
    Restore { session_id: String },
}

/// An authorized previous Task named in the startup prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviousTask {
    pub task_id: TaskId,
    /// Its local Task directory, only when it still exists on this Worker.
    pub task_dir: Option<PathBuf>,
}

/// The generic Harness Adapter surface: submit one Task, cancel one execution.
#[async_trait]
pub trait ExecutorAdapter: Send + Sync {
    /// Start handling one Task. `on_exit` fires once when handling ends locally.
    ///
    /// The channel is bounded: a producer that cannot get capacity must wait for it, never
    /// drop an end-of-handling event.
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError>;

    /// Signal the backend and relay its answer without claiming physical termination.
    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState;

    /// Apply one live native control request to a running execution and answer honestly
    /// within `NATIVE_CONTROL_BOUND_MS`. Executors without a native interactive interface
    /// answer `unsupported`. A Pause answer carries the wait deadline in its state; the
    /// runtime persists it before the answer leaves the Worker.
    async fn control(
        &self,
        _execution_ref: &ExecutionRef,
        _request: &TaskControlPayload,
    ) -> ControlAnswer {
        ControlAnswer::bare(ControlOutcome::Unsupported, ControlReason::NotInteractive)
    }
}

/// Sent when the Adapter observes end of handling, so the Worker can post `/finish`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlingEnded {
    pub task_id: TaskId,
    pub execution_ref: ExecutionRef,
}

/// What the child's stdin is connected to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StdinMode<'a> {
    /// `/dev/null`.
    Null,
    /// The startup prompt is written once and stdin is closed (plain Process Executor).
    Prompt(&'a str),
    /// A pipe returned to the caller as the native control channel
    /// ([`runner::Spawned::control_stdin`]); closing it requests an orderly Harness exit.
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
    #[error("failed to spawn executor {executor}: {source}")]
    Spawn {
        executor: String,
        #[source]
        source: std::io::Error,
    },
    /// The Harness started but natively refused to open its Session, and the execution was
    /// observed terminated; no startup prompt was delivered.
    #[error("executor {executor} did not start: {diagnostic}")]
    Start {
        executor: String,
        diagnostic: String,
    },
}

/// The exact startup prompt: the minimum bootstrap that identifies the Task and names the
/// one mandatory Context command (`harness-integration.md#startup-prompt`).
///
/// Prompt texts, the Task prompt, and the reporting instructions are never inlined; the
/// Harness reads all of them through `myrlet context <task-id>`. The output is byte-stable
/// and passed unchanged to every Executor kind.
pub fn build_startup_prompt(req: &SubmitRequest) -> String {
    let task = &req.task_id;
    let continuation = previous_task_section(req);
    format!(
        "You are executing Myrlet Task {task}.\n\
Before starting any work, run:\n  \
myrlet context {task}\n\
Read the complete output. It contains the Hub, Space, Worker, and Task sections,\n\
including the Task's original prompt and how to report Progress, the Result,\n\
Deliverables, and completion. Then execute the Task accordingly.\n\
{continuation}"
    )
}

/// The continuation block naming an authorized earlier Task, or an empty string.
///
/// It is byte-stable and appended after the bootstrap lines. It states only facts the
/// Worker knows: the Task ID, whether its directory is still present, and that the current
/// Task's identity and paths supersede older Session context. The Harness alone decides what
/// to do with the old files.
fn previous_task_section(req: &SubmitRequest) -> String {
    let Some(previous) = &req.previous_task else {
        return String::new();
    };
    let location = match &previous.task_dir {
        Some(dir) => format!(
            "Its previous working directory is {}. Myrlet did not copy or move it; inspect, \
reuse, copy or recreate files there only as you judge useful.\n",
            dir.display()
        ),
        None => "Its previous working directory is no longer available.\n".to_owned(),
    };
    format!(
        "\nThis Task continues earlier work from Myrlet Task {}.\n\
{location}\
This Task's ID and its `myrlet context` output supersede any earlier Session context.\n",
        previous.task_id,
    )
}
