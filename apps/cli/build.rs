//! Build script: embed the repository's Git revision when this crate is built from a checkout.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo"),
    );
    let repo_root = manifest_dir.join("../..");

    track_git_head(&repo_root);
    if let Some(revision) = git_revision(&repo_root) {
        println!("cargo:rustc-env=MYRLET_GIT_REVISION={revision}");
    }
}

fn git_revision(repo_root: &Path) -> Option<String> {
    let revision = git(repo_root, &["rev-parse", "--verify", "HEAD"])?;
    (matches!(revision.len(), 40 | 64) && revision.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some(revision)
}

/// Re-run this script when the checked-out commit changes, so the embedded revision stays
/// current even when no tracked source file changed between builds.
fn track_git_head(repo_root: &Path) {
    let Some(head) = git_path(repo_root, "HEAD") else {
        return;
    };
    println!("cargo:rerun-if-changed={}", head.display());

    if let Some(reference) = git(repo_root, &["symbolic-ref", "--quiet", "HEAD"]) {
        if let Some(reference_path) = git_path(repo_root, &reference).filter(|path| path.exists()) {
            println!("cargo:rerun-if-changed={}", reference_path.display());
        }
    }
    // Cargo reruns on every build for a missing path, so first creation of packed-refs can go unnoticed.
    if let Some(packed_refs) = git_path(repo_root, "packed-refs").filter(|path| path.exists()) {
        println!("cargo:rerun-if-changed={}", packed_refs.display());
    }
}

fn git_path(repo_root: &Path, name: &str) -> Option<PathBuf> {
    let raw = git(repo_root, &["rev-parse", "--git-path", name])?;
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    Some(if path.is_absolute() {
        path
    } else {
        repo_root.join(path)
    })
}

/// Run one read-only Git query. Missing Git, a non-checkout source tree, or a failed query
/// simply omits build metadata instead of failing the build.
fn git(repo_root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-c")
        .arg("safe.directory=*")
        .arg("-C")
        .arg(repo_root)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).ok())
        .flatten()
        .map(|text| text.trim().to_owned())
}
