//! Unix probes, bounded waits, and group signals used by termination.
//!
//! Nothing here signals a group after its leader has been reaped: callers pass a pinned
//! process-group ID while the leader is still an unreaped child (running or zombie).

use std::future::Future;
use std::time::Duration;

use tokio::process::Child;

use super::members::other_members;

/// How often the leader and the group are re-checked while terminating.
#[cfg(unix)]
const QUIESCE_POLL: Duration = Duration::from_millis(25);

/// A bounded wait confirms exit only when the child was actually reaped. A wait error is
/// not evidence that the process ended.
pub(super) async fn wait_confirmed(
    wait: impl Future<Output = std::io::Result<std::process::ExitStatus>>,
    budget: Duration,
) -> bool {
    matches!(tokio::time::timeout(budget, wait).await, Ok(Ok(_)))
}

/// Whether the direct child `pid` has exited, without reaping it. Keeping the exited child
/// unreaped pins its PID and therefore its process-group ID for safe group signals.
#[cfg(unix)]
pub fn leader_exited(pid: i32) -> bool {
    // SAFETY: `waitid` only writes into the provided `siginfo_t`, which is zero-initialized
    // for this call and lives for its duration.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let result = libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        );
        // `P_PID` targets exactly this child; a non-zero `si_signo` reports its state
        // change. Zero means "still running or not yet reported".
        result == 0 && info.si_signo != 0
    }
}

/// Whether any process still belongs to the process group led by `pgid`.
///
/// Used after a leader exit to tell "the whole original group is gone" from "descendants in
/// the original group are still alive". Once the leader is reaped the PGID can, in
/// principle, be recycled by an unrelated group; a false "alive" then only retains the Slot
/// longer, while a false "gone" cannot happen while any original descendant still holds the
/// group ID. This probe never signals.
pub fn group_alive(pgid: Option<u32>) -> bool {
    pgid.and_then(|id| i32::try_from(id).ok())
        .is_some_and(|id| id > 0 && group_exists(id))
}

/// Whether any process still belongs to the process group led by `pgid`.
#[cfg(unix)]
pub(super) fn group_exists(pgid: i32) -> bool {
    if pgid <= 0 {
        return false;
    }
    // SAFETY: `kill` takes two integers and has no memory-safety preconditions; signal 0
    // only probes for existence.
    let result = unsafe { libc::kill(-pgid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Signal the whole process group led by `pgid`; nothing to do once the group is gone.
#[cfg(unix)]
pub(super) fn signal_group(pgid: i32, signal: libc::c_int) {
    if pgid <= 0 {
        return;
    }
    // SAFETY: a negative pid targets the process group this child leads (`setpgid(0, 0)`);
    // `kill` takes two integers and has no memory-safety preconditions.
    unsafe {
        libc::kill(-pgid, signal);
    }
}

/// Poll `leader_exited` until it reports an exit or `budget` elapses.
#[cfg(unix)]
pub(super) async fn await_leader_exit(pid: i32, budget: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        if leader_exited(pid) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(QUIESCE_POLL).await;
    }
}

/// Wait for the group to disappear, bounded by `budget`. Never signals the group, so a
/// reaped PGID being reused cannot hurt an unrelated process.
#[cfg(unix)]
pub(super) async fn await_group_gone(pgid: i32, budget: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        if !group_exists(pgid) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(QUIESCE_POLL).await;
    }
}

/// Reap the leader within `budget`; an `Err` from `wait` is not proof of exit.
#[cfg(unix)]
pub(super) async fn reap_leader(child: &mut Child, budget: Duration) -> bool {
    wait_confirmed(child.wait(), budget).await
}

pub(super) async fn wait_other_members_gone(pgid: i32, budget: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        if matches!(other_members(pgid), Some(false)) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(QUIESCE_POLL).await;
    }
}
