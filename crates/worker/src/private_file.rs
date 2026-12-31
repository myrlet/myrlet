//! Shared read-only open of a Harness-owned file inside its private Task directory.

use std::fs::{File, Metadata};
use std::io;
use std::path::Path;

/// Open one already-private file for reading without following a final symlink.
///
/// On Unix the parent directory is opened first with `O_DIRECTORY` and the file with
/// `openat(O_NOFOLLOW)`, so a swapped parent cannot redirect the read. A directory-open
/// failure is reported as `InvalidInput`, never `NotFound`: only the file's own open may
/// classify the reading as absent.
#[cfg(unix)]
pub(crate) fn open_private_readonly(path: &Path) -> io::Result<File> {
    use rustix::fs::{open, openat, Mode, OFlags};
    use std::os::unix::fs::PermissionsExt;

    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    // A nested Progress file adds two components controlled by the execution.
    // Pin each directory with openat so replacing rounds/ cannot redirect the read.
    let round_root = parent
        .parent()
        .filter(|p| p.ends_with("rounds") && path.ends_with("progress.json"));
    let root = match round_root {
        Some(rounds) => rounds.parent().ok_or(io::ErrorKind::InvalidInput)?,
        None => parent,
    };
    let mut dir = File::from(
        open(root, flags | OFlags::DIRECTORY, Mode::empty()).map_err(|error| {
            // A missing directory is distinct from an absent capture. Preserve other
            // OS errors so recovery can distinguish invalid paths from transient I/O.
            if error == rustix::io::Errno::NOENT {
                io::Error::new(io::ErrorKind::InvalidInput, "task directory missing")
            } else {
                error.into()
            }
        })?,
    );
    if dir.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    for component in parent
        .strip_prefix(root)
        .map_err(io::Error::other)?
        .components()
    {
        if !matches!(component, std::path::Component::Normal(_)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        dir = File::from(openat(
            &dir,
            component.as_os_str(),
            flags | OFlags::DIRECTORY,
            Mode::empty(),
        )?);
        if dir.metadata()?.permissions().mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    let file = File::from(openat(
        &dir,
        path.file_name().ok_or(io::ErrorKind::InvalidInput)?,
        flags | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "private read path is not a regular file",
        ));
    }
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

#[cfg(not(unix))]
pub(crate) fn open_private_readonly(path: &Path) -> io::Result<File> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::metadata(parent).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("task directory could not be opened: {error}"),
        )
    })?;
    protocol::verify_private_file(path).map_err(io::Error::other)?;
    File::open(path)
}

/// Whether two `fstat` readings describe the same file state.
pub(crate) fn unchanged(before: &Metadata, after: &Metadata) -> bool {
    before.len() == after.len() && before.modified().ok() == after.modified().ok()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    #[test]
    fn a_replaced_rounds_parent_cannot_redirect_a_progress_read() {
        let temp = tempfile::tempdir().unwrap();
        let task = temp.path().join("task");
        let other = temp.path().join("unrelated");
        for dir in [&task, &other, &other.join("1")] {
            protocol::ensure_private_dir(dir).unwrap();
        }
        protocol::write_private_file_atomic(&other.join("1/progress.json"), b"{}").unwrap();
        std::os::unix::fs::symlink(&other, task.join("rounds")).unwrap();
        assert!(open_private_readonly(&task.join("rounds/1/progress.json")).is_err());
    }
}
