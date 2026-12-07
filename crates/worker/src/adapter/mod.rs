//! The strict two-method Harness Adapter contract: `submit` and `cancel` only.
//! Capability probing, validation, inspection, reconciliation, reattach, resume, and
//! interactive steering/input are deliberately absent (`harness-integration.md`).

use async_trait::async_trait;
use myrlet_protocol::ExecutorKind;
use myrlet_protocol::{CancelState, TaskDefinition};
use myrlet_protocol::{ExecutionRef, TaskId};
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::mpsc::Sender;

pub mod harness;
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
}

/// Sent when the Adapter observes end of handling, so the Worker can post `/finish`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlingEnded {
    pub task_id: TaskId,
    pub execution_ref: ExecutionRef,
}

/// How to start one execution: the command line, optional stdin prompt, output files, and
/// the Task's own execution timeout.
#[derive(Debug, Clone, Copy)]
pub struct SpawnSpec<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    /// Startup prompt handed over stdin, or `None` when stdin is `/dev/null`.
    pub stdin_prompt: Option<&'a str>,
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
}

/// The exact startup prompt: the minimum bootstrap that identifies the Task and names the
/// one mandatory Context command (`harness-integration.md#startup-prompt`).
///
/// Prompt texts, the Task prompt, and the reporting instructions are never inlined; the
/// Harness reads all of them through `myrlet context <task-id>`. The output is byte-stable
/// and passed unchanged to every Executor kind.
pub fn build_startup_prompt(req: &SubmitRequest) -> String {
    let task = &req.task_id;
    format!(
        "You are executing Myrlet Task {task}.\n\
Before starting any work, run:\n  \
myrlet context {task}\n\
Read the complete output. It contains the Hub, Space, Worker, and Task sections,\n\
including the Task's original prompt and how to report Progress, the Result,\n\
Deliverables, and completion. Then execute the Task accordingly.\n"
    )
}
