//! Memory gauges and cgroup I/O byte counters.

use std::path::Path;

use protocol::MetricScope;

use super::cgroup::CgroupMembership;
use super::read_text;

#[cfg(target_os = "macos")]
use crate::metrics::macos as native;
#[cfg(not(target_os = "macos"))]
mod native {
    pub(super) fn memory() -> Option<(u64, u64)> {
        None
    }
}

pub(super) fn read_memory(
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
pub(super) fn parse_memory_max(raw: &str) -> Option<u64> {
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

pub(super) fn read_cgroup_io(root: &Path, membership: &CgroupMembership) -> Option<(u64, u64)> {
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
pub(super) fn parse_io_stat(raw: &str) -> Option<(u64, u64)> {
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
pub(super) fn parse_blkio_service_bytes(raw: &str) -> Option<(u64, u64)> {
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
