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
use tokio::process::{ChildStdin, Command};
use tokio::sync::mpsc::Sender;
use tokio::sync::{oneshot, watch};

use super::{AdapterError, HandlingEnded, SpawnSpec, StdinMode};
use crate::process_group::{
    configure_process_group, group_alive, group_has_other_members, leader_exited,
    terminate_pinned_group, terminate_process_group, ProcessIdentity, CANCEL_ACK_BOUND,
    CANCEL_GRACE,
};
#[cfg(unix)]
use crate::process_group::{probe_identity, terminate_foreign_group, Probe};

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
    /// The child's stdin pipe, only for [`StdinMode::Control`].
    pub control_stdin: Option<ChildStdin>,
    pub phase: watch::Receiver<ExecutionPhase>,
}

/// Active spawned children keyed by [`ExecutionRef`]. Clones share the same map, so a
/// native driver can terminate its own execution through the ordinary cancel path.
#[derive(Debug, Default, Clone)]
pub struct ProcessRunner {
    active: Arc<Mutex<HashMap<ExecutionRef, CancelHandle>>>,
}

impl ProcessRunner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Spawn the command in `spec` and report end of handling through `on_exit`.
    pub fn spawn(
        &self,
        executor: &str,
        task_id: &TaskId,
        spec: SpawnSpec<'_>,
        on_exit: Sender<HandlingEnded>,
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
            (StdinMode::Control, stdin) => control_stdin = stdin,
            _ => {}
        }
        let (phase_tx, phase) = watch::channel(ExecutionPhase::Running);

        // Without a captured identity the reference cannot be resolved after a restart, so
        // it keeps the opaque generated form and only this process can ever cancel it.
        let execution_ref = ExecutionRef::new(identity.as_ref().map_or_else(
            || format!("exec_{}", uuid::Uuid::new_v4().simple()),
            ProcessIdentity::encode,
        ));
        let (request, mut cancel_rx) = oneshot::channel();
        let (confirmed_tx, confirmed) = oneshot::channel();
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(execution_ref.clone(), CancelHandle { request, confirmed });
        let active = Arc::clone(&self.active);
        let watched = execution_ref.clone();
        let watched_task = task_id.clone();
        let timeout = spec.timeout;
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
                        () = &mut wait => End::LeaderExited,
                        _ = &mut cancel_rx => End::CancelRequested,
                        _ = sleep_for(timeout) => End::TimedOut,
                    }
                }
                None => {
                    let wait = child.wait();
                    tokio::pin!(wait);
                    tokio::select! {
                        status = &mut wait => End::Exited(status),
                        _ = &mut cancel_rx => End::CancelRequested,
                        _ = sleep_for(timeout) => End::TimedOut,
                    }
                }
            };
            phase_tx.send_replace(ExecutionPhase::Stopping);
            // End of handling is only reported when the Worker actually observed the
            // execution end. A failed wait or a process group that resisted termination
            // stays honestly unresolved instead of fabricating a Finish.
            let reason = match &end {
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
                    conclude_leader_exit(
                        &mut child,
                        &watched_task,
                        pgid,
                        &mut cancel_rx,
                        &mut confirmed_tx,
                        &mut exit_success,
                    )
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
                        await_group_gone_observed(pgid).await;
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
                    termination.confirmed()
                }
                End::TimedOut => {
                    let termination = terminate_process_group(&mut child, pgid, CANCEL_GRACE).await;
                    if !termination.confirmed() {
                        tracing::warn!(
                            task = %watched_task,
                            group_clear = termination.group_clear,
                            "timed-out execution could not be confirmed stopped"
                        );
                    }
                    termination.confirmed()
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
}

/// Poll the unreaped leader until it exits, keeping its PID and process group pinned.
async fn await_unreaped_leader_exit(pid: i32) {
    while !leader_exited(pid) {
        tokio::time::sleep(GROUP_POLL).await;
    }
}

/// Observe a process group until it disappears without ever signalling it.
async fn await_group_gone_observed(pgid: Option<u32>) {
    while group_alive(pgid) {
        tokio::time::sleep(GROUP_POLL).await;
    }
}

/// Reap the already-exited leader and, if a racing descendant remains, keep observing the
/// group probe-only instead of signalling after the PGID stops being pinned.
async fn finish_reaped_leader(
    child: &mut tokio::process::Child,
    task_id: &TaskId,
    pgid: Option<u32>,
    exit_success: &mut Option<bool>,
) -> bool {
    match child.wait().await {
        Ok(status) => {
            *exit_success = Some(status.success());
            if group_alive(pgid) {
                tracing::warn!(
                    task = %task_id,
                    ?pgid,
                    "leader exited while its process group is still alive; observing probe-only"
                );
                await_group_gone_observed(pgid).await;
            }
            true
        }
        Err(error) => {
            tracing::warn!(
                %error,
                task = %task_id,
                "execution wait failed; handling stays unresolved"
            );
            false
        }
    }
}

/// Conclude an execution whose leader exited but remains unreaped. Same-group descendants
/// get a bounded natural grace; expired grace terminates the group while the zombie leader
/// still pins its PGID, and forced cleanup always reports an unsuccessful end.
async fn conclude_leader_exit(
    child: &mut tokio::process::Child,
    task_id: &TaskId,
    pgid: Option<u32>,
    cancel_rx: &mut oneshot::Receiver<()>,
    confirmed_tx: &mut Option<oneshot::Sender<bool>>,
    exit_success: &mut Option<bool>,
) -> bool {
    if group_has_other_members(pgid) != Some(true) {
        // No observable surviving descendant, or membership cannot be inspected reliably:
        // reap and probe only, never signal after the PGID stops being pinned.
        let ended = finish_reaped_leader(child, task_id, pgid, exit_success).await;
        if ended && cancel_rx.try_recv().is_ok() {
            if let Some(sender) = confirmed_tx.take() {
                let _ = sender.send(true);
            }
        }
        return ended;
    }
    tracing::warn!(
        task = %task_id,
        ?pgid,
        "leader exited while its process group is still alive; \
         waiting a bounded grace before terminating the remaining group"
    );
    let deadline = tokio::time::Instant::now() + ORPHAN_GRACE;
    let mut terminate_now = false;
    loop {
        if group_has_other_members(pgid) == Some(false) {
            break;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            terminate_now = true;
            break;
        }
        let poll = tokio::time::sleep(GROUP_POLL.min(deadline.saturating_duration_since(now)));
        tokio::select! {
            _ = &mut *cancel_rx => {
                terminate_now = true;
                break;
            }
            () = poll => {}
        }
    }
    if !terminate_now {
        let ended = finish_reaped_leader(child, task_id, pgid, exit_success).await;
        if ended && cancel_rx.try_recv().is_ok() {
            if let Some(sender) = confirmed_tx.take() {
                let _ = sender.send(true);
            }
        }
        return ended;
    }
    tracing::warn!(
        task = %task_id,
        ?pgid,
        "orphaned process group survived its grace; terminating the pinned group"
    );
    let termination = terminate_pinned_group(child, pgid, CANCEL_GRACE).await;
    if let Some(sender) = confirmed_tx.take() {
        let _ = sender.send(termination.confirmed());
    }
    // Forced cleanup of surviving descendants is abnormal even when the leader exited 0.
    *exit_success = Some(false);
    if termination.group_clear {
        true
    } else if termination.leader_exited {
        tracing::warn!(
            task = %task_id,
            ?pgid,
            "forced orphan cleanup could not confirm the group gone; observing probe-only"
        );
        await_group_gone_observed(pgid).await;
        true
    } else {
        false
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

/// Open an append-only capture file for the Harness's own stdout or stderr.
///
/// The file is created `0600`, never follows a final symlink, and an existing file must
/// already be an owner-only regular file: Myrlet fails closed instead of widening it.
fn open_append(path: &std::path::Path) -> std::io::Result<File> {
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

/// Sleep for `timeout`, or never when the Task set no execution timeout.
async fn sleep_for(timeout: Option<Duration>) {
    match timeout {
        Some(duration) => tokio::time::sleep(duration).await,
        None => std::future::pending().await,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    use protocol::TaskId;

    use super::{deliver_startup_prompt, open_append};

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
}
