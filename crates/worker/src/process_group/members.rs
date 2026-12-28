//! Process-group membership inspection for an exited, still-unreaped leader.
//!
//! Each target keeps its native mechanism: `/proc/<pid>/stat` on Linux and
//! `proc_listpgrppids` on macOS. Unsupported platforms report membership as unproven so
//! callers fall back to probe-only observation instead of signalling blindly.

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
pub(super) fn other_members(pgid: i32) -> Option<bool> {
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
pub(super) fn other_members(pgid: i32) -> Option<bool> {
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
pub(super) enum MemberScan {
    Complete(bool),
    Full,
    Failed,
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn classify_member_scan(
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
pub(super) fn other_members(_pgid: i32) -> Option<bool> {
    None
}
