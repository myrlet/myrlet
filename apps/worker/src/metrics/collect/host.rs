//! Host clock conversion, rate arithmetic, and disk capacity probes.

use std::path::Path;

use super::read_text;

/// `(current - previous) * scale / intervalMs`, rejecting a counter reset.
pub(super) fn delta_rate(
    current: Option<u64>,
    previous: Option<u64>,
    scale: f64,
    interval_ms: u64,
) -> Option<f64> {
    let (current, previous) = (current?, previous?);
    if current < previous {
        return None;
    }
    Some((current - previous) as f64 * scale / interval_ms as f64)
}

pub(super) fn read_proc_stat_busy_ns(root: &Path) -> Option<u64> {
    let raw = read_text(root, "proc/stat")?;
    let line = raw.lines().find(|line| line.starts_with("cpu "))?;
    let ticks: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    if ticks.len() < 4 {
        return None;
    }
    let total: u64 = ticks.iter().sum();
    let idle = ticks.get(3).copied().unwrap_or(0) + ticks.get(4).copied().unwrap_or(0);
    let busy = total.saturating_sub(idle);
    ticks_to_ns(busy)
}

pub(super) fn ticks_to_ns(ticks: u64) -> Option<u64> {
    let hz = clock_ticks_per_second()?;
    // Widen before multiplying: a long-lived host can accumulate enough ticks that
    // `ticks * 1e9` overflows `u64` even though the nanosecond result still fits.
    let nanos = u128::from(ticks).checked_mul(1_000_000_000)? / u128::from(hz);
    u64::try_from(nanos).ok()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn clock_ticks_per_second() -> Option<u64> {
    // SAFETY: sysconf with _SC_CLK_TCK has no pointer arguments or preconditions.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    (ticks > 0).then_some(ticks as u64)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn clock_ticks_per_second() -> Option<u64> {
    None
}

#[cfg(target_os = "macos")]
pub(super) fn disk_capacity(path: &Path) -> (Option<u64>, Option<u64>) {
    crate::metrics::macos::disk_capacity(path)
}

#[cfg(target_os = "linux")]
pub(super) fn disk_capacity(path: &Path) -> (Option<u64>, Option<u64>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return (None, None);
    };
    // SAFETY: `statvfs` initializes the provided structure on success; the pointer is valid
    // for the duration of the call and the path is a NUL-terminated C string.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: both arguments are valid as described above.
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return (None, None);
    }
    let block_size = stat.f_frsize as u64;
    (
        (stat.f_blocks as u64).checked_mul(block_size),
        (stat.f_bavail as u64).checked_mul(block_size),
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn disk_capacity(_path: &Path) -> (Option<u64>, Option<u64>) {
    (None, None)
}
