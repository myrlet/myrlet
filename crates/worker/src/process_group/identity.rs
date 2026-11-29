//! Durable process identity: the boot, process-group ID, and leader start time that let a
//! restarted Worker prove or disprove that a recorded execution is still the one it
//! started, without ever signalling a group it cannot prove.

use super::group_exists;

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
