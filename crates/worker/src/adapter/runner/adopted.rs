//! Observe a shim inherited across Worker restart without owning the shim child.

use std::time::Duration;

use protocol::{CancelState, ExecutionRef, TaskId};
use tokio::sync::{mpsc::Sender, watch};

use super::{
    cancel_foreign_execution, sleep_until, ExecutionPhase, HandlingEnded, ProcessRunner, GROUP_POLL,
};
use crate::process_group::{
    probe_identity, Probe, ProcessIdentity, CANCEL_ACK_BOUND, CANCEL_GRACE,
};
use crate::shim::ShimClient;

impl ProcessRunner {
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
        let (mut cancel_rx, confirmed_tx) = self.register(&execution_ref);
        let runner = self.clone();
        let watched = execution_ref;
        let watched_task = task_id;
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
                    let confirmed =
                        cancel_adopted_shim(&client, &watched, identity.as_ref(), CANCEL_GRACE)
                            .await;
                    if let Some(sender) = confirmed_tx.take() {
                        let _ = sender.send(confirmed);
                    }
                    if matches!(end, AdoptedEnd::TimedOut) && !confirmed {
                        tracing::warn!(
                            task = %watched_task,
                            "timed-out recovered execution could not be confirmed stopped"
                        );
                    }
                    confirmed
                }
            };
            runner
                .finish(
                    phase_tx,
                    ended,
                    on_exit,
                    HandlingEnded {
                        reason,
                        exit_success,
                        task_id: watched_task,
                        execution_ref: watched,
                    },
                )
                .await;
        });
        phase
    }
}

pub(super) enum AdoptedEnd {
    Natural { exit_code: Option<i32> },
    CancelRequested,
    TimedOut,
}

/// Poll a recovered shim until the shim reports its Harness exited or the recorded process
/// group is proven gone. An unreachable shim with a still-live or unprovable group is never a
/// natural exit.
pub(super) async fn wait_adopted_shim(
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

/// Terminate a recovered execution through `shim.sock`; a successful socket reply alone never
/// confirms termination. The recorded group must be observed gone, and when it remains alive
/// after the shim grace the proven foreign-group cancel is attempted as the fallback.
pub(super) async fn cancel_adopted_shim(
    client: &ShimClient,
    execution_ref: &ExecutionRef,
    identity: Option<&ProcessIdentity>,
    grace: Duration,
) -> bool {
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
    confirmed
}
