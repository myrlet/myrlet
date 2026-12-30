//! Shared child-process lifecycle for the Process and Harness Adapters: spawn in a private
//! process group, capture stdout/stderr into files (never pipes), await exit in a
//! lightweight Tokio task, and signal on cancel. No stdout parsing happens here: Activity
//! is read back from `events.jsonl` by the runtime's activity tailer, and a native Harness
//! driver follows the same file for protocol records.

use std::collections::HashMap;
use std::fs::File;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use protocol::{CancelState, ExecutionRef, TaskId};
use tokio::process::{Child, Command};
use tokio::sync::mpsc::Sender;
use tokio::sync::{oneshot, watch};

use super::{AdapterError, HandlingEnded, ShimInfo, SpawnSpec, StdinMode};
use crate::process_group::{
    probe_identity, terminate_foreign_group, Probe, ProcessIdentity, CANCEL_ACK_BOUND,
};
use crate::shim::{ControlInput, ShimProgram};

mod adopted;
mod direct;
mod shim;

pub(super) use adopted::wait_for_adopted_group;

/// How often a leader-exited group is re-checked for surviving descendants.
const GROUP_POLL: Duration = Duration::from_millis(25);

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
    /// The child wait resolved and may still be an error; `group_settled` records
    /// whether the whole original process group was observed gone.
    Exited {
        status: std::io::Result<std::process::ExitStatus>,
        group_settled: bool,
    },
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
    /// The group could not be shown gone; the watcher reports `group_gone = false` so the
    /// Slot probe resumes ownership.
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

    /// Spawn the command in `spec` and report the watcher outcome through `on_exit`.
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
        match (spec.stdin, &self.shim_program) {
            (StdinMode::Control, Some(program)) => {
                self.spawn_shim(executor, task_id, spec, on_exit, program, deadline)
                    .await
            }
            _ => self.spawn_direct(executor, task_id, spec, on_exit, deadline),
        }
    }

    fn active_handles(&self) -> MutexGuard<'_, HashMap<ExecutionRef, CancelHandle>> {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn register(
        &self,
        execution_ref: &ExecutionRef,
    ) -> (oneshot::Receiver<()>, oneshot::Sender<bool>) {
        let (request, cancel_rx) = oneshot::channel();
        let (confirmed_tx, confirmed) = oneshot::channel();
        self.active_handles()
            .insert(execution_ref.clone(), CancelHandle { request, confirmed });
        (cancel_rx, confirmed_tx)
    }

    /// Never report a Finish for an unresolved group. Remove the cancel handle before
    /// publishing the final phase, then hand ownership back to the Slot probe.
    async fn finish(
        &self,
        phase: watch::Sender<ExecutionPhase>,
        on_exit: Sender<HandlingEnded>,
        event: HandlingEnded,
    ) {
        self.active_handles().remove(&event.execution_ref);
        phase.send_replace(if event.group_gone {
            ExecutionPhase::Ended
        } else {
            ExecutionPhase::Unresolved
        });
        if on_exit.send(event).await.is_err() {
            tracing::warn!("watcher outcome channel closed; outcome was not delivered");
        }
    }

    /// Cancel one execution: `Confirmed` only when the whole original process group was
    /// observed to disappear, else `Uncertain`, because a missing handle or a merely
    /// delivered signal proves nothing about side effects.
    ///
    /// A reference that is not in this process's map belongs to an execution started
    /// before a restart. Its encoded identity is probed first; only a proven live group is
    /// signalled, and only its observed disappearance is confirmed.
    pub async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        let handle = self.active_handles().remove(execution_ref);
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

/// Cancel an execution this process did not spawn, proving identity before any signal.
async fn cancel_foreign_execution(execution_ref: &ExecutionRef) -> CancelState {
    let Some(identity) = ProcessIdentity::parse(execution_ref.as_str()) else {
        return CancelState::Uncertain;
    };
    match probe_identity(&identity) {
        Probe::Gone => CancelState::Confirmed,
        // Only a proven live group is signalled, and only its observed disappearance
        // confirms the cancel.
        Probe::Alive
            if terminate_foreign_group(&identity).await
                && probe_identity(&identity) == Probe::Gone =>
        {
            CancelState::Confirmed
        }
        _ => CancelState::Uncertain,
    }
}

/// Direct children and shims inherit the same Worker credentials and Hub settings.
fn spawn_child(mut command: Command, spec: &SpawnSpec<'_>) -> std::io::Result<Child> {
    command.env_remove("MYRLET_ADMIN_TOKEN");
    command.env("MYRLET_CREDENTIAL_MODE", "worker");
    if let Some(hub_url) = spec.hub_url {
        command.env("MYRLET_HUB_URL", hub_url);
        command.env_remove("MYRLET_HUB_CA_FILE");
        if let Some(path) = spec.hub_ca_file {
            command.env("MYRLET_HUB_CA_FILE", std::path::absolute(path)?);
        }
    }
    command.kill_on_drop(false).spawn()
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
pub(crate) async fn sleep_until(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

#[cfg(all(test, unix))]
mod tests;
