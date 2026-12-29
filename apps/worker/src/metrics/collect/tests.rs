use std::fs;

use super::cgroup::{membership, parse_cpu_max, parse_membership, parse_v1_quota};
use super::host::{delta_rate, read_proc_stat_busy_ns, ticks_to_ns};
use super::memory::{parse_blkio_service_bytes, parse_io_stat, parse_memory_max, read_memory};
use super::scope::{detect_scope, detect_scope_from};
use super::*;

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
fn an_omitted_sample_still_establishes_the_counter_baseline() {
    let directory = fixture(&[
        (".dockerenv", ""),
        ("proc/self/cgroup", "0::/docker/abc\n"),
        ("sys/fs/cgroup/docker/abc/cpu.stat", "usage_usec 5000\n"),
    ]);
    let mut collector =
        MetricsCollector::new(directory.path().join("missing-home"), directory.path());
    assert!(collector.collect(1, 1_000).is_none());
    let second = collector.collect(2, 2_000).expect("measured zero");
    assert_eq!(second.cpu.usage_cores, Some(0.0));
    assert_eq!(second.disk.read_bytes_per_second, None);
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

/// Uptime ticks accumulate beyond the point where widening only after the multiply overflows.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn large_tick_counts_convert_without_u64_multiplication_overflow() {
    let ticks = 20_000_000_000u64;
    let converted = ticks_to_ns(ticks).expect("a long-lived host still converts its ticks");
    // SAFETY: sysconf with _SC_CLK_TCK has no pointer arguments or preconditions.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as u64;
    let expected = (u128::from(ticks) * 1_000_000_000 / u128::from(hz)) as u64;
    assert_eq!(converted, expected);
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
