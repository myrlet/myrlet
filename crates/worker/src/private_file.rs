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
    let dir = File::from(
        open(
            path.parent().ok_or(io::ErrorKind::InvalidInput)?,
            flags | OFlags::DIRECTORY,
            Mode::empty(),
        )
        .map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("task directory could not be opened: {error}"),
            )
        })?,
    );
    if dir.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = File::from(openat(
        &dir,
        path.file_name().ok_or(io::ErrorKind::InvalidInput)?,
        flags | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    if file.metadata()?.permissions().mode() & 0o077 != 0 {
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
    myrlet_protocol::paths::verify_private_file(path).map_err(io::Error::other)?;
    File::open(path)
}

/// Whether two `fstat` readings describe the same file state.
pub(crate) fn unchanged(before: &Metadata, after: &Metadata) -> bool {
    before.len() == after.len() && before.modified().ok() == after.modified().ok()
}
