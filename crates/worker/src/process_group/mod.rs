//! Unix process-group ownership: every spawned Harness runs in its own group so one
//! cancel signals the whole tree.
//!
//! Signalling is scoped to the original execution. While the leader is unreaped its PID
//! (and therefore its process-group ID) stays allocated, so `kill(-pgid, ..)` cannot reach
//! an unrelated group. Every real signal below is sent before the leader is reaped; after
//! reaping, this module only probes emptiness (`signal 0`).

use std::future::Future;
use std::time::Duration;

use tokio::process::{Child, Command};

mod identity;

pub use identity::{probe_identity, Probe, ProcessIdentity};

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

/// How often the leader and the group are re-checked while terminating.
#[cfg(unix)]
const QUIESCE_POLL: Duration = Duration::from_millis(25);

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

/// A bounded wait confirms exit only when the child was actually reaped. A wait error is
/// not evidence that the process ended.
async fn wait_confirmed(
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

/// Whether any process other than the unreaped zombie leader still belongs to `pgid`.
///
/// `kill(-pgid, 0)` cannot answer this because the zombie leader itself keeps the group
/// alive. Returns `None` when group membership cannot be inspected reliably; callers then
/// fall back to probe-only observation instead of signalling after reaping.
pub fn group_has_other_members(pgid: Option<u32>) -> Option<bool> {
    let pid = pgid
        .and_then(|id| i32::try_from(id).ok())
        .filter(|id| *id > 0)?;
    other_members(pid)
}

#[cfg(target_os = "linux")]
fn other_members(pgid: i32) -> Option<bool> {
    let entries = std::fs::read_dir("/proc").ok()?;
    let mut found = false;
    for entry in entries {
        // An iteration error makes the scan unreliable, not empty.
        let entry = entry.ok()?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i32>().ok())
        else {
            continue;
        };
        if pid == pgid {
            continue;
        }
        let stat = match std::fs::read_to_string(entry.path().join("stat")) {
            Ok(stat) => stat,
            // A process that vanished between listing and reading is not a member.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            // Any other read failure leaves group membership unproven.
            Err(_) => return None,
        };
        let (_, rest) = stat.rsplit_once(')')?;
        let mut fields = rest.split_whitespace();
        let state = fields.next()?;
        let _ppid = fields.next()?;
        let process_group = fields.next()?.parse::<i32>().ok()?;
        // A zombie member is already dead and cannot keep handling alive.
        if process_group == pgid && !matches!(state, "Z" | "X") {
            found = true;
            break;
        }
    }
    Some(found)
}

#[cfg(target_os = "macos")]
fn other_members(pgid: i32) -> Option<bool> {
    const INITIAL_CAPACITY: usize = 64;
    const MAX_CAPACITY: usize = 4096;

    let mut capacity = INITIAL_CAPACITY;
    loop {
        let bytes = capacity
            .checked_mul(std::mem::size_of::<libc::c_int>())
            .and_then(|bytes| libc::c_int::try_from(bytes).ok())?;
        let mut pids = vec![0 as libc::c_int; capacity];
        clear_errno();
        // SAFETY: `proc_listpgrppids` writes at most `bytes` bytes into `pids` and reads
        // none; `pids` is a valid writable allocation of exactly that byte length. The API
        // takes the buffer size in bytes and returns the number of PIDs written.
        let returned = unsafe { libc::proc_listpgrppids(pgid, pids.as_mut_ptr().cast(), bytes) };
        let errno = current_errno();
        match classify_member_scan(returned, capacity, errno, &pids, pgid) {
            MemberScan::Complete(has_members) => return Some(has_members),
            MemberScan::Failed => return None,
            MemberScan::Full => {
                // A full buffer may be truncated; grow within a fixed bound or report unproven.
                if capacity >= MAX_CAPACITY {
                    return None;
                }
                capacity = (capacity * 2).min(MAX_CAPACITY);
            }
        }
    }
}

#[cfg(target_os = "macos")]
fn clear_errno() {
    // SAFETY: `__error` returns this thread's errno storage.
    unsafe {
        *libc::__error() = 0;
    }
}

#[cfg(target_os = "macos")]
fn current_errno() -> i32 {
    // SAFETY: `__error` returns this thread's errno storage.
    unsafe { *libc::__error() }
}

/// Interpret one `proc_listpgrppids` call. `0` is ambiguous between an empty group and an
/// error that set `errno`, and a full buffer may have truncated members.
#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MemberScan {
    Complete(bool),
    Full,
    Failed,
}

#[cfg(any(target_os = "macos", test))]
fn classify_member_scan(
    returned: i32,
    capacity: usize,
    errno: i32,
    pids: &[i32],
    pgid: i32,
) -> MemberScan {
    if returned < 0 {
        return MemberScan::Failed;
    }
    if returned == 0 {
        return if errno == 0 {
            MemberScan::Complete(false)
        } else {
            MemberScan::Failed
        };
    }
    let count = returned as usize;
    let has_member = |limit: usize| {
        pids.iter()
            .take(limit.min(pids.len()))
            .any(|pid| *pid > 0 && *pid != pgid)
    };
    if count < capacity {
        MemberScan::Complete(has_member(count))
    } else if has_member(capacity) {
        MemberScan::Complete(true)
    } else {
        MemberScan::Full
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn other_members(_pgid: i32) -> Option<bool> {
    None
}

async fn wait_other_members_gone(pgid: i32, budget: Duration) -> bool {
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

/// Poll `leader_exited` until it reports an exit or `budget` elapses.
#[cfg(unix)]
async fn await_leader_exit(pid: i32, budget: Duration) -> bool {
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
async fn await_group_gone(pgid: i32, budget: Duration) -> bool {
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
async fn reap_leader(child: &mut Child, budget: Duration) -> bool {
    wait_confirmed(child.wait(), budget).await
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
fn group_exists(pgid: i32) -> bool {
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
fn signal_group(pgid: i32, signal: libc::c_int) {
    if pgid <= 0 {
        return;
    }
    // SAFETY: a negative pid targets the process group this child leads (`setpgid(0, 0)`);
    // `kill` takes two integers and has no memory-safety preconditions.
    unsafe {
        libc::kill(-pgid, signal);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};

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
