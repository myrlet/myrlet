//! Unix process-group ownership: every spawned Harness runs in its own group so one
//! cancel signals the whole tree, plus a portable child-level fallback elsewhere.
//!
//! Signalling is scoped to the original execution. While the leader is unreaped its PID
//! (and therefore its process-group ID) stays allocated, so `kill(-pgid, ..)` cannot reach
//! an unrelated group. Every real signal below is sent before the leader is reaped; after
//! reaping, this module only probes emptiness (`signal 0`).

use std::future::Future;
use std::time::Duration;

use tokio::process::{Child, Command};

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

/// Durable identity of one execution's process group: the machine boot it was started in,
/// the process-group ID, and the group leader's start time. It is encoded into an
/// `ExecutionRef` as `pg:<boot>:<pgid>:<start>` so a restarted Worker can prove or
/// disprove that a recorded group is still the one it started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    /// Platform boot identity (`/proc/sys/kernel/random/boot_id` or `kern.bootsessionuuid`).
    pub boot_id: String,
    /// Group leader PID, captured while the spawned child was still unreaped.
    pub pgid: i32,
    /// Opaque platform start time of the leader.
    pub leader_start: String,
}

impl ProcessIdentity {
    /// Capture the identity of the freshly spawned group led by `pgid`. Must run before
    /// the leader is reaped, so the PID (and the group ID) cannot have been reused.
    pub fn capture(pgid: u32) -> Option<Self> {
        let pgid = i32::try_from(pgid).ok().filter(|id| *id > 0)?;
        Some(Self {
            boot_id: boot_id()?,
            pgid,
            leader_start: leader_start(pgid)?,
        })
    }

    /// The opaque `ExecutionRef` text for this identity.
    pub fn encode(&self) -> String {
        format!("pg:{}:{}:{}", self.boot_id, self.pgid, self.leader_start)
    }

    /// Parse a reference this module encoded; anything else is not provable identity.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.strip_prefix("pg:")?.splitn(3, ':');
        let boot_id = parts.next()?;
        let pgid = parts.next()?.parse().ok()?;
        let leader_start = parts.next()?;
        if boot_id.is_empty() || leader_start.is_empty() || pgid <= 0 {
            return None;
        }
        Some(Self {
            boot_id: boot_id.to_owned(),
            pgid,
            leader_start: leader_start.to_owned(),
        })
    }
}

/// What a restarted Worker could prove about one recorded execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// The boot differs or the process group no longer exists: nothing is running.
    Gone,
    /// The group leader is alive and its start time matches the recorded identity.
    Alive,
    /// Identity cannot be proven; the group must never be signalled.
    Unprovable,
}

/// Prove or disprove that `identity` still names a live execution. Never signals.
pub fn probe_identity(identity: &ProcessIdentity) -> Probe {
    #[cfg(unix)]
    {
        let Some(current) = boot_id() else {
            return Probe::Unprovable;
        };
        if current != identity.boot_id {
            return Probe::Gone;
        }
        if !group_exists(identity.pgid) {
            return Probe::Gone;
        }
        if leader_matches(identity) {
            Probe::Alive
        } else {
            Probe::Unprovable
        }
    }
    #[cfg(not(unix))]
    {
        let _ = identity;
        // No portable process-group or boot identity exists here, so nothing is provable.
        Probe::Unprovable
    }
}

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

/// Start each child in a fresh process group so descendants share one cancel target.
pub fn configure_process_group(command: &mut Command) {
    #[cfg(unix)]
    {
        // SAFETY: `pre_exec` runs this closure in the forked child between `fork` and
        // `exec`. The closure only calls the async-signal-safe `setpgid` syscall, allocates
        // nothing, and touches no shared state, so it cannot deadlock or corrupt the child.
        unsafe {
            command.pre_exec(setpgid_self);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = command;
    }
}

/// `setpgid(0, 0)` in the forked child: become the leader of a new process group.
#[cfg(unix)]
fn setpgid_self() -> std::io::Result<()> {
    // SAFETY: `setpgid` takes two integers and has no memory-safety preconditions.
    if unsafe { libc::setpgid(0, 0) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Terminate one execution's process group and report exactly what was observed.
///
/// Unix: `SIGTERM` the whole group, wait for the leader to exit, then `SIGKILL` the whole
/// group so a same-group descendant that ignored `SIGTERM` cannot survive. Confirmation
/// requires the leader to be reaped **and** the group to be empty.
///
/// Other platforms: best-effort `kill()` of the child and wait for it.
pub async fn terminate_process_group(
    child: &mut Child,
    pgid: Option<u32>,
    grace: Duration,
) -> Termination {
    #[cfg(unix)]
    {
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
    #[cfg(not(unix))]
    {
        let _ = pgid;
        let _ = child.start_kill();
        let leader_exited = wait_confirmed(child.wait(), grace).await;
        Termination {
            leader_exited,
            group_clear: leader_exited,
        }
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

/// Whether the direct child `pid` has exited, without reaping it.
#[cfg(unix)]
fn leader_exited(pid: i32) -> bool {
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

/// Terminate a process group this process did not spawn: `SIGTERM`, a bounded wait, then
/// `SIGKILL`, and report whether the group disappeared within [`TERMINATION_BOUND`].
///
/// The caller must have proven identity with [`probe_identity`] first. Termination is
/// observed through the platform process table, so no signal is ever sent to a group that
/// might have been replaced by an unrelated process.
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

/// Whether the leader recorded in `identity` is still the same process: alive under the
/// same PID and started at the recorded time.
#[cfg(unix)]
fn leader_matches(identity: &ProcessIdentity) -> bool {
    leader_start(identity.pgid).is_some_and(|start| start == identity.leader_start)
}

/// Identity of the current boot.
#[cfg(target_os = "linux")]
fn boot_id() -> Option<String> {
    let text = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(target_os = "macos")]
fn boot_id() -> Option<String> {
    let name = c"kern.bootsessionuuid";
    let mut buffer = [0 as libc::c_char; 64];
    let mut len = buffer.len();
    // SAFETY: `sysctlbyname` writes at most `len` bytes into `buffer`, and both pointers are
    // valid for the duration of the call. `name` is NUL-terminated.
    let result = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return None;
    }
    let bytes: Vec<u8> = buffer[..len.min(buffer.len())]
        .iter()
        .map(|byte| *byte as u8)
        .take_while(|byte| *byte != 0)
        .collect();
    let text = String::from_utf8(bytes).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn boot_id() -> Option<String> {
    None
}

/// Opaque start time of the process with `pid`.
#[cfg(target_os = "linux")]
fn leader_start(pid: i32) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name is parenthesized and may itself contain spaces; fields resume
    // after the final `)`, where field 3 (`state`) is the first entry.
    let rest = text.rsplit_once(')')?.1;
    // Field 22 (`starttime`) is the 20th entry of the remainder.
    rest.split_whitespace().nth(19).map(str::to_owned)
}

#[cfg(target_os = "macos")]
fn leader_start(pid: i32) -> Option<String> {
    // SAFETY: `proc_pidinfo` fills at most `size` bytes of the zero-initialized
    // `proc_bsdinfo` and needs no further preconditions; the pointer is valid for the call.
    let info = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let written = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        );
        (written == size).then_some(info)
    }?;
    Some(format!(
        "{}.{:06}",
        info.pbi_start_tvsec, info.pbi_start_tvusec
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn leader_start(_pid: i32) -> Option<String> {
    None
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
}
