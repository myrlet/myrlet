//! Managed-path inspection and Unix ownership/mode helpers.

use std::fs;
use std::path::Path;

use crate::output::doctor::{CheckStatus, PathCheck};

/// Inspect an optional managed path, omitting only a genuinely absent file. Any other
/// metadata failure is surfaced as a failed entry instead of disappearing from the checklist.
pub(crate) fn inspect_optional_path(
    path: &Path,
    expected_kind: &str,
    expected_mode: &str,
) -> Option<PathCheck> {
    match fs::symlink_metadata(path) {
        Ok(_) => Some(inspect_path(path, expected_kind, expected_mode, false)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(inspect_path(path, expected_kind, expected_mode, false)),
    }
}

pub(crate) fn inspect_path(
    path: &Path,
    expected_kind: &str,
    expected_mode: &str,
    is_root: bool,
) -> PathCheck {
    let shown = path.display().to_string();
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return PathCheck {
                path: shown,
                kind: expected_kind.to_string(),
                present: false,
                mode: None,
                expected_mode: Some(expected_mode.to_string()),
                status: if is_root {
                    CheckStatus::Warn
                } else {
                    CheckStatus::Ok
                },
                detail: Some("path does not exist".to_string()),
            };
        }
        Err(error) => {
            return PathCheck {
                path: shown,
                kind: expected_kind.to_string(),
                present: true,
                mode: None,
                expected_mode: Some(expected_mode.to_string()),
                status: CheckStatus::Fail,
                detail: Some(format!("could not inspect: {error}")),
            };
        }
    };
    if metadata.file_type().is_symlink() {
        return PathCheck {
            path: shown,
            kind: expected_kind.to_string(),
            present: true,
            mode: None,
            expected_mode: Some(expected_mode.to_string()),
            status: CheckStatus::Fail,
            detail: Some("path is a symlink".to_string()),
        };
    }
    let kind_ok = if expected_kind == "dir" {
        metadata.is_dir()
    } else {
        metadata.is_file()
    };
    if !kind_ok {
        return PathCheck {
            path: shown,
            kind: expected_kind.to_string(),
            present: true,
            mode: unix_mode(&metadata).map(format_mode),
            expected_mode: Some(expected_mode.to_string()),
            status: CheckStatus::Fail,
            detail: Some(format!("expected a {expected_kind}")),
        };
    }
    let mode = unix_mode(&metadata);
    let permissive = mode.is_some_and(|mode| mode & 0o077 != 0);
    let owner_mismatch = !unix_owner_matches(&metadata);
    let status = if owner_mismatch {
        CheckStatus::Fail
    } else if permissive {
        if is_root {
            CheckStatus::Warn
        } else {
            CheckStatus::Fail
        }
    } else {
        CheckStatus::Ok
    };
    let mut issues = Vec::new();
    if owner_mismatch {
        issues.push(format!(
            "owned by uid {} instead of uid {}",
            unix_owner_uid(&metadata),
            current_effective_uid()
        ));
    }
    if permissive {
        issues.push("accessible by group or others".to_string());
    }
    PathCheck {
        path: shown,
        kind: expected_kind.to_string(),
        present: true,
        mode: mode.map(format_mode),
        expected_mode: Some(expected_mode.to_string()),
        status,
        detail: (!issues.is_empty()).then(|| issues.join("; ")),
    }
}

pub(crate) fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[cfg(unix)]
fn unix_owner_uid(metadata: &fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    metadata.uid()
}

#[cfg(not(unix))]
fn unix_owner_uid(_metadata: &fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn current_effective_uid() -> u32 {
    // SAFETY: `geteuid` is a thread-safe read-only libc query with no preconditions.
    unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn current_effective_uid() -> u32 {
    0
}

#[cfg(unix)]
fn unix_owner_matches(metadata: &fs::Metadata) -> bool {
    owner_matches(unix_owner_uid(metadata), current_effective_uid())
}

#[cfg(not(unix))]
fn unix_owner_matches(_metadata: &fs::Metadata) -> bool {
    true
}

#[cfg(any(unix, test))]
pub(crate) fn owner_matches(owner_uid: u32, effective_uid: u32) -> bool {
    owner_uid == effective_uid
}

#[cfg(unix)]
fn unix_mode(metadata: &fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(metadata.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn unix_mode(_metadata: &fs::Metadata) -> Option<u32> {
    None
}

fn format_mode(mode: u32) -> String {
    format!("{mode:04o}")
}
