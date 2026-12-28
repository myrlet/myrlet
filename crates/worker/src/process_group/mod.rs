//! Unix process-group ownership: every spawned Harness runs in its own group so one
//! cancel signals the whole tree.
//!
//! Signalling is scoped to the original execution. While the leader is unreaped its PID
//! (and therefore its process-group ID) stays allocated, so `kill(-pgid, ..)` cannot reach
//! an unrelated group. Every real signal below is sent before the leader is reaped; after
//! reaping, this module only probes emptiness (`signal 0`).
//!
//! The module is split by responsibility: this file owns termination orchestration, [`members`]
//! inspects group membership on Linux and macOS, [`platform`] owns the low-level Unix probes,
//! bounded waits and signals, and [`identity`] proves or disproves a recorded execution.

use std::time::Duration;

use tokio::process::{Child, Command};

mod identity;
mod members;
mod platform;

pub use identity::{probe_identity, Probe, ProcessIdentity};
pub use members::group_has_other_members;
pub use platform::{group_alive, leader_exited};

use platform::{
    await_group_gone, await_leader_exit, group_exists, reap_leader, signal_group,
    wait_other_members_gone,
};

/// Wait for the leader to exit after `SIGTERM`.
pub const CANCEL_GRACE: Duration = Duration::from_secs(5);
/// Wait for the leader to exit after the escalation to `SIGKILL`. A killed process exits
/// immediately, so this only has to absorb scheduling latency.
pub const KILL_GRACE: Duration = Duration::from_secs(2);
/// Probe-only settle after the escalation to `SIGKILL`, so descendants can be reaped by
/// their new parent before emptiness is judged.
pub const GROUP_SETTLE: Duration = Duration::from_secs(2);
/// Reap the already-exited leader; this needs latency headroom, not a full grace period.
pub const REAP_GRACE: Duration = Duration::from_secs(1);

/// Worst case for one full termination: the TERM wait, the KILL wait, the reap, and the
/// group settle.
pub const TERMINATION_BOUND: Duration = CANCEL_GRACE
    .saturating_add(KILL_GRACE)
    .saturating_add(REAP_GRACE)
    .saturating_add(GROUP_SETTLE);

/// How long `cancel` waits for the exit confirmation it requested. It must exceed
/// [`TERMINATION_BOUND`], otherwise cleanup still inside its own budget would be reported
/// as `Uncertain` even though it went on to succeed.
pub const CANCEL_ACK_BOUND: Duration = Duration::from_secs(12);

const _: () = assert!(CANCEL_ACK_BOUND.as_secs() > TERMINATION_BOUND.as_secs());

/// What one termination attempt actually observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Termination {
    /// The spawned leader was observed to exit and was reaped.
    pub leader_exited: bool,
    /// No process remains in the original process group.
    pub group_clear: bool,
}

impl Termination {
    /// A cancel may only be reported as confirmed when the whole group is gone.
    pub fn confirmed(self) -> bool {
        self.leader_exited && self.group_clear
    }
}

/// Start each child in a fresh process group without changing the operator's umask.
pub fn configure_process_group(command: &mut Command) {
    command.process_group(0);
}

/// Terminate one execution's process group and report exactly what was observed.
///
/// Unix: `SIGTERM` the whole group, wait for the leader to exit, then `SIGKILL` the whole
/// group so a same-group descendant that ignored `SIGTERM` cannot survive. Confirmation
/// requires the leader to be reaped **and** the group to be empty.
pub async fn terminate_process_group(
    child: &mut Child,
    pgid: Option<u32>,
    grace: Duration,
) -> Termination {
    // Captured while this child was unreaped in `spawn`, so this is the group ID of
    // exactly this execution. Without a known PGID we must not signal a group.
    let Some(pid) = pgid
        .and_then(|id| i32::try_from(id).ok())
        .filter(|id| *id > 0)
    else {
        let leader_exited = reap_leader(child, grace).await;
        return Termination {
            leader_exited,
            group_clear: false,
        };
    };
    signal_group(pid, libc::SIGTERM);
    let mut exited = await_leader_exit(pid, grace).await;
    if !exited {
        // Still unreaped, so the PGID is pinned to this execution.
        signal_group(pid, libc::SIGKILL);
        exited = await_leader_exit(pid, KILL_GRACE).await;
    }
    if !exited {
        // The leader survived both signals (for example an uninterruptible task).
        // It is never reaped here, so it stays honestly unresolved; no wait is spawned.
        return Termination {
            leader_exited: false,
            group_clear: false,
        };
    }
    // The leader is a zombie and still pins the PGID; this kills descendants that
    // ignored `SIGTERM` without any risk of reaching a different process group.
    signal_group(pid, libc::SIGKILL);
    let leader_exited = reap_leader(child, REAP_GRACE).await;
    let group_clear = leader_exited && await_group_gone(pid, GROUP_SETTLE).await;
    Termination {
        leader_exited,
        group_clear,
    }
}

/// Terminate an orphaned group while its exited leader is still unreaped, then reap the
/// leader and report whether the whole original group is gone.
///
/// Every real signal is sent before the leader is reaped, so its PID (and therefore the
/// process-group ID) stays allocated and cannot be reused by an unrelated group. The
/// caller must have observed the leader exit without reaping it.
pub async fn terminate_pinned_group(
    child: &mut Child,
    pgid: Option<u32>,
    grace: Duration,
    deadline: Option<tokio::time::Instant>,
) -> Termination {
    let Some(pid) = pgid
        .and_then(|id| i32::try_from(id).ok())
        .filter(|id| *id > 0)
    else {
        let leader_exited = reap_leader(child, grace).await;
        return Termination {
            leader_exited,
            group_clear: false,
        };
    };
    signal_group(pid, libc::SIGTERM);
    let grace = deadline.map_or(grace, |deadline| {
        let now = tokio::time::Instant::now();
        let remaining = if deadline > now {
            deadline - now
        } else {
            Duration::ZERO
        };
        grace.min(remaining)
    });
    let cleared = wait_other_members_gone(pid, grace).await;
    if !cleared {
        // The unreaped zombie leader still pins the PGID here, so escalation cannot reach
        // a recycled group.
        signal_group(pid, libc::SIGKILL);
        let _ = wait_other_members_gone(pid, KILL_GRACE.saturating_add(GROUP_SETTLE)).await;
    }
    let leader_exited = reap_leader(child, REAP_GRACE).await;
    let group_clear = leader_exited && await_group_gone(pid, GROUP_SETTLE).await;
    Termination {
        leader_exited,
        group_clear,
    }
}

/// Terminate a process group this process did not spawn: `SIGTERM`, a bounded wait, then
/// `SIGKILL`, and report whether the group disappeared within [`TERMINATION_BOUND`].
///
/// The caller must have proven identity with [`probe_identity`] first. There is still a PID
/// window between that probe and the signal: without `pidfd`, the leader can exit and the
/// group ID be reused before `kill` runs. This is therefore best-effort against PID reuse;
/// confirmation observes that the group disappeared, not that every signal reached the
/// original process.
#[cfg(unix)]
pub async fn terminate_foreign_group(identity: &ProcessIdentity) -> bool {
    signal_group(identity.pgid, libc::SIGTERM);
    if await_group_gone(identity.pgid, CANCEL_GRACE).await {
        return true;
    }
    signal_group(identity.pgid, libc::SIGKILL);
    await_group_gone(identity.pgid, KILL_GRACE.saturating_add(GROUP_SETTLE)).await
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};

    use super::members::{classify_member_scan, MemberScan};
    use super::platform::wait_confirmed;
    use super::*;

    #[tokio::test]
    async fn unconfirmed_wait_is_not_reported_as_exit() {
        assert!(!wait_confirmed(async { Err(Error::from(ErrorKind::Other)) }, CANCEL_GRACE).await);
        assert!(!wait_confirmed(std::future::pending(), Duration::from_millis(1)).await);
    }

    #[test]
    fn missing_group_identity_is_unknown_membership() {
        assert_eq!(group_has_other_members(None), None);
        assert_eq!(group_has_other_members(Some(0)), None);
    }

    #[test]
    fn macos_member_scan_interprets_errors_empty_and_saturation() {
        let pgid = 42;
        assert_eq!(
            classify_member_scan(-1, 64, 0, &vec![0; 64], pgid),
            MemberScan::Failed
        );
        assert_eq!(
            classify_member_scan(0, 64, libc::EINVAL, &vec![0; 64], pgid),
            MemberScan::Failed
        );
        assert_eq!(
            classify_member_scan(0, 64, 0, &vec![0; 64], pgid),
            MemberScan::Complete(false)
        );

        let mut pids = vec![0; 64];
        pids[0] = pgid;
        assert_eq!(
            classify_member_scan(1, 64, 0, &pids, pgid),
            MemberScan::Complete(false)
        );
        pids[1] = 99;
        assert_eq!(
            classify_member_scan(2, 64, 0, &pids, pgid),
            MemberScan::Complete(true)
        );

        let mut full = vec![0; 64];
        full[0] = pgid;
        assert_eq!(
            classify_member_scan(64, 64, 0, &full, pgid),
            MemberScan::Full
        );
        full[63] = 99;
        assert_eq!(
            classify_member_scan(64, 64, 0, &full, pgid),
            MemberScan::Complete(true)
        );
        assert_eq!(
            classify_member_scan(128, 64, 0, &full, pgid),
            MemberScan::Complete(true),
            "a visible non-leader proves membership even when the count exceeds the buffer"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn macos_proc_listpgrppids_detects_and_terminates_an_orphan_descendant() {
        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .args(["-c", "sleep 5 & exit 0"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        configure_process_group(&mut command);
        let mut leader = command.spawn().expect("spawn group leader");
        let pgid = leader.id().expect("leader pid");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !leader_exited(pgid as i32) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "leader exited without being reaped"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert_eq!(
            group_has_other_members(Some(pgid)),
            Some(true),
            "proc_listpgrppids must return the actual PID count and detect the descendant"
        );
        let termination = terminate_pinned_group(&mut leader, Some(pgid), CANCEL_GRACE, None).await;
        assert!(
            termination.confirmed(),
            "the detected descendant is terminated and the pinned group is confirmed gone"
        );
        assert!(!group_alive(Some(pgid)));
    }
}
