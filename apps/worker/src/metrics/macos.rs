//! macOS host sampling. macOS has neither cgroups nor `/proc`, so a Worker there is measured
//! at the host boundary through Mach host statistics, `sysctl`, and `statfs`.

use std::ffi::{CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;

// libc does not bind this Mach host call. It reports the kernel page size, which differs from
// the process page size `sysconf(_SC_PAGESIZE)` returns under Rosetta on Apple Silicon.
extern "C" {
    fn host_page_size(
        host: libc::host_t,
        out_page_size: *mut libc::vm_size_t,
    ) -> libc::kern_return_t;
}

/// The host port is looked up once: every `mach_host_self` call adds a send-right reference.
// libc defers Mach to the `mach2` crate; one host-port lookup does not justify a dependency.
#[allow(deprecated)]
fn host_port() -> libc::mach_port_t {
    static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
    // SAFETY: `mach_host_self` takes no arguments and has no preconditions.
    *HOST.get_or_init(|| unsafe { libc::mach_host_self() })
}

fn kernel_page_size() -> Option<u64> {
    let mut page_size: libc::vm_size_t = 0;
    // SAFETY: `host_port()` is a valid host port and `page_size` is writable for the call.
    let status = unsafe { host_page_size(host_port(), &mut page_size) };
    if status != libc::KERN_SUCCESS {
        return None;
    }
    u64::try_from(page_size).ok().filter(|size| *size > 0)
}

/// Whether a hypervisor is present for this macOS host.
///
/// `kern.hv_vmm_present` is 1 in a macOS guest VM (Tart, UTM, Virtualization.framework) and
/// 0 on bare metal; an unavailable or malformed value is unknown, not a VM claim.
pub(super) fn is_virtual_machine() -> bool {
    vmm_present(sysctl_i32(c"kern.hv_vmm_present"))
}

fn vmm_present(value: Option<i32>) -> bool {
    value == Some(1)
}

/// Cumulative busy (user, system, nice) CPU ticks summed across every core.
///
/// Each state is a 32-bit kernel counter, so a wrap reads as a counter reset for one interval.
pub(super) fn cpu_busy_ticks() -> Option<u64> {
    // SAFETY: the struct is a plain integer array, so all-zero bytes are a valid value.
    let mut info: libc::host_cpu_load_info = unsafe { std::mem::zeroed() };
    let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
    // SAFETY: `info` is a writable `host_cpu_load_info` and `count` is its size in `integer_t`
    // units, as `host_statistics` requires for `HOST_CPU_LOAD_INFO`.
    let status = unsafe {
        libc::host_statistics(
            host_port(),
            libc::HOST_CPU_LOAD_INFO,
            (&mut info as *mut libc::host_cpu_load_info).cast(),
            &mut count,
        )
    };
    if status != libc::KERN_SUCCESS {
        return None;
    }
    Some(
        [
            libc::CPU_STATE_USER,
            libc::CPU_STATE_SYSTEM,
            libc::CPU_STATE_NICE,
        ]
        .into_iter()
        .map(|state| u64::from(info.cpu_ticks[state as usize]))
        .sum(),
    )
}

/// Host memory as `(used, total)` bytes.
///
/// Used is what Activity Monitor calls Memory Used: app (anonymous, non-purgeable), wired, and
/// compressor pages. File-backed and purgeable pages are reclaimable, as Linux excludes them
/// through `MemAvailable`.
pub(super) fn memory() -> Option<(u64, u64)> {
    let total = sysctl_u64(c"hw.memsize")?;
    let page_size = kernel_page_size()?;
    // SAFETY: the struct holds only integers, so all-zero bytes are a valid value.
    let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: `stats` is a writable `vm_statistics64` and `count` is its size in `integer_t`
    // units, as `host_statistics64` requires for `HOST_VM_INFO64`.
    let status = unsafe {
        libc::host_statistics64(
            host_port(),
            libc::HOST_VM_INFO64,
            (&mut stats as *mut libc::vm_statistics64).cast(),
            &mut count,
        )
    };
    if status != libc::KERN_SUCCESS {
        return None;
    }
    let used = used_bytes(&stats, page_size)?;
    Some((used.min(total), total))
}

fn used_bytes(stats: &libc::vm_statistics64, page_size: u64) -> Option<u64> {
    let pages = u64::from(stats.internal_page_count)
        .saturating_sub(u64::from(stats.purgeable_count))
        .saturating_add(u64::from(stats.wire_count))
        .saturating_add(u64::from(stats.compressor_page_count));
    pages.checked_mul(page_size)
}

fn sysctl_u64(name: &CStr) -> Option<u64> {
    let mut value = 0u64;
    let mut size = std::mem::size_of::<u64>();
    // SAFETY: `name` is NUL-terminated, `value` is writable for `size` bytes, and no new value
    // is supplied.
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut value as *mut u64).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && size == std::mem::size_of::<u64>()).then_some(value)
}

fn sysctl_i32(name: &CStr) -> Option<i32> {
    let mut value = 0i32;
    let mut size = std::mem::size_of::<i32>();
    // SAFETY: `name` is NUL-terminated, `value` is writable for `size` bytes, and no new value
    // is supplied.
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut value as *mut i32).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (status == 0 && size == std::mem::size_of::<i32>()).then_some(value)
}

/// `(total, available)` bytes of the volume holding `path`. On macOS `statfs` carries 64-bit
/// block counts, which `statvfs` does not.
pub(super) fn disk_capacity(path: &Path) -> (Option<u64>, Option<u64>) {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return (None, None);
    };
    // SAFETY: the struct holds only integers and byte arrays, so all-zero bytes are valid.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `path` is a NUL-terminated C string and `stat` is valid for writes during the call.
    if unsafe { libc::statfs(path.as_ptr(), &mut stat) } != 0 {
        return (None, None);
    }
    let block_size = u64::from(stat.f_bsize);
    (
        stat.f_blocks.checked_mul(block_size),
        stat.f_bavail.checked_mul(block_size),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_present_hypervisor_flag_is_a_vm() {
        assert!(vmm_present(Some(1)));
        assert!(!vmm_present(Some(0)));
        assert!(!vmm_present(None));
    }

    #[test]
    fn memory_pages_scale_by_the_kernel_page_size() {
        // SAFETY: the struct holds only integers, so all-zero bytes are a valid value.
        let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        stats.internal_page_count = 10;
        stats.purgeable_count = 2;
        stats.wire_count = 3;
        stats.compressor_page_count = 1;
        // (10 - 2 + 3 + 1) = 12 pages.
        assert_eq!(used_bytes(&stats, 16_384), Some(12 * 16_384));
        assert_eq!(used_bytes(&stats, 4_096), Some(12 * 4_096));
    }

    #[test]
    fn the_host_reports_cpu_memory_and_disk() {
        assert!(cpu_busy_ticks().is_some_and(|ticks| ticks > 0));
        let page_size = kernel_page_size().expect("host page size");
        assert!(page_size > 0 && page_size.is_power_of_two(), "{page_size}");
        let (used, total) = memory().expect("host memory");
        assert!(used > 0 && used <= total, "used {used} of {total}");
        let vm_flag = sysctl_i32(c"kern.hv_vmm_present");
        assert!(
            matches!(vm_flag, None | Some(0) | Some(1)),
            "unexpected kern.hv_vmm_present value: {vm_flag:?}"
        );
        let _ = is_virtual_machine();
        let directory = tempfile::tempdir().unwrap();
        let (total, available) = disk_capacity(directory.path());
        let total = total.expect("disk total");
        assert!(available.is_some_and(|available| available <= total));
    }
}
