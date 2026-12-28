//! Execution-boundary resource sampling for Worker metric history.
//!
//! Measurements come from the boundary the Worker runs in: a cgroup/container when one is
//! detected, otherwise the VM or host. Linux reads cgroup files and `/proc`; a macOS host has
//! neither and reads its native host statistics instead. CPU and disk I/O are deltas over the
//! actual elapsed interval; gauges (memory, disk capacity) are current readings. A missing,
//! unsupported, unbounded, or unattributable value stays `None`; an observed zero stays
//! `Some(0)`. A sample with no measurement at all is not produced.
//!
//! The module is split by responsibility: [`cgroup`] parses cgroup membership and CPU/I/O
//! counters and limits, [`memory`] reads memory gauges and I/O bytes, [`host`] owns `/proc/stat`
//! time conversion and other platform host probes, and [`scope`] detects the execution boundary.

use std::path::{Path, PathBuf};
use std::time::Instant;

use protocol::{CpuMetrics, DiskMetrics, MemoryMetrics, MetricScope, WorkerMetricSample};

mod cgroup;
mod host;
mod memory;
mod scope;
#[cfg(test)]
mod tests;

use cgroup::{membership, read_counters, read_cpu_capacity};
use host::{delta_rate, disk_capacity};
use memory::read_memory;
use scope::detect_scope;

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

/// Read a UTF-8 fixture or host file at `relative` under `root`.
fn read_text(root: &Path, relative: &str) -> Option<String> {
    std::fs::read_to_string(root.join(relative)).ok()
}
