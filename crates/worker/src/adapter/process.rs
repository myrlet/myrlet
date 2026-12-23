//! Plain external-process Adapter: one fixed command per Executor, prompt on stdin.
//!
//! The plain `process` Executor is kept for tests, demos, and custom bridges. It is not a
//! supported production Harness: it captures no activity and has no session, so its stdout
//! still lands in `events.jsonl` but nothing parses it.
//!
//! A process execution has no native control boundary, so its Round is observed at the two
//! points the runtime can prove: the Round begins at a successful spawn and settles when the
//! whole process group is observed gone. Its final output is its real `events.jsonl` content,
//! read by the runtime at the settlement boundary and reported as the Round's output.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use protocol::CancelState;
use protocol::ExecutionRef;
use tokio::sync::mpsc::Sender;

use super::runner::ProcessRunner;
use super::{AdapterError, ExecutorAdapter, HandlingEnded, SpawnSpec, StdinMode, SubmitRequest};
use crate::task_store::TaskPaths;

/// Runs `path` (default `/bin/sh`) + `args` with the startup prompt on stdin.
#[derive(Debug)]
pub struct ProcessAdapter {
    program: PathBuf,
    args: Vec<String>,
    runner: ProcessRunner,
}

impl ProcessAdapter {
    /// `program` defaults to `/bin/sh` when the Executor names no `path`.
    pub fn new(program: Option<PathBuf>, args: Vec<String>) -> Self {
        Self {
            program: program.unwrap_or_else(|| PathBuf::from("/bin/sh")),
            args,
            runner: ProcessRunner::new(),
        }
    }
}

#[async_trait]
impl ExecutorAdapter for ProcessAdapter {
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        let prompt = req.startup_prompt.clone();
        let events = TaskPaths::new(&req.task_dir).events_path();
        let stderr = TaskPaths::new(&req.task_dir).stderr_path();
        let spec = SpawnSpec {
            program: &self.program,
            args: self.args.as_slice(),
            stdin: StdinMode::Prompt(prompt.as_str()),
            current_dir: None,
            stdout_path: &events,
            stderr_path: &stderr,
            timeout: req.task.execution.timeout_seconds.map(Duration::from_secs),
            hub_url: req.hub_url.as_deref(),
            hub_ca_file: req.hub_ca_file.as_deref(),
        };
        // A plain process has no native control boundary. The runtime opens its first Round
        // at this successful spawn and settles it when the group is observed gone.
        let spawned = self
            .runner
            .spawn("process", &req.task_id, spec, on_exit)
            .await?;
        if let Some(on_spawn) = &req.on_spawn {
            on_spawn.record(&spawned.execution_ref).await;
        }
        Ok(spawned.execution_ref)
    }

    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        self.runner.cancel(execution_ref).await
    }
}
