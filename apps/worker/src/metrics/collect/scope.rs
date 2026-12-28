//! Execution-boundary scope detection (container, virtual machine, or host).

use std::path::Path;

use protocol::MetricScope;

use super::cgroup::membership;
use super::read_text;

pub(super) fn detect_scope(root: &Path) -> MetricScope {
    detect_scope_from(root, platform_virtual_machine(root))
}

pub(super) fn detect_scope_from(root: &Path, platform_vm: bool) -> MetricScope {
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
    root == Path::new("/") && crate::metrics::macos::is_virtual_machine()
}

#[cfg(not(target_os = "macos"))]
fn platform_virtual_machine(_root: &Path) -> bool {
    false
}
