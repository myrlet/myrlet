//! The strict two-method Harness Adapter contract: `submit` and `cancel` only.
//! Capability probing, validation, inspection, reconciliation, reattach, resume, and
//! interactive steering/input are deliberately absent (`harness-integration.md`).

use async_trait::async_trait;
use myrlet_protocol::id::{ExecutionRef, TaskId};
use myrlet_protocol::inventory::ExecutorKind;
use myrlet_protocol::task::{CancelState, TaskDefinition};
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::mpsc::UnboundedSender;

pub mod harness;
pub mod process;
pub mod runner;

/// One claimed Task handed to an Adapter, with its private per-Task directory and the exact
/// startup prompt the runtime also records as Activity `seq 0`.
#[derive(Debug, Clone)]
pub struct SubmitRequest {
    pub task_id: TaskId,
    pub task: TaskDefinition,
    /// `worker/tasks/<taskId>/`; the Harness writes `progress.json` and `result.md` here.
    pub task_dir: PathBuf,
    pub executor_kind: ExecutorKind,
    /// The exact startup prompt; the adapter passes it and Activity `seq 0` is identical.
    pub startup_prompt: String,
}

impl SubmitRequest {
    /// Harness-authored Progress file; the Worker never writes it.
    pub fn progress_path(&self) -> PathBuf {
        self.task_dir.join("progress.json")
    }

    /// Harness-authored Markdown Result file; the Worker never writes it.
    pub fn result_path(&self) -> PathBuf {
        self.task_dir.join("result.md")
    }

    /// Captured Harness stdout (structured JSONL).
    pub fn events_path(&self) -> PathBuf {
        self.task_dir.join("events.jsonl")
    }

    /// Captured Harness stderr.
    pub fn stderr_path(&self) -> PathBuf {
        self.task_dir.join("stderr.log")
    }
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
    pub program: &'a str,
    pub args: &'a [String],
    /// Startup prompt handed over stdin, or `None` when stdin is `/dev/null`.
    pub stdin_prompt: Option<&'a str>,
    /// Harness stdout is captured here (a file, never a pipe).
    pub stdout_path: &'a Path,
    /// Harness stderr is captured here.
    pub stderr_path: &'a Path,
    /// Only ever the Task's `execution.timeoutSeconds`.
    pub timeout: Option<Duration>,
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
    #[error("executor {0} produced no controllable process handle")]
    UncontrollableProcess(String),
}

/// The generic Harness Adapter surface: submit one Task, cancel one execution.
#[async_trait]
pub trait ExecutorAdapter: Send + Sync {
    /// Start handling one Task. `on_exit` fires once when handling ends locally.
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: UnboundedSender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError>;

    /// Signal the backend and relay its answer without claiming physical termination.
    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState;
}

/// Minimal startup prompt: Task identification, the Task directory, the concrete
/// `myrlet done` command, and the prompt. Everything else the Harness fetches itself
/// through the `myrlet` CLI.
pub fn build_startup_prompt(req: &SubmitRequest) -> String {
    format!(
        "Myrlet Task ID: {task}\nTask directory: {dir}\nWrite optional JSON progress \
         {{\"text\":\"...\"}} to {progress}\nOptionally write the final Markdown result (private \
         mode 0600, up to 64 KiB) to {result}\nBefore exiting, run: myrlet done {task}\n\n{prompt}",
        task = req.task_id,
        dir = req.task_dir.display(),
        progress = req.progress_path().display(),
        result = req.result_path().display(),
        prompt = req.task.prompt,
    )
}
