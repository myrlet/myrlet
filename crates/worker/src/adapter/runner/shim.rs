//! Launch via the per-Task shim and observe both shim and Harness group exit.

use std::process::Stdio;
use std::time::Duration;

use protocol::{CancelState, ExecutionRef, TaskId};
use tokio::process::Command;
use tokio::sync::{mpsc::Sender, watch};

use super::{
    cancel_foreign_execution, sleep_until, AdapterError, End, ExecutionPhase, HandlingEnded,
    ProcessRunner, SpawnSpec, Spawned, GROUP_POLL,
};
use crate::adapter::ShimInfo;
use crate::process_group::{group_alive, CANCEL_ACK_BOUND, GROUP_SETTLE};
use crate::shim::{ControlInput, ShimClient, ShimProgram, ShimResponse, SOCKET_NAME};

impl ProcessRunner {
    /// Launch an interactive Harness through the thin per-Task shim process. The shim holds
    /// the Harness stdin independently of this Worker process and reports its identity on
    /// stdout before serving `shim.sock`.
    pub(super) async fn spawn_shim(
        &self,
        executor: &str,
        task_id: &TaskId,
        spec: SpawnSpec<'_>,
        on_exit: Sender<HandlingEnded>,
        shim_program: &ShimProgram,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<Spawned, AdapterError> {
        let spawn_error = |source: std::io::Error| AdapterError::Spawn {
            executor: executor.to_owned(),
            source,
        };
        let task_dir = spec.current_dir.ok_or_else(|| {
            spawn_error(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "interactive execution requires a task directory",
            ))
        })?;
        let socket_path = task_dir.join(SOCKET_NAME);
        let mut command = Command::new(shim_program.program());
        command.env_remove("MYRLET_ADMIN_TOKEN");
        command.env("MYRLET_CREDENTIAL_MODE", "worker");
        if shim_program.uses_worker_subcommand() {
            command.arg("shim");
        }
        command
            .arg("--socket")
            .arg(&socket_path)
            .arg("--stdout")
            .arg(spec.stdout_path)
            .arg("--stderr")
            .arg(spec.stderr_path)
            .arg("--cwd")
            .arg(task_dir)
            .arg("--")
            .arg(spec.program)
            .args(spec.args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(false);
        if let Some(hub_url) = spec.hub_url {
            command.env("MYRLET_HUB_URL", hub_url);
            command.env_remove("MYRLET_HUB_CA_FILE");
            if let Some(path) = spec.hub_ca_file {
                let path = std::path::absolute(path).map_err(spawn_error)?;
                command.env("MYRLET_HUB_CA_FILE", path);
            }
        }
        let mut child = command.spawn().map_err(spawn_error)?;
        let uncertain = || AdapterError::Uncertain {
            executor: executor.to_owned(),
        };
        let shim_pid = child.id().ok_or_else(uncertain)?;
        let stdout = child.stdout.take().ok_or_else(uncertain)?;
        let response =
            tokio::time::timeout(Duration::from_secs(10), crate::shim::read_response(stdout))
                .await
                .ok()
                .and_then(Result::ok);
        let status = match response {
            Some(ShimResponse {
                ok: true,
                status: Some(status),
                error: None,
            }) if status.alive && status.pgid != 0 && !status.execution_ref.is_empty() => status,
            Some(ShimResponse {
                ok: false,
                error: Some(message),
                status: None,
            }) => {
                // Only an explicit pre-launch refusal proves that no Harness exists.
                let _ = child.kill().await;
                return Err(spawn_error(std::io::Error::other(message)));
            }
            _ => {
                // Dropping the reader lets a late ready write fail. Killing the shim
                // could interrupt its group cleanup or strand a successful launch.
                return Err(uncertain());
            }
        };
        let execution_ref = ExecutionRef::new(status.execution_ref);
        let pgid = status.pgid;
        let client = ShimClient::new(socket_path.clone());
        let (phase_tx, phase) = watch::channel(ExecutionPhase::Running);
        let (mut cancel_rx, confirmed_tx) = self.register(&execution_ref);
        let runner = self.clone();
        let watched = execution_ref.clone();
        let watched_task = task_id.clone();
        let cancel_client = client.clone();
        tokio::spawn(async move {
            let end = tokio::select! {
                biased;
                _ = sleep_until(deadline) => End::TimedOut,
                _ = &mut cancel_rx => End::CancelRequested,
                status = async {
                    let status = child.wait().await;
                    let group_settled = if status.is_ok() {
                        // A crashed shim can leave its Harness alive. Keep cancellation and
                        // timeout selectable while the group settles; bound the probe so
                        // EPERM or a recycled PGID cannot pin the watcher forever.
                        let settled =
                            wait_for_group(|| group_alive(Some(pgid)), GROUP_SETTLE).await;
                        if !settled {
                            tracing::debug!(
                                pgid,
                                "shim exited while the Harness group probe stayed live; keeping handling unresolved"
                            );
                        }
                        settled
                    } else {
                        false
                    };
                    (status, group_settled)
                } => {
                    let (status, group_settled) = status;
                    End::Exited {
                        status,
                        group_settled,
                    }
                }
            };
            let reason = match &end {
                End::TimedOut => protocol::RoundEndReason::Timeout,
                End::CancelRequested => protocol::RoundEndReason::Cancelled,
                End::Exited { .. } => protocol::RoundEndReason::Terminated,
                End::LeaderExited => protocol::RoundEndReason::Terminated,
            };
            let exit_success = match &end {
                End::Exited {
                    status: Ok(status), ..
                } => Some(status.success()),
                _ => None,
            };
            let mut confirmed_tx = Some(confirmed_tx);
            let ended = match end {
                End::Exited {
                    status: Ok(_),
                    group_settled,
                } => {
                    if let Some(sender) = confirmed_tx.take() {
                        if cancel_rx.try_recv().is_ok() {
                            let _ = sender.send(group_settled);
                        }
                    }
                    group_settled
                }
                End::Exited {
                    status: Err(error), ..
                } => {
                    tracing::warn!(
                        %error,
                        task = %watched_task,
                        "shim wait failed; handling stays unresolved"
                    );
                    if let Some(sender) = confirmed_tx.take() {
                        let _ = sender.send(false);
                    }
                    false
                }
                End::CancelRequested | End::TimedOut => {
                    let confirmed =
                        cancel_shim_execution(&cancel_client, &mut child, &watched, pgid).await;
                    if let Some(sender) = confirmed_tx.take() {
                        let _ = sender.send(confirmed);
                    }
                    if matches!(end, End::TimedOut) && !confirmed {
                        tracing::warn!(
                            task = %watched_task,
                            group_clear = confirmed,
                            "timed-out execution could not be confirmed stopped"
                        );
                    }
                    confirmed
                }
                End::LeaderExited => true,
            };
            runner
                .finish(
                    phase_tx,
                    on_exit,
                    HandlingEnded {
                        reason,
                        exit_success,
                        task_id: watched_task,
                        execution_ref: watched,
                        group_gone: ended,
                    },
                )
                .await;
        });
        Ok(Spawned {
            execution_ref,
            control_stdin: Some(ControlInput::Shim(client)),
            phase,
            shim: Some(ShimInfo {
                socket: socket_path,
                pid: shim_pid,
            }),
        })
    }
}

/// Cancel through the shim's own process-group termination, then reap the shim child and
/// confirm the Harness group is gone. A lost shim is never evidence of Harness exit.
pub(super) async fn cancel_shim_execution(
    client: &ShimClient,
    child: &mut tokio::process::Child,
    execution_ref: &ExecutionRef,
    pgid: u32,
) -> bool {
    let cancel_ok = matches!(
        tokio::time::timeout(CANCEL_ACK_BOUND, client.cancel()).await,
        Ok(Ok(()))
    );
    let mut reaped = matches!(
        tokio::time::timeout(CANCEL_ACK_BOUND, child.wait()).await,
        Ok(Ok(_))
    );
    if !reaped
        && !cancel_ok
        && cancel_foreign_execution(execution_ref).await == CancelState::Confirmed
    {
        reaped = matches!(
            tokio::time::timeout(CANCEL_ACK_BOUND, child.wait()).await,
            Ok(Ok(_))
        );
    }
    if !reaped {
        return false;
    }
    if group_alive(Some(pgid)) {
        // Never signal by pgid alone. The recorded boot and leader identity must match,
        // and the bounded foreign termination must prove the group gone; a probe that
        // stays true (`EPERM` or a recycled PGID) cannot pin the cancel path.
        return cancel_foreign_execution(execution_ref).await == CancelState::Confirmed;
    }
    true
}

/// Wait until `live` reports false or `budget` elapses. After the shim exits, a group
/// probe can remain true on `EPERM` or a recycled PGID; it must never pin observation.
pub(super) async fn wait_for_group(mut live: impl FnMut() -> bool, budget: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        if !live() {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(GROUP_POLL).await;
    }
}
