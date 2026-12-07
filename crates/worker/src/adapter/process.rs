//! Plain external-process Adapter: one fixed command per Executor, prompt on stdin.
//!
//! The plain `process` Executor is kept for tests, demos, and custom bridges. It is not a
//! supported production Harness: it captures no activity and has no session, so its stdout
//! still lands in `events.jsonl` but nothing parses it.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use myrlet_protocol::CancelState;
use myrlet_protocol::ExecutionRef;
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
        self.runner
            .spawn("process", &req.task_id, spec, on_exit)
            .map(|spawned| spawned.execution_ref)
    }

    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        self.runner.cancel(execution_ref).await
    }
}
