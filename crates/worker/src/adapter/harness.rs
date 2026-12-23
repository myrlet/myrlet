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
const OPEN_REPLY_MARGIN: Duration = Duration::from_secs(150);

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

    /// Interactive Harness adapter whose native stdin is owned by the per-Task shim.
    pub fn with_args_and_shim(
        kind: HarnessKind,
        program: Option<PathBuf>,
        args: Vec<String>,
        shim_program: PathBuf,
    ) -> Self {
        Self {
            kind,
            program: program.unwrap_or_else(|| PathBuf::from(kind.program())),
            args,
            runner: ProcessRunner::with_shim(shim_program),
            sessions: Arc::default(),
        }
    }

    fn start_error(
        &self,
        diagnostic: impl Into<String>,
        reason: protocol::RoundEndReason,
        exit_success: Option<bool>,
        start_failure: bool,
    ) -> AdapterError {
        AdapterError::Start {
            executor: self.kind.program().to_owned(),
            diagnostic: diagnostic.into(),
            reason,
            exit_success,
            start_failure,
        }
    }
}

/// Whether an unopened execution may be reported as an `AdapterError::Start`.
///
/// `terminated` is proof from `ProcessRunner::cancel`; an observed `HandlingEnded` means the
/// watcher also proved the group gone. Otherwise the execution must remain tracked through
/// `on_exit` so the Slot stays occupied until termination is confirmed.
fn should_report_start_failure(
    terminated: bool,
    start_failure: bool,
    ended_received: bool,
) -> bool {
    ended_received || (terminated && start_failure)
}

#[async_trait]
impl ExecutorAdapter for HarnessCliAdapter {
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        let harness = self.kind.harness();
        let on_spawn = req.on_spawn.clone();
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
            .spawn(self.kind.program(), &req.task_id, spec, exit_tx)
            .await?;
        let execution_ref = spawned.execution_ref.clone();
        let spawned_shim = spawned.shim.clone();
        let Some(stdin) = spawned.control_stdin else {
            if let Some(on_spawn) = &on_spawn {
                on_spawn
                    .record_with_shim(&execution_ref, spawned_shim)
                    .await;
            }
            if self.runner.cancel(&execution_ref).await == CancelState::Confirmed {
                return Err(self.start_error(
                    "the native control pipe was not created",
                    protocol::RoundEndReason::Cancelled,
                    None,
                    true,
                ));
            }
            // Cancellation could not prove the group gone: keep watching through the
            // Runner's exit callback so the Slot stays occupied until termination is real.
            tokio::spawn(async move {
                if let Some(ended) = exit_rx.recv().await {
                    let _ = on_exit.send(ended).await;
                }
            });
            return Ok(execution_ref);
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
        // The driver is already running the native open concurrently; record the identity
        // before we await its result so a slow Session open can never drop it.
        if let Some(on_spawn) = &on_spawn {
            on_spawn
                .record_with_shim(&execution_ref, spawned_shim)
                .await;
        }
        // Only the process watcher can prove termination. On a normal open its notification
        // is delayed until the driver has consumed and checkpointed the final native records.
        let opened = tokio::time::timeout(OPEN_REPLY_MARGIN, opened).await;
        match opened {
            Ok(Ok(Opened::Failed {
                diagnostic,
                terminated,
                start_failure,
            })) if terminated || start_failure => {
                // The process was spawned and may have ended, or the Session open itself was
                // explicitly refused/unanswered/undelivered. The Runner watcher is the
                // authority for natural-exit reason/status when it is available.
                let ended = tokio::time::timeout(Duration::from_secs(5), exit_rx.recv()).await;
                let _ = driver.await;
                let ended = ended.unwrap_or_default();
                if should_report_start_failure(terminated, start_failure, ended.is_some()) {
                    match ended {
                        Some(ended) => Err(self.start_error(
                            diagnostic,
                            ended.reason,
                            ended.exit_success,
                            start_failure,
                        )),
                        // Group already proven gone by the Runner cancellation, but no exit
                        // event was delivered within the grace wait.
                        None => Err(self.start_error(
                            diagnostic,
                            protocol::RoundEndReason::Cancelled,
                            None,
                            true,
                        )),
                    }
                } else {
                    // Cancellation was not confirmed and no exit callback arrived: keep the
                    // execution tracked so its Slot stays occupied until the watcher proves
                    // the group gone, instead of claiming a Finish on a possibly live group.
                    tokio::spawn(async move {
                        if let Some(ended) = exit_rx.recv().await {
                            let _ = on_exit.send(ended).await;
                        }
                    });
                    Ok(execution_ref)
                }
            }
            Ok(Err(_)) => {
                // The driver exited without reporting an open outcome; converge through the
                // ordinary unconfirmed-end path instead of fabricating a classification.
                tokio::spawn(async move {
                    if let Some(ended) = exit_rx.recv().await {
                        let _ = driver.await;
                        let _ = on_exit.send(ended).await;
                    }
                });
                Ok(execution_ref)
            }
            Err(_) => {
                // The open exceeded the whole cumulative handshake budget. Only an explicit
                // confirmed cancellation is a start failure; an unproven cancel stays tracked
                // through the watcher so the Slot is not freed while the group may still live.
                let cancel = self.runner.cancel(&execution_ref).await;
                if cancel == CancelState::Confirmed {
                    let _ = driver.await;
                    Err(self.start_error(
                        format!(
                            "native Session open did not complete within {} s",
                            OPEN_REPLY_MARGIN.as_secs()
                        ),
                        protocol::RoundEndReason::Cancelled,
                        None,
                        true,
                    ))
                } else {
                    tokio::spawn(async move {
                        let _ = driver.await;
                        if let Some(ended) = exit_rx.recv().await {
                            let _ = on_exit.send(ended).await;
                        }
                    });
                    Ok(execution_ref)
                }
            }
            // An ordinary confirmed open converges through the normal exit callback.
            Ok(Ok(Opened::Ready)) | Ok(Ok(Opened::Failed { .. })) => {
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

#[cfg(test)]
mod tests {
    use super::should_report_start_failure;

    #[test]
    fn rejected_open_with_unconfirmed_cancel_stays_tracked_instead_of_start_failure() {
        assert!(!should_report_start_failure(false, true, false));
        assert!(!should_report_start_failure(false, false, false));
    }

    #[test]
    fn confirmed_termination_or_observed_end_reports_the_start_failure() {
        assert!(should_report_start_failure(true, true, false));
        assert!(should_report_start_failure(false, true, true));
        assert!(should_report_start_failure(true, false, true));
    }
}
