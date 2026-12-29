//! Launch and watch a direct child, retaining its group identity until reaped.

use std::process::Stdio;

use protocol::TaskId;
use tokio::process::Command;
use tokio::sync::{mpsc::Sender, watch};

use super::{
    open_append, sleep_until, AdapterError, End, ExecutionPhase, ExecutionRef, HandlingEnded,
    ProcessRunner, SpawnSpec, Spawned, StdinMode, GROUP_POLL,
};
use crate::process_group::{
    configure_process_group, group_alive, leader_exited, terminate_process_group, ProcessIdentity,
    Termination, CANCEL_GRACE,
};
use crate::shim::ControlInput;

mod leader;
use leader::LeaderExit;

impl ProcessRunner {
    pub(super) fn spawn_direct(
        &self,
        executor: &str,
        task_id: &TaskId,
        spec: SpawnSpec<'_>,
        on_exit: Sender<HandlingEnded>,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<Spawned, AdapterError> {
        // Files, not pipes, so a Worker crash never breaks the Harness. Append does not
        // truncate output the Harness already wrote before a crash.
        let stdout = open_append(spec.stdout_path).map_err(|source| AdapterError::Spawn {
            executor: executor.to_owned(),
            source,
        })?;
        let stderr = open_append(spec.stderr_path).map_err(|source| AdapterError::Spawn {
            executor: executor.to_owned(),
            source,
        })?;
        let mut command = Command::new(spec.program);
        command.env_remove("MYRLET_ADMIN_TOKEN");
        command.env("MYRLET_CREDENTIAL_MODE", "worker");
        command
            .args(spec.args)
            .stdin(match spec.stdin {
                StdinMode::Null => Stdio::null(),
                StdinMode::Prompt(_) | StdinMode::Control => Stdio::piped(),
            })
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .kill_on_drop(false);
        if let Some(dir) = spec.current_dir {
            command.current_dir(dir);
        }
        if let Some(hub_url) = spec.hub_url {
            command.env("MYRLET_HUB_URL", hub_url);
            command.env_remove("MYRLET_HUB_CA_FILE");
            if let Some(path) = spec.hub_ca_file {
                let path = std::path::absolute(path).map_err(|source| AdapterError::Spawn {
                    executor: executor.to_owned(),
                    source,
                })?;
                command.env("MYRLET_HUB_CA_FILE", path);
            }
        }
        configure_process_group(&mut command);

        let mut child = command.spawn().map_err(|source| AdapterError::Spawn {
            executor: executor.to_owned(),
            source,
        })?;
        // Captured while the child is unreaped: its PID stays allocated, so this is the
        // group ID of exactly this execution and cannot have been reused by another one.
        let pgid = child.id();
        // The boot ID, group ID, and leader start time make the reference durable: a
        // restarted Worker can prove or disprove that this group is still its execution.
        let identity = pgid.and_then(ProcessIdentity::capture);
        // Without a captured identity the reference cannot be resolved after a restart, so
        // it keeps the opaque generated form and only this process can ever cancel it.
        let execution_ref = ExecutionRef::new(identity.as_ref().map_or_else(
            || format!("exec_{}", uuid::Uuid::new_v4().simple()),
            ProcessIdentity::encode,
        ));
        let mut control_stdin = None;
        match (spec.stdin, child.stdin.take()) {
            (StdinMode::Prompt(text), Some(stdin)) => {
                // A short startup prompt fits the pipe buffer; a Harness that exits early
                // closes stdin, which is not a submission failure, but an undelivered prompt
                // must leave a trace instead of vanishing.
                tokio::spawn(deliver_startup_prompt(
                    task_id.clone(),
                    stdin,
                    text.as_bytes().to_vec(),
                ));
            }
            (StdinMode::Control, stdin) => control_stdin = stdin.map(ControlInput::Direct),
            _ => {}
        }
        let (phase_tx, phase) = watch::channel(ExecutionPhase::Running);

        let (mut cancel_rx, confirmed_tx) = self.register(&execution_ref);
        let runner = self.clone();
        let watched = execution_ref.clone();
        let watched_task = task_id.clone();
        tokio::spawn(async move {
            // Wait for the leader without reaping it: the unreaped zombie pins the
            // process-group ID so any descendant cleanup is signalled safely.
            let end = match pgid
                .and_then(|id| i32::try_from(id).ok())
                .filter(|id| *id > 0)
            {
                Some(pid) => {
                    let wait = await_unreaped_leader_exit(pid);
                    tokio::pin!(wait);
                    tokio::select! {
                        biased;
                        _ = sleep_until(deadline) => End::TimedOut,
                        _ = &mut cancel_rx => End::CancelRequested,
                        () = &mut wait => End::LeaderExited,
                    }
                }
                None => {
                    let wait = child.wait();
                    tokio::pin!(wait);
                    tokio::select! {
                        biased;
                        _ = sleep_until(deadline) => End::TimedOut,
                        _ = &mut cancel_rx => End::CancelRequested,
                        status = &mut wait => End::Exited {
                            status,
                            group_settled: true,
                        },
                    }
                }
            };
            phase_tx.send_replace(ExecutionPhase::Stopping);
            // End of handling is only reported when the Worker actually observed the
            // execution end. A failed wait or a process group that resisted termination
            // stays honestly unresolved instead of fabricating a Finish.
            let mut reason = match &end {
                End::TimedOut => protocol::RoundEndReason::Timeout,
                End::CancelRequested => protocol::RoundEndReason::Cancelled,
                End::LeaderExited | End::Exited { .. } => protocol::RoundEndReason::Terminated,
            };
            let mut exit_success = match &end {
                End::Exited {
                    status: Ok(status), ..
                } => Some(status.success()),
                _ => None,
            };
            let mut confirmed_tx = Some(confirmed_tx);
            let ended = match end {
                End::LeaderExited => {
                    LeaderExit {
                        child: &mut child,
                        task_id: &watched_task,
                        pgid,
                        cancel_rx: &mut cancel_rx,
                        cancel_open: true,
                        confirmed_tx: &mut confirmed_tx,
                        deadline,
                        reason: &mut reason,
                        exit_success: &mut exit_success,
                    }
                    .conclude()
                    .await
                }
                End::Exited { status: Ok(_), .. } => {
                    // No pinnable leader id was available; probe only, never signal after
                    // reaping.
                    if group_alive(pgid) {
                        tracing::warn!(
                            task = %watched_task,
                            ?pgid,
                            "leader exited while its process group is still alive; \
                             observing probe-only"
                        );
                        while group_alive(pgid) {
                            tokio::time::sleep(GROUP_POLL).await;
                        }
                    }
                    true
                }
                End::Exited {
                    status: Err(error), ..
                } => {
                    tracing::warn!(
                        %error,
                        task = %watched_task,
                        "execution wait failed; handling stays unresolved"
                    );
                    false
                }
                End::CancelRequested => {
                    let termination = terminate_process_group(&mut child, pgid, CANCEL_GRACE).await;
                    if let Some(sender) = confirmed_tx.take() {
                        let _ = sender.send(termination.confirmed());
                    }
                    converge_termination(termination, pgid, &watched_task, "cancelled execution")
                        .await
                }
                End::TimedOut => {
                    let termination = terminate_process_group(&mut child, pgid, CANCEL_GRACE).await;
                    if let Some(sender) = confirmed_tx.take() {
                        let _ = sender.send(termination.confirmed());
                    }
                    if !termination.confirmed() {
                        tracing::warn!(
                            task = %watched_task,
                            group_clear = termination.group_clear,
                            leader_exited = termination.leader_exited,
                            "timed-out execution could not be confirmed stopped"
                        );
                    }
                    converge_termination(termination, pgid, &watched_task, "timed-out execution")
                        .await
                }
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
            control_stdin,
            phase,
            shim: None,
        })
    }
}

/// Poll the unreaped leader until it exits, keeping its PID and process group pinned.
async fn await_unreaped_leader_exit(pid: i32) {
    while !leader_exited(pid) {
        tokio::time::sleep(GROUP_POLL).await;
    }
}

/// Finish an unconfirmed termination safely. After the leader was reaped, no group signal is
/// safe; continue probe-only observation until any remaining descendants disappear so the
/// Slot and Finish converge. A leader that resisted termination stays honestly unresolved.
async fn converge_termination(
    termination: Termination,
    pgid: Option<u32>,
    task_id: &TaskId,
    context: &str,
) -> bool {
    if termination.group_clear {
        return true;
    }
    if !termination.leader_exited {
        return false;
    }
    tracing::warn!(
        task = %task_id,
        ?pgid,
        "{context} process group remained after the leader was reaped; observing probe-only"
    );
    while group_alive(pgid) {
        tokio::time::sleep(GROUP_POLL).await;
    }
    true
}

/// Hand the startup prompt to the child's stdin and close it.
///
/// Delivery stays off the submission path because the prompt fits the pipe buffer and a
/// Harness may exit before reading it. A failure is still recorded with the Task ID: the
/// Harness may be running without its instructions, and that must never be silent.
pub(super) async fn deliver_startup_prompt(
    task_id: TaskId,
    mut stdin: tokio::process::ChildStdin,
    bytes: Vec<u8>,
) {
    use tokio::io::AsyncWriteExt;
    let delivered = async {
        stdin.write_all(&bytes).await?;
        stdin.shutdown().await
    }
    .await;
    if let Err(error) = delivered {
        tracing::warn!(
            task = %task_id,
            %error,
            "startup prompt was not fully delivered"
        );
    }
}
