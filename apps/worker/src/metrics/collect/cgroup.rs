//! cgroup membership and CPU counter/limit parsing.

use std::collections::HashMap;
use std::path::Path;

use protocol::MetricScope;

use super::host::{read_proc_stat_busy_ns, ticks_to_ns};
use super::memory::read_cgroup_io;
use super::read_text;
use super::Counters;

#[cfg(target_os = "macos")]
use crate::metrics::macos as native;
#[cfg(not(target_os = "macos"))]
mod native {
    pub(super) fn cpu_busy_ticks() -> Option<u64> {
        None
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct CgroupMembership {
    /// The cgroup v2 path, when the process is in a unified hierarchy.
    pub(super) unified: Option<String>,
    /// Controller name (or comma list) to cgroup v1 path.
    pub(super) controllers: HashMap<String, String>,
}

impl CgroupMembership {
    pub(super) fn v1_path(&self, controller: &str) -> Option<&str> {
        self.controllers.get(controller).map(String::as_str)
    }
}

pub(super) fn membership(root: &Path) -> CgroupMembership {
    let Some(raw) = read_text(root, "proc/self/cgroup") else {
        return CgroupMembership::default();
    };
    parse_membership(&raw)
}

pub(super) fn parse_membership(raw: &str) -> CgroupMembership {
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

pub(super) fn read_counters(
    root: &Path,
    scope: MetricScope,
    membership: &CgroupMembership,
) -> Counters {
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

pub(super) fn read_cpu_capacity(root: &Path, membership: &CgroupMembership) -> Option<f64> {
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

pub(super) fn parse_cpu_max(raw: &str) -> Option<f64> {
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

pub(super) fn parse_v1_quota(quota: &str, period: &str) -> Option<f64> {
    let quota: f64 = quota.trim().parse().ok()?;
    let period: f64 = period.trim().parse().ok()?;
    (quota > 0.0 && period > 0.0).then_some(quota / period)
}
