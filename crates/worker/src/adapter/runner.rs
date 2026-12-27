//! Shared child-process lifecycle for the Process and Harness Adapters: spawn in a private
//! process group, capture stdout/stderr into files (never pipes), await exit in a
//! lightweight Tokio task, and signal on cancel. No stdout parsing happens here: Activity
//! is read back from `events.jsonl` by the runtime's activity tailer, and a native Harness
//! driver follows the same file for protocol records.

use std::collections::HashMap;
use std::fs::File;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protocol::CancelState;
use protocol::{ExecutionRef, TaskId};
use tokio::process::Command;
use tokio::sync::mpsc::Sender;
use tokio::sync::{oneshot, watch};

use super::{AdapterError, HandlingEnded, ShimInfo, SpawnSpec, StdinMode};
use crate::process_group::{
    configure_process_group, group_alive, group_has_other_members, leader_exited,
    terminate_pinned_group, terminate_process_group, ProcessIdentity, Termination,
    CANCEL_ACK_BOUND, CANCEL_GRACE,
};
#[cfg(unix)]
use crate::process_group::{probe_identity, terminate_foreign_group, Probe};
use crate::shim::{ControlInput, ShimClient, ShimProgram, ShimResponse, SOCKET_NAME};

/// How often a leader-exited group is re-checked for surviving descendants.
const GROUP_POLL: Duration = Duration::from_millis(25);
/// Bounded grace for an orphaned process group to exit on its own after its leader exited.
/// Expiry terminates the remaining group so a surviving descendant cannot retain the Slot
/// indefinitely.
const ORPHAN_GRACE: Duration = Duration::from_secs(2);

/// Cancellation rendezvous for one running execution. The exiting task owns the child
/// process; this handle only asks it to stop and reports what it observed.
#[derive(Debug)]
struct CancelHandle {
    request: oneshot::Sender<()>,
    confirmed: oneshot::Receiver<bool>,
}

/// Which event ended one watched execution.
enum End {
    /// The leader exited but remains unreaped, pinning its process-group ID for safe
    /// descendant cleanup.
    LeaderExited,
    /// No leader PID could be pinned; the fallback wait resolved and may still be an error.
    Exited(std::io::Result<std::process::ExitStatus>),
    /// A cancel request arrived.
    CancelRequested,
    /// The Task's execution timeout elapsed.
    TimedOut,
}

/// What the exit watcher has observed of one execution, published on
/// [`Spawned::phase`]. The watcher remains the only owner and reaper of the child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionPhase {
    Running,
    /// The leader exited, or a cancel or timeout started terminating the group.
    Stopping,
    /// The whole original group was observed gone; `HandlingEnded` follows.
    Ended,
    /// The group could not be shown gone; no `HandlingEnded` is reported.
    Unresolved,
}

/// One started execution.
#[derive(Debug)]
pub struct Spawned {
    pub execution_ref: ExecutionRef,
    /// The child's native control input, only for [`StdinMode::Control`].
    pub(crate) control_stdin: Option<ControlInput>,
    pub phase: watch::Receiver<ExecutionPhase>,
    /// Per-Task shim metadata when the execution was launched through the shim.
    pub shim: Option<ShimInfo>,
}

/// Active spawned children keyed by [`ExecutionRef`]. Clones share the same map, so a
/// native driver can terminate its own execution through the ordinary cancel path.
#[derive(Debug, Default, Clone)]
pub struct ProcessRunner {
    active: Arc<Mutex<HashMap<ExecutionRef, CancelHandle>>>,
    /// Resolved shim launcher for interactive executions. Absent keeps the direct process
    /// pipe path used by isolated unit tests.
    shim_program: Option<ShimProgram>,
}

impl ProcessRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_shim(shim_program: ShimProgram) -> Self {
        Self {
            active: Arc::default(),
            shim_program: Some(shim_program),
        }
    }

    /// Spawn the command in `spec` and report end of handling through `on_exit`.
    pub async fn spawn(
        &self,
        executor: &str,
        task_id: &TaskId,
        spec: SpawnSpec<'_>,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<Spawned, AdapterError> {
        // Validate before either child can exist. No watcher may fail after launch while
        // trying to construct its timer, even if an invalid Task bypassed Hub validation.
        let deadline = spec
            .timeout
            .map(|duration| {
                tokio::time::Instant::now()
                    .checked_add(duration)
                    .ok_or_else(|| AdapterError::Spawn {
                        executor: executor.to_owned(),
                        source: std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "execution timeout is not representable",
                        ),
                    })
            })
            .transpose()?;
        if matches!(spec.stdin, StdinMode::Control) {
            if let Some(program) = self.shim_program.clone() {
                return self
                    .spawn_shim(executor, task_id, spec, on_exit, &program, deadline)
                    .await;
            }
        }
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

        let (request, mut cancel_rx) = oneshot::channel();
        let (confirmed_tx, confirmed) = oneshot::channel();
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(execution_ref.clone(), CancelHandle { request, confirmed });
        let active = Arc::clone(&self.active);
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
                        status = &mut wait => End::Exited(status),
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
                End::LeaderExited | End::Exited(_) => protocol::RoundEndReason::Terminated,
            };
            let mut exit_success = match &end {
                End::Exited(Ok(status)) => Some(status.success()),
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
                End::Exited(Ok(_)) => {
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
                End::Exited(Err(error)) => {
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
            active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&watched);
            phase_tx.send_replace(if ended {
                ExecutionPhase::Ended
            } else {
                ExecutionPhase::Unresolved
            });
            if ended {
                // Await capacity rather than dropping: a stalled exit consumer must only
                // delay this event, never lose it. The spawned task is not on the reporting
                // path, so this backpressure cannot deadlock a live reconciliation.
                if on_exit
                    .send(HandlingEnded {
                        reason,
                        exit_success,
                        task_id: watched_task,
                        execution_ref: watched,
                    })
                    .await
                    .is_err()
                {
                    tracing::warn!("end-of-handling channel closed; end event was not delivered");
                }
            }
        });

        Ok(Spawned {
            execution_ref,
            control_stdin,
            phase,
            shim: None,
        })
    }

    /// Launch an interactive Harness through the thin per-Task shim process. The shim holds
    /// the Harness stdin independently of this Worker process and reports its identity on
    /// stdout before serving `shim.sock`.
    async fn spawn_shim(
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
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(10), async {
            use tokio::io::{AsyncBufReadExt, BufReader};
            BufReader::new(stdout).read_line(&mut line).await
        })
        .await;
        let response = match read {
            Ok(Ok(_)) if line.ends_with('\n') => serde_json::from_str::<ShimResponse>(&line).ok(),
            _ => None,
        };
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
                // Reaping the shim says nothing about the separate Harness process group.
                let _ = child.kill().await;
                return Err(uncertain());
            }
        };
        let execution_ref = ExecutionRef::new(status.execution_ref);
        let pgid = status.pgid;
        let client = ShimClient::new(socket_path.clone());
        let (phase_tx, phase) = watch::channel(ExecutionPhase::Running);
        let (request, mut cancel_rx) = oneshot::channel();
        let (confirmed_tx, confirmed) = oneshot::channel();
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(execution_ref.clone(), CancelHandle { request, confirmed });
        let active = Arc::clone(&self.active);
        let watched = execution_ref.clone();
        let watched_task = task_id.clone();
        let cancel_client = client.clone();
        tokio::spawn(async move {
            let end = tokio::select! {
                biased;
                _ = sleep_until(deadline) => End::TimedOut,
                _ = &mut cancel_rx => End::CancelRequested,
                status = async {
                    let status = child.wait().await?;
                    // A crashed shim can leave its Harness alive. Keep cancellation and
                    // timeout selectable until the group itself has disappeared.
                    while group_alive(Some(pgid)) {
                        tokio::time::sleep(GROUP_POLL).await;
                    }
                    std::io::Result::Ok(status)
                } => End::Exited(status),
            };
            let reason = match &end {
                End::TimedOut => protocol::RoundEndReason::Timeout,
                End::CancelRequested => protocol::RoundEndReason::Cancelled,
                End::Exited(_) => protocol::RoundEndReason::Terminated,
                End::LeaderExited => protocol::RoundEndReason::Terminated,
            };
            let exit_success = match &end {
                End::Exited(Ok(status)) => Some(status.success()),
                _ => None,
            };
            let mut confirmed_tx = Some(confirmed_tx);
            let ended = match end {
                End::Exited(Ok(_)) => {
                    if let Some(sender) = confirmed_tx.take() {
                        if cancel_rx.try_recv().is_ok() {
                            let _ = sender.send(true);
                        }
                    }
                    true
                }
                End::Exited(Err(error)) => {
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
                    let outcome =
                        cancel_shim_execution(&cancel_client, &mut child, &watched, pgid).await;
                    if let Some(sender) = confirmed_tx.take() {
                        let _ = sender.send(outcome.confirmed);
                    }
                    if matches!(end, End::TimedOut) && !outcome.confirmed {
                        tracing::warn!(
                            task = %watched_task,
                            group_clear = outcome.confirmed,
                            "timed-out execution could not be confirmed stopped"
                        );
                    }
                    outcome.ended
                }
                End::LeaderExited => true,
            };
            active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&watched);
            phase_tx.send_replace(if ended {
                ExecutionPhase::Ended
            } else {
                ExecutionPhase::Unresolved
            });
            if ended
                && on_exit
                    .send(HandlingEnded {
                        reason,
                        exit_success,
                        task_id: watched_task,
                        execution_ref: watched,
                    })
                    .await
                    .is_err()
            {
                tracing::warn!("end-of-handling channel closed; end event was not delivered");
            }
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

    /// Cancel one execution: `Confirmed` only when the whole original process group was
    /// observed to disappear, else `Uncertain`, because a missing handle or a merely
    /// delivered signal proves nothing about side effects.
    ///
    /// A reference that is not in this process's map belongs to an execution started
    /// before a restart. Its encoded identity is probed first; only a proven live group is
    /// signalled, and only its observed disappearance is confirmed.
    pub async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        let handle = self
            .active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(execution_ref);
        let Some(handle) = handle else {
            return cancel_foreign_execution(execution_ref).await;
        };
        if handle.request.send(()).is_err() {
            return CancelState::Uncertain; // handling already ended before the request
        }
        match tokio::time::timeout(CANCEL_ACK_BOUND, handle.confirmed).await {
            Ok(Ok(true)) => CancelState::Confirmed,
            _ => CancelState::Uncertain,
        }
    }

    /// Re-attach this process to a live Harness whose `shim.sock` survived a Worker restart.
    ///
    /// The shim keeps the native stdin; this watcher owns the same exit/cancel rendezvous a
    /// locally spawned shim execution has, and every explicit Cancel still travels through
    /// `shim.sock` instead of signalling the group directly.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn adopt_shim(
        &self,
        execution_ref: ExecutionRef,
        task_id: TaskId,
        client: ShimClient,
        shim_pid: u32,
        identity: Option<ProcessIdentity>,
        timeout: Option<Duration>,
        on_exit: Sender<HandlingEnded>,
    ) -> watch::Receiver<ExecutionPhase> {
        let (phase_tx, phase) = watch::channel(ExecutionPhase::Running);
        let (request, mut cancel_rx) = oneshot::channel();
        let (confirmed_tx, confirmed) = oneshot::channel();
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(execution_ref.clone(), CancelHandle { request, confirmed });
        let active = Arc::clone(&self.active);
        let watched = execution_ref.clone();
        let watched_task = task_id.clone();
        let cancel_client = client.clone();
        tokio::spawn(async move {
            // An old checkpoint may carry a timeout this host cannot represent. The
            // existing execution still needs its exit and cancel watcher; don't kill it
            // early or mistake a timer overflow for proof that handling ended.
            let deadline = timeout.and_then(|duration| {
                let deadline = tokio::time::Instant::now().checked_add(duration);
                if deadline.is_none() {
                    tracing::warn!(task = %watched_task, "recovered timeout is beyond the clock range; watching without a deadline");
                }
                deadline
            });
            let end = tokio::select! {
                biased;
                _ = sleep_until(deadline) => AdoptedEnd::TimedOut,
                _ = &mut cancel_rx => AdoptedEnd::CancelRequested,
                natural = wait_adopted_shim(&client, shim_pid, identity.as_ref()) => natural,
            };
            let reason = match &end {
                AdoptedEnd::TimedOut => protocol::RoundEndReason::Timeout,
                AdoptedEnd::CancelRequested => protocol::RoundEndReason::Cancelled,
                AdoptedEnd::Natural { .. } => protocol::RoundEndReason::Terminated,
            };
            let exit_success = match &end {
                AdoptedEnd::Natural { exit_code } => exit_code.map(|code| code == 0),
                _ => None,
            };
            let mut confirmed_tx = Some(confirmed_tx);
            let ended = match end {
                AdoptedEnd::Natural { .. } => {
                    if let Some(sender) = confirmed_tx.take() {
                        if cancel_rx.try_recv().is_ok() {
                            let _ = sender.send(true);
                        }
                    }
                    true
                }
                AdoptedEnd::CancelRequested | AdoptedEnd::TimedOut => {
                    let outcome = cancel_adopted_shim(
                        &cancel_client,
                        &watched,
                        identity.as_ref(),
                        CANCEL_GRACE,
                    )
                    .await;
                    if let Some(sender) = confirmed_tx.take() {
                        let _ = sender.send(outcome.confirmed);
                    }
                    if matches!(end, AdoptedEnd::TimedOut) && !outcome.confirmed {
                        tracing::warn!(
                            task = %watched_task,
                            "timed-out recovered execution could not be confirmed stopped"
                        );
                    }
                    outcome.ended
                }
            };
            active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&watched);
            phase_tx.send_replace(if ended {
                ExecutionPhase::Ended
            } else {
                ExecutionPhase::Unresolved
            });
            if ended
                && on_exit
                    .send(HandlingEnded {
                        reason,
                        exit_success,
                        task_id: watched_task,
                        execution_ref: watched,
                    })
                    .await
                    .is_err()
            {
                tracing::warn!("end-of-handling channel closed; end event was not delivered");
            }
        });
        phase
    }
}

enum AdoptedEnd {
    Natural { exit_code: Option<i32> },
    CancelRequested,
    TimedOut,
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

/// Execution state for a leader that exited but remains unreaped. Every real signal stays
/// pin-safe while the zombie leader is held; after reaping, observation is probe-only.
struct LeaderExit<'a> {
    child: &'a mut tokio::process::Child,
    task_id: &'a TaskId,
    pgid: Option<u32>,
    cancel_rx: &'a mut oneshot::Receiver<()>,
    cancel_open: bool,
    confirmed_tx: &'a mut Option<oneshot::Sender<bool>>,
    deadline: Option<tokio::time::Instant>,
    reason: &'a mut protocol::RoundEndReason,
    exit_success: &'a mut Option<bool>,
}

impl LeaderExit<'_> {
    fn deadline_passed(&self) -> bool {
        self.deadline
            .is_some_and(|deadline| tokio::time::Instant::now() >= deadline)
    }

    fn resolve_cancel(&mut self, confirmed: bool) {
        if let Some(sender) = self.confirmed_tx.take() {
            let _ = sender.send(confirmed);
        }
        self.cancel_open = false;
    }

    fn timeout_outcome(&mut self) {
        *self.reason = protocol::RoundEndReason::Timeout;
        *self.exit_success = None;
    }

    /// Observe an already-reaped leader's group until it disappears. No real signal is ever
    /// sent here because the leader was reaped. A pending cancel receives an immediate
    /// unconfirmed answer, and crossing the deadline normalizes the outcome to `Timeout`
    /// while probe-only observation continues until the group is gone.
    async fn probe_reaped_until_gone(&mut self) -> bool {
        loop {
            if !group_alive(self.pgid) {
                return true;
            }
            if self.deadline_passed() {
                self.timeout_outcome();
            }
            let sleep = tokio::time::sleep(GROUP_POLL);
            tokio::pin!(sleep);
            if self.cancel_open {
                tokio::select! {
                    biased;
                    () = &mut sleep => {}
                    _ = &mut *self.cancel_rx => {
                        self.resolve_cancel(false);
                    }
                }
            } else {
                sleep.await;
            }
        }
    }

    /// Reap the already-exited leader and, if a racing descendant remains, keep observing the
    /// group probe-only instead of signalling after the PGID stops being pinned.
    async fn finish_reaped_leader(&mut self) -> bool {
        match self.child.wait().await {
            Ok(status) => {
                *self.exit_success = Some(status.success());
                if group_alive(self.pgid) {
                    tracing::warn!(
                        task = %self.task_id,
                        pgid = ?self.pgid,
                        "leader exited while its process group is still alive; \
                         observing probe-only"
                    );
                    return self.probe_reaped_until_gone().await;
                }
                if self.deadline_passed() {
                    self.timeout_outcome();
                }
                if self.cancel_open && self.cancel_rx.try_recv().is_ok() {
                    self.resolve_cancel(true);
                }
                true
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    task = %self.task_id,
                    "execution wait failed; handling stays unresolved"
                );
                false
            }
        }
    }

    async fn terminate_on_timeout(&mut self) -> bool {
        self.timeout_outcome();
        tracing::warn!(
            task = %self.task_id,
            pgid = ?self.pgid,
            "execution timeout elapsed during orphan cleanup; terminating the pinned group"
        );
        let termination =
            terminate_pinned_group(self.child, self.pgid, CANCEL_GRACE, self.deadline).await;
        self.resolve_cancel(termination.confirmed());
        if termination.group_clear {
            true
        } else if termination.leader_exited {
            tracing::warn!(
                task = %self.task_id,
                pgid = ?self.pgid,
                "timed-out execution could not confirm the group gone; observing probe-only"
            );
            self.probe_reaped_until_gone().await
        } else {
            false
        }
    }

    async fn terminate_forced(&mut self) -> bool {
        tracing::warn!(
            task = %self.task_id,
            pgid = ?self.pgid,
            "orphaned process group survived its grace; terminating the pinned group"
        );
        let termination =
            terminate_pinned_group(self.child, self.pgid, CANCEL_GRACE, self.deadline).await;
        self.resolve_cancel(termination.confirmed());
        if self.deadline_passed() {
            self.timeout_outcome();
        } else {
            // Forced cleanup of surviving descendants is abnormal even when the leader exited 0.
            *self.exit_success = Some(false);
        }
        if termination.group_clear {
            true
        } else if termination.leader_exited {
            tracing::warn!(
                task = %self.task_id,
                pgid = ?self.pgid,
                "forced orphan cleanup could not confirm the group gone; observing probe-only"
            );
            self.probe_reaped_until_gone().await
        } else {
            false
        }
    }

    async fn conclude(mut self) -> bool {
        if self.deadline_passed() {
            return self.terminate_on_timeout().await;
        }
        if group_has_other_members(self.pgid) != Some(true) {
            // No observable descendant, or membership cannot be inspected reliably: reap
            // and probe only, never signal after the PGID stops being pinned.
            return self.finish_reaped_leader().await;
        }
        tracing::warn!(
            task = %self.task_id,
            pgid = ?self.pgid,
            "leader exited while its process group is still alive; \
             waiting a bounded grace before terminating the remaining group"
        );
        let grace_deadline = tokio::time::Instant::now() + ORPHAN_GRACE;
        let mut terminate_now = false;
        let mut timeout_now = false;
        loop {
            if group_has_other_members(self.pgid) == Some(false) {
                break;
            }
            if self.deadline_passed() {
                timeout_now = true;
                break;
            }
            let now = tokio::time::Instant::now();
            if now >= grace_deadline {
                terminate_now = true;
                break;
            }
            let mut wake = (now + GROUP_POLL).min(grace_deadline);
            if let Some(deadline) = self.deadline {
                wake = wake.min(deadline);
            }
            let sleep = tokio::time::sleep_until(wake);
            tokio::pin!(sleep);
            if self.cancel_open {
                tokio::select! {
                    biased;
                    () = &mut sleep => {}
                    _ = &mut *self.cancel_rx => {
                        self.cancel_open = false;
                        if self.deadline_passed() {
                            timeout_now = true;
                        } else {
                            terminate_now = true;
                        }
                        break;
                    }
                }
            } else {
                sleep.await;
            }
        }
        if timeout_now {
            return self.terminate_on_timeout().await;
        }
        if !terminate_now {
            return self.finish_reaped_leader().await;
        }
        self.terminate_forced().await
    }
}

/// Hand the startup prompt to the child's stdin and close it.
///
/// Delivery stays off the submission path because the prompt fits the pipe buffer and a
/// Harness may exit before reading it. A failure is still recorded with the Task ID: the
/// Harness may be running without its instructions, and that must never be silent.
async fn deliver_startup_prompt(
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

struct ShimCancelOutcome {
    confirmed: bool,
    ended: bool,
}

/// Cancel through the shim's own process-group termination, then reap the shim child and
/// confirm the Harness group is gone. A lost shim is never evidence of Harness exit.
async fn cancel_shim_execution(
    client: &ShimClient,
    child: &mut tokio::process::Child,
    execution_ref: &ExecutionRef,
    pgid: u32,
) -> ShimCancelOutcome {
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
        return ShimCancelOutcome {
            confirmed: false,
            ended: false,
        };
    }
    if group_alive(Some(pgid)) {
        // Never signal by pgid alone. The recorded boot and leader identity must match.
        let _ = cancel_foreign_execution(execution_ref).await;
        while group_alive(Some(pgid)) {
            tokio::time::sleep(GROUP_POLL).await;
        }
    }
    ShimCancelOutcome {
        confirmed: true,
        ended: true,
    }
}

/// Cancel an execution this process did not spawn, proving identity before any signal.
async fn cancel_foreign_execution(execution_ref: &ExecutionRef) -> CancelState {
    let Some(identity) = ProcessIdentity::parse(execution_ref.as_str()) else {
        return CancelState::Uncertain;
    };
    match probe_identity(&identity) {
        Probe::Gone => CancelState::Confirmed,
        // Only a proven live group is signalled, and only its observed disappearance
        // confirms the cancel.
        Probe::Alive if terminate_foreign_group(&identity).await => {
            match probe_identity(&identity) {
                Probe::Gone => CancelState::Confirmed,
                _ => CancelState::Uncertain,
            }
        }
        _ => CancelState::Uncertain,
    }
}

/// Poll a recovered shim until the shim reports its Harness exited or the recorded process
/// group is proven gone. An unreachable shim with a still-live or unprovable group is never a
/// natural exit.
async fn wait_adopted_shim(
    client: &ShimClient,
    shim_pid: u32,
    identity: Option<&ProcessIdentity>,
) -> AdoptedEnd {
    let mut warned = false;
    loop {
        match client.status().await {
            Ok(status) => {
                if !status.alive {
                    return AdoptedEnd::Natural {
                        exit_code: status.exit_code,
                    };
                }
            }
            Err(error) => {
                if identity.is_some_and(|identity| matches!(probe_identity(identity), Probe::Gone))
                {
                    return AdoptedEnd::Natural { exit_code: None };
                }
                if !warned {
                    warned = true;
                    tracing::warn!(
                        shim_pid,
                        %error,
                        "recovered shim is unreachable but its recorded Harness process group is not proven gone; keeping the execution unresolved"
                    );
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

struct AdoptedCancelOutcome {
    confirmed: bool,
    ended: bool,
}

/// Terminate a recovered execution through `shim.sock`; a successful socket reply alone never
/// confirms termination. The recorded group must be observed gone, and when it remains alive
/// after the shim grace the proven foreign-group cancel is attempted as the fallback.
async fn cancel_adopted_shim(
    client: &ShimClient,
    execution_ref: &ExecutionRef,
    identity: Option<&ProcessIdentity>,
    grace: Duration,
) -> AdoptedCancelOutcome {
    let cancel_ok = matches!(
        tokio::time::timeout(CANCEL_ACK_BOUND, client.cancel()).await,
        Ok(Ok(()))
    );
    let mut confirmed = false;
    if cancel_ok {
        if let Some(identity) = identity {
            let deadline = tokio::time::Instant::now() + grace;
            while !matches!(probe_identity(identity), Probe::Gone)
                && tokio::time::Instant::now() < deadline
            {
                tokio::time::sleep(GROUP_POLL).await;
            }
            if matches!(probe_identity(identity), Probe::Gone) {
                confirmed = true;
            }
        }
    }
    if !confirmed {
        confirmed = cancel_foreign_execution(execution_ref).await == CancelState::Confirmed;
    }
    AdoptedCancelOutcome {
        confirmed,
        ended: confirmed,
    }
}

/// Open an append-only capture file for the Harness's own stdout or stderr.
///
/// The file is created `0600`, never follows a final symlink, and an existing file must
/// already be an owner-only regular file: Myrlet fails closed instead of widening it.
pub(crate) fn open_append(path: &std::path::Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    protocol::verify_private_file_handle(path, &file).map_err(std::io::Error::other)?;
    Ok(file)
}

/// Sleep until `deadline`, or never when the Task set no execution timeout.
async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use std::process::Stdio;

    use protocol::{ExecutionRef, TaskId};

    use super::{
        cancel_adopted_shim, deliver_startup_prompt, open_append, wait_adopted_shim, AdoptedEnd,
        LeaderExit,
    };
    use crate::process_group::{group_alive, probe_identity, Probe, ProcessIdentity};
    use crate::shim::ShimClient;

    #[tokio::test]
    async fn unrepresentable_timeout_is_rejected_before_direct_or_shim_spawn() {
        let dir = tempfile::tempdir().unwrap();
        let task = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        let stdout = dir.path().join("events.jsonl");
        let stderr = dir.path().join("stderr.log");
        let spec = super::SpawnSpec {
            program: std::path::Path::new("/bin/true"),
            args: &[],
            stdin: super::StdinMode::Control,
            current_dir: Some(dir.path()),
            stdout_path: &stdout,
            stderr_path: &stderr,
            timeout: Some(Duration::from_secs(u64::MAX)),
            hub_url: None,
            hub_ca_file: None,
        };
        for runner in [
            super::ProcessRunner::new(),
            super::ProcessRunner::with_shim(super::ShimProgram::Binary("/bin/true".into())),
        ] {
            let (tx, _) = tokio::sync::mpsc::channel(1);
            let result = runner.spawn("test", &task, spec, tx).await;
            assert!(matches!(
                result,
                Err(super::AdapterError::Spawn { source, .. })
                    if source.kind() == std::io::ErrorKind::InvalidInput
            ));
            assert!(!stdout.exists() && !stderr.exists());
        }
    }

    #[tokio::test]
    async fn unrepresentable_recovered_timeout_keeps_the_exit_watcher() {
        let dir = tempfile::tempdir().unwrap();
        let client = ShimClient::new(dir.path().join("missing.sock"));
        let (mut child, identity, execution_ref) = spawn_adopted_group("exec sleep 30");
        let runner = super::ProcessRunner::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let _phase = runner.adopt_shim(
            execution_ref.clone(),
            TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            client,
            999_999,
            Some(identity),
            Some(Duration::from_secs(u64::MAX)),
            tx,
        );
        child.kill().await.expect("end the recovered execution");
        let ended = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .expect("the watcher observes the disappearance")
            .expect("the watcher did not panic");
        assert_eq!(ended.execution_ref, execution_ref);
        assert_eq!(ended.reason, protocol::RoundEndReason::Terminated);
    }

    #[test]
    fn capture_files_are_private_and_append() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("events.jsonl");
        {
            let mut file = open_append(&path).expect("create capture file");
            file.write_all(b"one\n").expect("write");
        }
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);

        {
            let mut file = open_append(&path).expect("reopen capture file");
            file.write_all(b"two\n").expect("write");
        }
        assert_eq!(
            std::fs::read_to_string(&path).expect("read capture file"),
            "one\ntwo\n"
        );
    }

    #[tokio::test]
    async fn an_undelivered_startup_prompt_is_logged_and_does_not_abort_the_run() {
        use std::sync::{Arc, Mutex};

        use tracing_subscriber::fmt::MakeWriter;

        #[derive(Clone, Default)]
        struct Captured(Arc<Mutex<Vec<u8>>>);

        impl std::io::Write for Captured {
            fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend_from_slice(buffer);
                Ok(buffer.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        impl<'a> MakeWriter<'a> for Captured {
            type Writer = Captured;

            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }

        let captured = Captured::default();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(captured.clone())
            .finish();
        tracing::subscriber::set_global_default(subscriber)
            .expect("install the capturing subscriber for this test binary");

        // A child that exits before reading closes the read end of the pipe, so the prompt
        // write fails once the child has been reaped.
        let mut child = tokio::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("exit 0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn a child that exits without reading stdin");
        let stdin = child.stdin.take().expect("piped stdin");
        child.wait().await.expect("reap the child");

        deliver_startup_prompt(
            TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            stdin,
            b"startup prompt".to_vec(),
        )
        .await;

        let logs = String::from_utf8(
            captured
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
        .expect("captured logs are UTF-8");
        assert!(
            logs.contains("startup prompt was not fully delivered"),
            "the failed delivery must be logged, captured: {logs:?}"
        );
        assert!(
            logs.contains("ABCDEFGHJKMNPQRS"),
            "the log must name the Task, captured: {logs:?}"
        );
    }

    #[test]
    fn an_existing_permissive_capture_file_fails_closed() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("stderr.log");
        std::fs::write(&path, b"{}").expect("write capture file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");

        assert!(open_append(&path).is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancel_during_probe_only_observation_is_answered_promptly_unconfirmed() {
        use tokio::sync::oneshot;

        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .args(["-c", "sleep 30 & exit 0"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command.process_group(0);
        let mut child = command.spawn().expect("spawn group leader");
        let pgid = child.id().expect("leader pid");
        assert!(child.wait().await.expect("reap leader").success());
        assert!(
            crate::process_group::group_alive(Some(pgid)),
            "the descendant keeps the group alive after the leader is reaped"
        );

        let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        let (request_tx, cancel_rx) = oneshot::channel();
        let (confirmed_tx, confirmed_rx) = oneshot::channel();
        let observer = tokio::spawn(async move {
            let mut cancel_rx = cancel_rx;
            let mut confirmed_tx = Some(confirmed_tx);
            let mut reason = protocol::RoundEndReason::Terminated;
            let mut exit_success = None;
            let mut leader = LeaderExit {
                child: &mut child,
                task_id: &task_id,
                pgid: Some(pgid),
                cancel_rx: &mut cancel_rx,
                cancel_open: true,
                confirmed_tx: &mut confirmed_tx,
                deadline: None,
                reason: &mut reason,
                exit_success: &mut exit_success,
            };
            leader.probe_reaped_until_gone().await
        });

        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = request_tx.send(());
        let confirmed = tokio::time::timeout(Duration::from_secs(1), confirmed_rx)
            .await
            .expect("probe-only observation services cancel promptly")
            .expect("cancel confirmation is sent");
        assert!(
            !confirmed,
            "a reaped leader cannot enable a signal, so cancel is unconfirmed"
        );

        // SAFETY: negative pid targets only the isolated process group this test spawned.
        unsafe {
            libc::kill(-(pgid as i32), libc::SIGKILL);
        }
        let ended = tokio::time::timeout(Duration::from_secs(2), observer)
            .await
            .expect("observer finishes once the group disappears")
            .expect("observer task joins");
        assert!(
            ended,
            "group disappearance completes probe-only observation"
        );
    }

    async fn fake_ok_shim(socket: &std::path::Path) -> tokio::task::JoinHandle<()> {
        let listener = tokio::net::UnixListener::bind(socket).expect("bind fake shim");
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut stream, _) = listener.accept().await.expect("accept fake shim client");
            let mut buf = [0_u8; 256];
            let _ = stream.read(&mut buf).await;
            stream
                .write_all(b"{\"ok\":true}\n")
                .await
                .expect("write fake shim reply");
            let _ = stream.flush().await;
        })
    }

    fn spawn_adopted_group(script: &str) -> (tokio::process::Child, ProcessIdentity, ExecutionRef) {
        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        let child = command.spawn().expect("spawn adopted group");
        let pid = child.id().expect("child pid");
        let identity = ProcessIdentity::capture(pid).expect("capture process identity");
        let execution_ref = ExecutionRef::new(identity.encode());
        (child, identity, execution_ref)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reaped_shim_does_not_strand_its_verified_live_group_on_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let client = ShimClient::new(dir.path().join("missing.sock"));
        let mut shim = tokio::process::Command::new("/bin/true").spawn().unwrap();
        shim.wait().await.unwrap();
        let (mut child, identity, execution_ref) = spawn_adopted_group("exec sleep 30");
        let pid = child.id().unwrap();
        let reaper = tokio::spawn(async move { child.wait().await.unwrap() });
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            super::cancel_shim_execution(&client, &mut shim, &execution_ref, pid),
        )
        .await;
        if result.is_err() {
            let _ = super::cancel_foreign_execution(&execution_ref).await;
        }
        let outcome = result.expect("live group must not be left waiting on a dead shim");
        assert!(outcome.confirmed && outcome.ended);
        assert_eq!(probe_identity(&identity), Probe::Gone);
        assert!(!reaper.await.unwrap().success());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn adopted_shim_cancel_verifies_group_and_falls_back_after_socket_ok() {
        let directory = tempfile::tempdir().expect("temp dir");
        let socket = directory.path().join("shim.sock");
        let server = fake_ok_shim(&socket).await;
        let (child, identity, execution_ref) = spawn_adopted_group("exec sleep 60");
        let reaper = tokio::spawn(async move {
            let mut child = child;
            let _ = child.wait().await;
        });
        let client = ShimClient::new(socket);
        let outcome = cancel_adopted_shim(
            &client,
            &execution_ref,
            Some(&identity),
            Duration::from_millis(50),
        )
        .await;
        assert!(
            outcome.confirmed,
            "an ok socket reply alone must not confirm a live group; foreign fallback did"
        );
        assert!(outcome.ended);
        assert_eq!(probe_identity(&identity), Probe::Gone);
        server.await.expect("fake shim task");
        reaper.await.expect("reaper task");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn adopted_shim_cancel_remains_unresolved_when_group_not_proven_gone() {
        let directory = tempfile::tempdir().expect("temp dir");
        let socket = directory.path().join("shim.sock");
        let server = fake_ok_shim(&socket).await;
        let (mut child, identity, _) = spawn_adopted_group("exec sleep 60");
        let unprovable = ProcessIdentity {
            leader_start: format!("{}-bogus", identity.leader_start),
            ..identity.clone()
        };
        let execution_ref = ExecutionRef::new(unprovable.encode());
        let client = ShimClient::new(socket);
        let outcome = cancel_adopted_shim(
            &client,
            &execution_ref,
            Some(&unprovable),
            Duration::from_millis(50),
        )
        .await;
        assert!(!outcome.confirmed);
        assert!(
            !outcome.ended,
            "an ok socket reply with a live/unprovable group must stay unresolved"
        );
        assert_eq!(probe_identity(&unprovable), Probe::Unprovable);
        assert!(group_alive(Some(identity.pgid as u32)));
        // SAFETY: negative pid targets only the isolated process group this test spawned.
        unsafe {
            libc::kill(-identity.pgid, libc::SIGKILL);
        }
        let _ = child.wait().await;
        server.await.expect("fake shim task");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn adopted_shim_wait_never_fabricates_natural_exit_without_proven_gone_group() {
        let directory = tempfile::tempdir().expect("temp dir");
        let client = ShimClient::new(directory.path().join("missing.sock"));
        let (mut child, identity, _) = spawn_adopted_group("exec sleep 60");
        let unprovable = ProcessIdentity {
            leader_start: format!("{}-bogus", identity.leader_start),
            ..identity.clone()
        };
        let alive = tokio::time::timeout(
            Duration::from_millis(80),
            wait_adopted_shim(&client, 999_999, Some(&identity)),
        )
        .await;
        assert!(
            alive.is_err(),
            "a missing shim with a live Harness group must not converge as a natural exit"
        );
        let unknown = tokio::time::timeout(
            Duration::from_millis(80),
            wait_adopted_shim(&client, 999_999, Some(&unprovable)),
        )
        .await;
        assert!(
            unknown.is_err(),
            "a missing shim with an unprovable process group must not converge as a natural exit"
        );
        // SAFETY: negative pid targets only the isolated process group this test spawned.
        unsafe {
            libc::kill(-identity.pgid, libc::SIGKILL);
        }
        let _ = child.wait().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn adopted_shim_wait_accepts_proven_gone_group_when_socket_is_gone() {
        let directory = tempfile::tempdir().expect("temp dir");
        let client = ShimClient::new(directory.path().join("missing.sock"));
        let (mut child, identity, _) = spawn_adopted_group("exec sleep 60");
        // SAFETY: negative pid targets only the isolated process group this test spawned.
        unsafe {
            libc::kill(-identity.pgid, libc::SIGKILL);
        }
        let _ = child.wait().await;
        let end = tokio::time::timeout(
            Duration::from_secs(1),
            wait_adopted_shim(&client, 999_999, Some(&identity)),
        )
        .await
        .expect("proven-gone group returns promptly");
        assert!(matches!(end, AdoptedEnd::Natural { exit_code: None }));
    }
}
