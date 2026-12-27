//! Pinned-leader orphan cleanup and probe-only convergence after reaping.

use std::time::Duration;

use protocol::TaskId;
use tokio::sync::oneshot;

use super::GROUP_POLL;
use crate::process_group::{
    group_alive, group_has_other_members, terminate_pinned_group, CANCEL_GRACE,
};

/// Bounded grace for an orphaned process group to exit on its own after its leader exited.
/// Expiry terminates the remaining group so a surviving descendant cannot retain the Slot
/// indefinitely.
const ORPHAN_GRACE: Duration = Duration::from_secs(2);

/// Execution state for a leader that exited but remains unreaped. Every real signal stays
/// pin-safe while the zombie leader is held; after reaping, observation is probe-only.
pub(super) struct LeaderExit<'a> {
    pub(super) child: &'a mut tokio::process::Child,
    pub(super) task_id: &'a TaskId,
    pub(super) pgid: Option<u32>,
    pub(super) cancel_rx: &'a mut oneshot::Receiver<()>,
    pub(super) cancel_open: bool,
    pub(super) confirmed_tx: &'a mut Option<oneshot::Sender<bool>>,
    pub(super) deadline: Option<tokio::time::Instant>,
    pub(super) reason: &'a mut protocol::RoundEndReason,
    pub(super) exit_success: &'a mut Option<bool>,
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

    pub(super) async fn conclude(mut self) -> bool {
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

#[cfg(all(test, unix))]
mod tests {
    use super::{Duration, LeaderExit, TaskId};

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
}
