//! Non-invasive native Harness Adapter for Claude Code, Codex, and Pi. The Worker supplies
//! only each Harness's own documented headless bidirectional invocation in the one
//! unrestricted launch mode (`harness-integration.md#launch-and-isolation`), passes the
//! startup prompt over the native input channel (never argv), and keeps stdin as the
//! native control pipe. No hooks, plugins, MCP servers, configuration rewrites, or
//! provider environment overrides.
//!
//! This module owns only shared execution coordination. Launch arguments, codec, Activity
//! parsing, and Session layout come from the [`Harness`](crate::harness::Harness) value
//! resolved once per submission.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use protocol::{CancelState, ControlAnswer, ExecutionRef, TaskControlPayload, TaskId};
use tokio::sync::mpsc::Sender;

use super::runner::ProcessRunner;
use super::{AdapterError, ExecutorAdapter, HandlingEnded, SpawnSpec, StdinMode, SubmitRequest};
use crate::harness::control::{NativeLaunch, Opened, Registry};
use crate::harness::{self, HarnessKind};
use crate::task_store::TaskPaths;

/// How long `submit` waits for the driver to report whether the Session opened.
///
/// The driver publishes its first Round transition through the lifecycle channel before it
/// reports the open outcome, so a slow durable checkpoint delays this reply but never loses
/// the transition.
const OPEN_REPLY_MARGIN: Duration = Duration::from_secs(60);

/// Thin native Adapter over one Harness family; process lifecycle and cancel come from
/// [`ProcessRunner`], native control from one driver per execution.
#[derive(Debug)]
pub struct HarnessCliAdapter {
    kind: HarnessKind,
    /// Operator-configured binary; otherwise the kind's name is resolved from `PATH`.
    program: PathBuf,
    /// Operator-configured launch arguments; only ACP uses them.
    args: Vec<String>,
    runner: ProcessRunner,
    sessions: Arc<Registry>,
}

impl HarnessCliAdapter {
    pub fn new(kind: HarnessKind, program: Option<PathBuf>) -> Self {
        Self::with_args(kind, program, Vec::new())
    }

    pub fn with_args(kind: HarnessKind, program: Option<PathBuf>, args: Vec<String>) -> Self {
        Self {
            kind,
            program: program.unwrap_or_else(|| PathBuf::from(kind.program())),
            args,
            runner: ProcessRunner::new(),
            sessions: Arc::default(),
        }
    }

    fn start_error(
        &self,
        diagnostic: impl Into<String>,
        reason: protocol::RoundEndReason,
        exit_success: Option<bool>,
    ) -> AdapterError {
        AdapterError::Start {
            executor: self.kind.program().to_owned(),
            diagnostic: diagnostic.into(),
            reason,
            exit_success,
        }
    }
}

#[async_trait]
impl ExecutorAdapter for HarnessCliAdapter {
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        let harness = self.kind.harness();
        let model = req.task.execution.preferred_model.clone();
        let completion_policy = req.task.execution.completion_policy;
        let args = harness::launch_args_with(self.kind, &self.args, model.as_deref());
        let paths = TaskPaths::new(&req.task_dir);
        let events = paths.events_path();
        let stderr = paths.stderr_path();
        // Native records are read only from what this execution appends.
        let start_offset = std::fs::symlink_metadata(&events).map_or(0, |meta| meta.len());
        let spec = SpawnSpec {
            program: &self.program,
            args: args.as_slice(),
            stdin: StdinMode::Control,
            // Each Task's default working directory is its own Task directory.
            current_dir: Some(&req.task_dir),
            stdout_path: &events,
            stderr_path: &stderr,
            timeout: req.task.execution.timeout_seconds.map(Duration::from_secs),
            hub_url: req.hub_url.as_deref(),
            hub_ca_file: req.hub_ca_file.as_deref(),
        };
        let (exit_tx, mut exit_rx) = tokio::sync::mpsc::channel(1);
        let spawned = self
            .runner
            .spawn(self.kind.program(), &req.task_id, spec, exit_tx)?;
        let execution_ref = spawned.execution_ref.clone();
        let Some(stdin) = spawned.control_stdin else {
            let _ = self.runner.cancel(&execution_ref).await;
            return Err(self.start_error(
                "the native control pipe was not created",
                protocol::RoundEndReason::Cancelled,
                None,
            ));
        };
        let (opened, driver) = self.sessions.start(NativeLaunch {
            harness,
            task_id: req.task_id.clone(),
            execution_ref: execution_ref.clone(),
            stdin,
            phase: spawned.phase,
            events_path: events,
            start_offset,
            startup_prompt: req.startup_prompt,
            model,
            completion_policy,
            task_dir: req.task_dir,
            runner: self.runner.clone(),
            lifecycle: Some(req.lifecycle),
            activity_boundaries: req.activity_boundaries,
        });
        // Only the process watcher can prove termination. On a normal open its notification
        // is delayed until the driver has consumed and checkpointed the final native records.
        let opened = tokio::time::timeout(OPEN_REPLY_MARGIN, opened).await;
        match opened {
            Ok(Ok(Opened::Failed {
                diagnostic,
                terminated: true,
            })) => {
                // The process was spawned and has already ended. The Runner watcher is the
                // authority for the end reason and natural-exit status; consume its event
                // here instead of forwarding a second, unclassified exit callback.
                let ended = tokio::time::timeout(Duration::from_secs(5), exit_rx.recv()).await;
                let _ = driver.await;
                match ended {
                    Ok(Some(ended)) => {
                        Err(self.start_error(diagnostic, ended.reason, ended.exit_success))
                    }
                    // Unknown classification stays unknown; never invent an abnormal end.
                    _ => {
                        tokio::spawn(async move {
                            if let Some(ended) = exit_rx.recv().await {
                                let _ = on_exit.send(ended).await;
                            }
                        });
                        Ok(execution_ref)
                    }
                }
            }
            // Unconfirmed termination or an ordinary open converge through the ordinary end.
            _ => {
                tokio::spawn(async move {
                    if let Some(ended) = exit_rx.recv().await {
                        let _ = driver.await;
                        let _ = on_exit.send(ended).await;
                    }
                });
                Ok(execution_ref)
            }
        }
    }

    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        self.runner.cancel(execution_ref).await
    }

    async fn control(
        &self,
        execution_ref: &ExecutionRef,
        request: &TaskControlPayload,
    ) -> ControlAnswer {
        self.sessions.control(execution_ref, request).await
    }

    fn live_control_task_ids(&self, control_lost: &dyn Fn(&TaskId) -> bool) -> Vec<TaskId> {
        self.sessions
            .live_control()
            .into_iter()
            // A restarted Worker whose native control pipe was lost cannot offer the Task
            // for input: it is not available, and its execution is being ended.
            .filter(|task_id| !control_lost(task_id))
            .collect()
    }
}
