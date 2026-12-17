//! Execution-boundary resource sampling for Worker metric history.
//!
//! Measurements come from the boundary the Worker runs in: a cgroup/container when one is
//! detected, otherwise the VM or host. Linux reads cgroup files and `/proc`; a macOS host has
//! neither and reads its native host statistics instead. CPU and disk I/O are deltas over the
//! actual elapsed interval; gauges (memory, disk capacity) are current readings. A missing,
//! unsupported, unbounded, or unattributable value stays `None`; an observed zero stays
//! `Some(0)`. A sample with no measurement at all is not produced.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use protocol::{CpuMetrics, DiskMetrics, MemoryMetrics, MetricScope, WorkerMetricSample};

#[cfg(target_os = "macos")]
use super::macos as native;
#[cfg(target_os = "macos")]
use native::disk_capacity;

/// Host readings for a platform without `/proc`. Linux reads its host through `/proc`.
#[cfg(not(target_os = "macos"))]
mod native {
    pub(super) fn cpu_busy_ticks() -> Option<u64> {
        None
    }

    pub(super) fn memory() -> Option<(u64, u64)> {
        None
    }
}

/// One collector bound to a filesystem root (`/` in production, a fixture in tests).
pub struct MetricsCollector {
    home: PathBuf,
    root: PathBuf,
    scope: MetricScope,
    previous: Option<Counters>,
    started_at: Instant,
    last_collect_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Counters {
    /// Cumulative CPU time consumed by the boundary, in nanoseconds.
    cpu_ns: Option<u64>,
    /// Cumulative bytes read by the boundary, when attributable.
    read_bytes: Option<u64>,
    /// Cumulative bytes written by the boundary, when attributable.
    write_bytes: Option<u64>,
}

impl MetricsCollector {
    /// Build a collector for `home` at the execution boundary rooted at `root`.
    pub fn new(home: impl Into<PathBuf>, root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let started_at = Instant::now();
        Self {
            home: home.into(),
            scope: detect_scope(&root),
            root,
            previous: None,
            started_at,
            last_collect_at: None,
        }
    }

    /// Collect one sample. The caller supplies the persistent `sampleSeq`; `intervalMs` is
    /// measured from the previous collection attempt, and rates are `None` on the first
    /// sample or after a counter reset.
    ///
    /// Returns `None` when no CPU usage, memory, or disk value was measured, so an unsupported
    /// boundary cannot pass for a fresh reading. The CPU count alone does not count: it falls
    /// back to the process's available parallelism on every platform.
    pub fn collect(&mut self, sample_seq: u64, sampled_at_ms: i64) -> Option<WorkerMetricSample> {
        let now = Instant::now();
        let previous = self.last_collect_at.unwrap_or(self.started_at);
        let interval_ms = now.duration_since(previous).as_millis() as u64;
        let interval_ms = interval_ms.max(1);
        self.last_collect_at = Some(now);

        // One membership read per collection: the process may migrate between collections,
        // so every boundary source in this sample must agree on the same cgroup.
        let membership = membership(&self.root);
        let counters = read_counters(&self.root, self.scope, &membership);
        let (usage_cores, read_bytes_per_second, write_bytes_per_second) = match self.previous {
            Some(previous) => (
                delta_rate(counters.cpu_ns, previous.cpu_ns, 1e-6, interval_ms),
                delta_rate(
                    counters.read_bytes,
                    previous.read_bytes,
                    1_000.0,
                    interval_ms,
                ),
                delta_rate(
                    counters.write_bytes,
                    previous.write_bytes,
                    1_000.0,
                    interval_ms,
                ),
            ),
            None => (None, None, None),
        };
        // A reset is a new baseline, not a fabricated zero: the next interval can rate again.
        self.previous = Some(counters);

        let (memory_used, memory_capacity) = read_memory(&self.root, self.scope, &membership);
        let (disk_total, disk_available) = disk_capacity(&self.home);

        let measured = [usage_cores, read_bytes_per_second, write_bytes_per_second]
            .iter()
            .any(Option::is_some)
            || [memory_used, memory_capacity, disk_total, disk_available]
                .iter()
                .any(Option::is_some);
        if !measured {
            return None;
        }

        Some(WorkerMetricSample {
            sample_seq,
            sampled_at_ms,
            interval_ms,
            scope: self.scope,
            cpu: CpuMetrics {
                usage_cores,
                capacity_cores: read_cpu_capacity(&self.root, &membership),
            },
            memory: MemoryMetrics {
                used_bytes: memory_used,
                capacity_bytes: memory_capacity,
            },
            disk: DiskMetrics {
                total_bytes: disk_total,
                available_bytes: disk_available,
                read_bytes_per_second,
                write_bytes_per_second,
            },
        })
    }
}

/// `(current - previous) * scale / intervalMs`, rejecting a counter reset.
fn delta_rate(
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

#[derive(Debug, Clone, Default)]
struct CgroupMembership {
    /// The cgroup v2 path, when the process is in a unified hierarchy.
    unified: Option<String>,
    /// Controller name (or comma list) to cgroup v1 path.
    controllers: HashMap<String, String>,
}

impl CgroupMembership {
    fn v1_path(&self, controller: &str) -> Option<&str> {
        self.controllers.get(controller).map(String::as_str)
    }
}

fn read_text(root: &Path, relative: &str) -> Option<String> {
    std::fs::read_to_string(root.join(relative)).ok()
}

fn membership(root: &Path) -> CgroupMembership {
    let Some(raw) = read_text(root, "proc/self/cgroup") else {
        return CgroupMembership::default();
    };
    parse_membership(&raw)
}

fn parse_membership(raw: &str) -> CgroupMembership {
    let mut membership = CgroupMembership::default();
    for line in raw.lines() {
        let Some((hierarchy, rest)) = line.split_once(':') else {
            continue;
        };
        let Some((controllers, path)) = rest.split_once(':') else {
            continue;
        };
        if hierarchy == "0" && controllers.is_empty() {
            membership.unified = Some(path.to_string());
        } else {
            membership
                .controllers
                .insert(controllers.to_string(), path.to_string());
        }
    }
    membership
}

fn detect_scope(root: &Path) -> MetricScope {
    detect_scope_from(root, platform_virtual_machine(root))
}

fn detect_scope_from(root: &Path, platform_vm: bool) -> MetricScope {
    let membership = membership(root);
    let cgroup_boundary = membership
        .unified
        .as_deref()
        .is_some_and(is_cgroup_boundary)
        || membership
            .controllers
            .values()
            .any(|path| is_cgroup_boundary(path));
    let marker_file = root.join(".dockerenv").exists() || root.join("run/.containerenv").exists();
    if marker_file || cgroup_boundary {
        return MetricScope::Container;
    }
    if is_virtual_machine_from(root, platform_vm) {
        return MetricScope::Vm;
    }
    MetricScope::Host
}

fn is_cgroup_boundary(path: &str) -> bool {
    let path = path.trim();
    !path.is_empty() && path != "/"
}

fn is_virtual_machine_from(root: &Path, platform_vm: bool) -> bool {
    if platform_vm {
        return true;
    }
    if read_text(root, "proc/cpuinfo").is_some_and(|cpuinfo| cpuinfo.contains(" hypervisor")) {
        return true;
    }
    let product = read_text(root, "sys/class/dmi/id/product_name").unwrap_or_default();
    let product = product.trim().to_ascii_lowercase();
    [
        "kvm",
        "vmware",
        "virtualbox",
        "qemu",
        "xen",
        "hyper-v",
        "bochs",
    ]
    .iter()
    .any(|marker| product.contains(marker))
}

#[cfg(target_os = "macos")]
fn platform_virtual_machine(root: &Path) -> bool {
    // The macOS probe describes the real host; fixture roots stay isolated from it.
    root == Path::new("/") && native::is_virtual_machine()
}

#[cfg(not(target_os = "macos"))]
fn platform_virtual_machine(_root: &Path) -> bool {
    false
}

fn read_counters(root: &Path, scope: MetricScope, membership: &CgroupMembership) -> Counters {
    let io = read_cgroup_io(root, membership);
    Counters {
        cpu_ns: read_cgroup_cpu_ns(root, membership).or_else(|| {
            // A bare host or VM reports its whole /proc/stat, which is the host boundary;
            // without /proc the platform's native host counters are that boundary.
            if scope == MetricScope::Container {
                None
            } else {
                read_proc_stat_busy_ns(root).or_else(|| ticks_to_ns(native::cpu_busy_ticks()?))
            }
        }),
        read_bytes: io.map(|(read, _)| read),
        write_bytes: io.map(|(_, write)| write),
    }
}

fn read_cgroup_cpu_ns(root: &Path, membership: &CgroupMembership) -> Option<u64> {
    if let Some(path) = membership.unified.as_deref() {
        let raw = read_text(root, &format!("sys/fs/cgroup{path}/cpu.stat"))?;
        return parse_cpu_stat_usec(&raw).and_then(|usec| usec.checked_mul(1_000));
    }
    for controller in ["cpu,cpuacct", "cpuacct", "cpu"] {
        if let Some(path) = membership.v1_path(controller) {
            if let Some(raw) = read_text(
                root,
                &format!("sys/fs/cgroup/{controller}{path}/cpuacct.usage"),
            ) {
                return raw.trim().parse().ok();
            }
        }
    }
    None
}

fn parse_cpu_stat_usec(raw: &str) -> Option<u64> {
    raw.lines().find_map(|line| {
        let (key, value) = line.split_once(' ')?;
        if key == "usage_usec" {
            value.trim().parse().ok()
        } else {
            None
        }
    })
}

fn read_cpu_capacity(root: &Path, membership: &CgroupMembership) -> Option<f64> {
    if let Some(path) = membership.unified.as_deref() {
        if let Some(raw) = read_text(root, &format!("sys/fs/cgroup{path}/cpu.max")) {
            if let Some(cores) = parse_cpu_max(&raw) {
                return Some(cores);
            }
            // `max` means unbounded, so fall through to the physical CPU count.
        }
    } else {
        for controller in ["cpu,cpuacct", "cpu"] {
            if let Some(path) = membership.v1_path(controller) {
                if let (Some(quota), Some(period)) = (
                    read_text(
                        root,
                        &format!("sys/fs/cgroup/{controller}{path}/cpu.cfs_quota_us"),
                    ),
                    read_text(
                        root,
                        &format!("sys/fs/cgroup/{controller}{path}/cpu.cfs_period_us"),
                    ),
                ) {
                    if let Some(cores) = parse_v1_quota(&quota, &period) {
                        return Some(cores);
                    }
                }
            }
        }
    }
    std::thread::available_parallelism()
        .ok()
        .map(|count| count.get() as f64)
}
fn parse_cpu_max(raw: &str) -> Option<f64> {
    let mut fields = raw.split_whitespace();
    let quota = fields.next()?;
    if quota == "max" {
        return None;
    }
    let period = fields.next()?;
    let quota: f64 = quota.parse().ok()?;
    let period: f64 = period.parse().ok()?;
    (quota > 0.0 && period > 0.0).then_some(quota / period)
}

fn parse_v1_quota(quota: &str, period: &str) -> Option<f64> {
    let quota: f64 = quota.trim().parse().ok()?;
    let period: f64 = period.trim().parse().ok()?;
    (quota > 0.0 && period > 0.0).then_some(quota / period)
}

fn read_memory(
    root: &Path,
    scope: MetricScope,
    membership: &CgroupMembership,
) -> (Option<u64>, Option<u64>) {
    if let Some(path) = membership.unified.as_deref() {
        if let Some(current) = read_text(root, &format!("sys/fs/cgroup{path}/memory.current"))
            .and_then(|raw| raw.trim().parse().ok())
        {
            let capacity = read_text(root, &format!("sys/fs/cgroup{path}/memory.max"))
                .and_then(|raw| parse_memory_max(&raw));
            return (Some(current), capacity);
        }
    } else if let Some(path) = membership.v1_path("memory") {
        let base = format!("sys/fs/cgroup/memory{path}");
        if let Some(current) = read_text(root, &format!("{base}/memory.usage_in_bytes"))
            .and_then(|raw| raw.trim().parse().ok())
        {
            let capacity = read_text(root, &format!("{base}/memory.limit_in_bytes"))
                .and_then(|raw| parse_memory_max(&raw));
            return (Some(current), capacity);
        }
    }
    if scope == MetricScope::Container {
        return (None, None);
    }
    // A host or VM reports its own memory; the boundary is the machine.
    read_text(root, "proc/meminfo")
        .and_then(|meminfo| parse_meminfo(&meminfo))
        .or_else(native::memory)
        .map_or((None, None), |(used, total)| (Some(used), Some(total)))
}

/// `(MemTotal - MemAvailable, MemTotal)` in bytes.
fn parse_meminfo(meminfo: &str) -> Option<(u64, u64)> {
    let total = meminfo_field(meminfo, "MemTotal")?.checked_mul(1_024)?;
    let available = meminfo_field(meminfo, "MemAvailable")?.checked_mul(1_024)?;
    Some((total.saturating_sub(available), total))
}

/// `max` and the near-`u64::MAX` v1 sentinel both mean unbounded.
fn parse_memory_max(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    if raw == "max" {
        return None;
    }
    let value: u64 = raw.parse().ok()?;
    (value < (1u64 << 60)).then_some(value)
}

fn meminfo_field(meminfo: &str, field: &str) -> Option<u64> {
    meminfo.lines().find_map(|line| {
        let (key, rest) = line.split_once(':')?;
        if key != field {
            return None;
        }
        rest.split_whitespace().next()?.parse().ok()
    })
}

fn read_proc_stat_busy_ns(root: &Path) -> Option<u64> {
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

fn ticks_to_ns(ticks: u64) -> Option<u64> {
    let hz = clock_ticks_per_second()?;
    ticks.checked_mul(1_000_000_000).map(|ns| ns / hz)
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

fn read_cgroup_io(root: &Path, membership: &CgroupMembership) -> Option<(u64, u64)> {
    if let Some(path) = membership.unified.as_deref() {
        let raw = read_text(root, &format!("sys/fs/cgroup{path}/io.stat"))?;
        return parse_io_stat(&raw);
    }
    for controller in ["blkio", "io"] {
        if let Some(path) = membership.v1_path(controller) {
            if let Some(raw) = read_text(
                root,
                &format!("sys/fs/cgroup/{controller}{path}/blkio.throttle.io_service_bytes"),
            ) {
                return parse_blkio_service_bytes(&raw);
            }
        }
    }
    None
}

/// Sum `rbytes=` / `wbytes=` across cgroup v2 `io.stat` device lines.
fn parse_io_stat(raw: &str) -> Option<(u64, u64)> {
    let mut read = 0u64;
    let mut write = 0u64;
    let mut seen = false;
    for line in raw.lines() {
        for field in line.split_whitespace().skip(1) {
            let Some((key, value)) = field.split_once('=') else {
                continue;
            };
            let Ok(value) = value.parse::<u64>() else {
                continue;
            };
            match key {
                "rbytes" => {
                    read = read.checked_add(value)?;
                    seen = true;
                }
                "wbytes" => {
                    write = write.checked_add(value)?;
                    seen = true;
                }
                _ => {}
            }
        }
    }
    seen.then_some((read, write))
}

/// Sum `Read` / `Write` rows of cgroup v1 `blkio.throttle.io_service_bytes`.
fn parse_blkio_service_bytes(raw: &str) -> Option<(u64, u64)> {
    let mut read = 0u64;
    let mut write = 0u64;
    let mut seen = false;
    for line in raw.lines() {
        let mut fields = line.split_whitespace();
        let Some(_device) = fields.next() else {
            continue;
        };
        let Some(kind) = fields.next() else {
            continue;
        };
        let Some(value) = fields.next().and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        match kind {
            "Read" => {
                read = read.checked_add(value)?;
                seen = true;
            }
            "Write" => {
                write = write.checked_add(value)?;
                seen = true;
            }
            _ => {}
        }
    }
    seen.then_some((read, write))
}

#[cfg(target_os = "linux")]
fn disk_capacity(path: &Path) -> (Option<u64>, Option<u64>) {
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
fn disk_capacity(_path: &Path) -> (Option<u64>, Option<u64>) {
    (None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(files: &[(&str, &str)]) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        for (path, content) in files {
            let path = directory.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        directory
    }

    #[test]
    fn membership_parses_unified_and_v1_hierarchies() {
        let membership = parse_membership(
            "0::/user.slice/user-1000.slice\n\
             4:cpu,cpuacct:/docker/abc\n\
             3:memory:/docker/abc\n\
             2:blkio:/docker/abc\n",
        );
        assert_eq!(
            membership.unified.as_deref(),
            Some("/user.slice/user-1000.slice")
        );
        assert_eq!(membership.v1_path("cpu,cpuacct"), Some("/docker/abc"));
        assert_eq!(membership.v1_path("memory"), Some("/docker/abc"));
        assert_eq!(membership.v1_path("blkio"), Some("/docker/abc"));
    }

    #[test]
    fn cpu_nanoseconds_convert_to_cores_over_the_elapsed_milliseconds() {
        // 10 ms of CPU over a 20 ms interval is half a core.
        assert_eq!(delta_rate(Some(10_000_000), Some(0), 1e-6, 20), Some(0.5));
        assert_eq!(
            delta_rate(Some(10_000_000), Some(10_000_000), 1e-6, 20),
            Some(0.0)
        );
        assert_eq!(delta_rate(Some(1), Some(2), 1e-6, 20), None);
    }

    #[test]
    fn the_first_sample_reports_the_actual_elapsed_interval() {
        let directory = fixture(&[]);
        let mut collector = MetricsCollector::new(directory.path(), directory.path());
        std::thread::sleep(std::time::Duration::from_millis(25));
        let sample = collector.collect(1, 1_000).expect("measured sample");
        assert!(
            sample.interval_ms >= 10,
            "the first interval measures from construction, not a 1 ms sentinel: {}",
            sample.interval_ms
        );
        assert_eq!(sample.cpu.usage_cores, None);
    }

    #[test]
    fn a_systemd_unit_cgroup_is_a_container_boundary() {
        let directory = fixture(&[
            (
                "proc/self/cgroup",
                "0::/system.slice/myrlet-worker.service\n",
            ),
            (
                "sys/fs/cgroup/system.slice/myrlet-worker.service/cpu.stat",
                "usage_usec 2000000\n",
            ),
            (
                "sys/fs/cgroup/system.slice/myrlet-worker.service/memory.current",
                "2048\n",
            ),
            (
                "sys/fs/cgroup/system.slice/myrlet-worker.service/memory.max",
                "8192\n",
            ),
            (
                "sys/fs/cgroup/system.slice/myrlet-worker.service/io.stat",
                "8:0 rbytes=100 wbytes=200\n",
            ),
        ]);
        let mut collector = MetricsCollector::new(directory.path(), directory.path());
        assert_eq!(collector.scope, MetricScope::Container);

        let first = collector.collect(1, 1_000).expect("measured sample");
        assert_eq!(first.memory.used_bytes, Some(2_048));
        assert_eq!(first.memory.capacity_bytes, Some(8_192));

        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(
            directory
                .path()
                .join("sys/fs/cgroup/system.slice/myrlet-worker.service/cpu.stat"),
            "usage_usec 2010000\n",
        )
        .unwrap();
        fs::write(
            directory
                .path()
                .join("sys/fs/cgroup/system.slice/myrlet-worker.service/io.stat"),
            "8:0 rbytes=300 wbytes=600\n",
        )
        .unwrap();
        let second = collector.collect(2, 2_000).expect("measured sample");
        assert!(second.cpu.usage_cores.expect("cpu rate") > 0.0);
        assert!(second.disk.read_bytes_per_second.expect("read rate") > 0.0);
        assert!(second.disk.write_bytes_per_second.expect("write rate") > 0.0);
    }

    #[test]
    fn every_v1_controller_path_is_checked_for_a_cgroup_boundary() {
        let directory = fixture(&[(
            "proc/self/cgroup",
            "4:cpu,cpuacct:/\n3:memory:/\n2:blkio:/system.slice/myrlet-worker.service\n",
        )]);
        // A v1 membership is a HashMap; every path must be checked, not just one arbitrary
        // controller's. Re-parsing repeatedly exercises different iteration orders.
        for _ in 0..64 {
            assert_eq!(detect_scope(directory.path()), MetricScope::Container);
        }
    }

    #[test]
    fn a_root_cgroup_is_not_a_container_boundary() {
        let directory = fixture(&[("proc/self/cgroup", "0::/\n")]);
        assert_eq!(detect_scope(directory.path()), MetricScope::Host);
    }

    #[test]
    fn a_platform_vm_signal_marks_the_scope_as_vm() {
        let directory = fixture(&[]);
        assert_eq!(detect_scope_from(directory.path(), true), MetricScope::Vm);
        assert_eq!(
            detect_scope_from(directory.path(), false),
            MetricScope::Host
        );
    }

    #[test]
    fn a_hypervisor_cpu_flag_marks_the_scope_as_vm() {
        let directory = fixture(&[("proc/cpuinfo", "flags\t\t: fpu vme de pse hypervisor\n")]);
        assert_eq!(detect_scope(directory.path()), MetricScope::Vm);
    }

    #[test]
    fn a_container_fixture_collects_cgroup_gauges_and_rates() {
        let directory = fixture(&[
            (".dockerenv", ""),
            ("proc/self/cgroup", "0::/docker/abc\n"),
            ("sys/fs/cgroup/docker/abc/cpu.stat", "usage_usec 2000000\n"),
            ("sys/fs/cgroup/docker/abc/cpu.max", "200000 100000\n"),
            ("sys/fs/cgroup/docker/abc/memory.current", "1048576\n"),
            ("sys/fs/cgroup/docker/abc/memory.max", "4194304\n"),
            (
                "sys/fs/cgroup/docker/abc/io.stat",
                "8:0 rbytes=1000 wbytes=2000 rios=1 wios=2\n",
            ),
        ]);
        let mut collector = MetricsCollector::new(directory.path(), directory.path());
        assert_eq!(collector.scope, MetricScope::Container);

        let first = collector.collect(1, 1_000).expect("measured sample");
        // The first sample has no counter baseline, so rates are unknown, not zero.
        assert_eq!(first.sample_seq, 1);
        assert_eq!(first.cpu.usage_cores, None);
        assert_eq!(first.disk.read_bytes_per_second, None);
        assert_eq!(first.disk.write_bytes_per_second, None);
        assert_eq!(first.cpu.capacity_cores, Some(2.0));
        assert_eq!(first.memory.used_bytes, Some(1_048_576));
        assert_eq!(first.memory.capacity_bytes, Some(4_194_304));

        // Advance the counters by a known elapsed interval.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(
            directory.path().join("sys/fs/cgroup/docker/abc/cpu.stat"),
            "usage_usec 2010000\n",
        )
        .unwrap();
        fs::write(
            directory.path().join("sys/fs/cgroup/docker/abc/io.stat"),
            "8:0 rbytes=3000 wbytes=6000 rios=1 wios=2\n",
        )
        .unwrap();
        let second = collector.collect(2, 2_000).expect("measured sample");
        assert!(second.interval_ms >= 1);
        let usage = second.cpu.usage_cores.expect("a positive delta rates");
        assert!(usage > 0.0, "usage {usage}");
        let read = second.disk.read_bytes_per_second.expect("read rate");
        assert!(read > 0.0, "read {read}");
        let write = second.disk.write_bytes_per_second.expect("write rate");
        assert!(write > 0.0, "write {write}");
    }

    #[test]
    fn an_unsupported_cgroup_reports_unknown_not_zero() {
        let directory = fixture(&[(".dockerenv", ""), ("proc/self/cgroup", "0::/docker/abc\n")]);
        let mut collector = MetricsCollector::new(directory.path(), directory.path());
        let sample = collector.collect(1, 1_000).expect("measured sample");
        assert_eq!(sample.cpu.usage_cores, None);
        assert_eq!(sample.memory.used_bytes, None);
        assert_eq!(sample.memory.capacity_bytes, None);
        assert_eq!(sample.disk.read_bytes_per_second, None);
        assert_eq!(sample.disk.write_bytes_per_second, None);
        // The physical CPU count is known even under an unbounded cgroup.
        assert!(sample.cpu.capacity_cores.is_some());
    }

    #[test]
    fn a_sample_with_no_measurement_is_not_produced() {
        // An unsupported cgroup and an unreadable Worker home leave every reading unknown;
        // the CPU count alone must not make that look like a fresh sample.
        let directory = fixture(&[(".dockerenv", ""), ("proc/self/cgroup", "0::/docker/abc\n")]);
        let home = directory.path().join("missing-home");
        let mut collector = MetricsCollector::new(home, directory.path());
        assert!(collector.collect(1, 1_000).is_none());
        assert!(collector.collect(2, 2_000).is_none());
    }

    #[test]
    fn a_counter_reset_reports_unknown_for_that_interval() {
        let directory = fixture(&[
            (".dockerenv", ""),
            ("proc/self/cgroup", "0::/docker/abc\n"),
            ("sys/fs/cgroup/docker/abc/cpu.stat", "usage_usec 5000\n"),
        ]);
        let mut collector = MetricsCollector::new(directory.path(), directory.path());
        collector.collect(1, 1_000).expect("measured sample");
        fs::write(
            directory.path().join("sys/fs/cgroup/docker/abc/cpu.stat"),
            "usage_usec 1\n",
        )
        .unwrap();
        let reset = collector.collect(2, 2_000).expect("measured sample");
        assert_eq!(
            reset.cpu.usage_cores, None,
            "a reset is not a negative rate"
        );
        fs::write(
            directory.path().join("sys/fs/cgroup/docker/abc/cpu.stat"),
            "usage_usec 5001\n",
        )
        .unwrap();
        let recovered = collector.collect(3, 3_000).expect("measured sample");
        assert!(
            recovered.cpu.usage_cores.is_some(),
            "the new baseline rates"
        );
    }

    #[test]
    fn v1_quota_and_memory_limits_are_parsed() {
        assert_eq!(parse_cpu_max("200000 100000\n"), Some(2.0));
        assert_eq!(parse_cpu_max("max 100000\n"), None);
        assert_eq!(parse_v1_quota("1500000", "100000"), Some(15.0));
        assert_eq!(parse_v1_quota("-1", "100000"), None);
        assert_eq!(parse_memory_max("max\n"), None);
        assert_eq!(
            parse_memory_max("9223372036854771712\n"),
            None,
            "the v1 unbounded sentinel is unknown"
        );
        assert_eq!(parse_memory_max("4096\n"), Some(4096));
    }

    #[test]
    fn a_migrated_cgroup_membership_is_reread_on_the_next_collection() {
        let directory = fixture(&[
            (".dockerenv", ""),
            ("proc/self/cgroup", "0::/docker/old\n"),
            ("sys/fs/cgroup/docker/old/memory.current", "1024\n"),
            ("sys/fs/cgroup/docker/new/memory.current", "4096\n"),
        ]);
        let mut collector = MetricsCollector::new(directory.path(), directory.path());
        assert_eq!(
            collector
                .collect(1, 1_000)
                .expect("measured sample")
                .memory
                .used_bytes,
            Some(1_024)
        );

        // The process moved cgroups; the next collection must follow the new membership
        // instead of reusing the membership captured with the previous sample.
        fs::write(
            directory.path().join("proc/self/cgroup"),
            "0::/docker/new\n",
        )
        .unwrap();
        assert_eq!(
            collector
                .collect(2, 2_000)
                .expect("measured sample")
                .memory
                .used_bytes,
            Some(4_096)
        );
    }

    #[test]
    fn io_stat_sums_devices_and_ignores_unknown_fields() {
        let parsed = parse_io_stat(
            "8:0 rbytes=10 wbytes=20 rios=1 wios=2 dbytes=0 dios=0\n\
             8:16 rbytes=5 wbytes=6 rios=1 wios=1\n",
        );
        assert_eq!(parsed, Some((15, 26)));
        assert_eq!(
            parse_blkio_service_bytes("8:0 Read 10\n8:0 Write 20\n8:0 Sync 5\n"),
            Some((10, 20))
        );
        assert_eq!(parse_io_stat(""), None);
    }

    /// `clock_ticks_per_second` is only known on Linux and macOS, so this conversion cannot
    /// be exercised on another platform.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn proc_stat_busy_time_parses_without_a_cgroup() {
        let directory = fixture(&[("proc/stat", "cpu  10 0 10 80 0 0 0 0 0 0\n")]);
        // busy = 100 total - 80 idle = 20 ticks.
        let busy = read_proc_stat_busy_ns(directory.path()).expect("proc/stat");
        assert!(busy > 0);
    }

    #[test]
    fn a_bare_host_reports_host_scope_and_memory() {
        let directory = fixture(&[
            (
                "proc/meminfo",
                "MemTotal:       1000 kB\nMemAvailable:    250 kB\n",
            ),
            ("proc/stat", "cpu  1 0 1 8 0 0 0 0 0 0\n"),
        ]);
        let collector = MetricsCollector::new(directory.path(), directory.path());
        assert_eq!(collector.scope, MetricScope::Host);
        let membership = membership(directory.path());
        let (used, capacity) = read_memory(directory.path(), MetricScope::Host, &membership);
        assert_eq!(used, Some(750 * 1024));
        assert_eq!(capacity, Some(1000 * 1024));
    }
}
