//! fd-relative, no-follow directory access for one Session resolution.
//!
//! The configured root is opened once and every descendant and candidate file is opened
//! relative to an open directory descriptor with `O_NOFOLLOW`, so a path is never reopened by
//! name. Entries are read one at a time; the caller's budget bounds enumeration. Unix is the
//! only supported Worker platform (the Worker is launched in Linux containers or on macOS).

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use super::SessionIoError;

/// A directory could not be enumerated to completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Incomplete;

/// What one candidate name turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Opened {
    /// An openable regular file.
    Regular,
    /// A directory, symlink, FIFO, socket, device, or other non-regular entry.
    NotRegular,
    /// Nothing at this name. Whether that is a completed negative or an unproven one
    /// depends on where the name came from; the caller decides.
    Missing,
    /// A regular file that exists but cannot be opened.
    Unreadable(SessionIoError),
}

/// One opened directory.
pub(super) struct Dir {
    path: PathBuf,
    fd: std::os::fd::OwnedFd,
}

impl Dir {
    /// Open the configured root and confirm it is a real directory.
    pub(super) fn open_root(path: &Path) -> io::Result<Self> {
        use rustix::fs::{open, Mode, OFlags};
        let canonical = path.canonicalize()?;
        let fd = open(
            &canonical,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(errno_to_io)?;
        Ok(Self {
            path: canonical,
            fd,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Open one child directory. `None` means missing, a symlink, or not a directory; it is
    /// never followed.
    pub(super) fn open_child(&self, name: &OsStr) -> Result<Option<Self>, Incomplete> {
        use rustix::fs::{openat, Mode, OFlags};
        use rustix::io::Errno;
        match openat(
            &self.fd,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => Ok(Some(Self {
                path: self.path.join(name),
                fd,
            })),
            Err(Errno::NOENT) | Err(Errno::NOTDIR) | Err(Errno::LOOP) => Ok(None),
            Err(_) => Err(Incomplete),
        }
    }

    /// Begin enumerating this directory one entry at a time.
    pub(super) fn enumerate(&self) -> Result<Enumerator, Incomplete> {
        use rustix::fs::Dir as RustixDir;
        RustixDir::read_from(&self.fd)
            .map(Enumerator)
            .map_err(|_| Incomplete)
    }

    /// Try `name` as a regular file, without following a symlink or blocking on a FIFO. Its
    /// contents are never read.
    ///
    /// The entry type is established first with a no-follow `stat`, so a socket, FIFO,
    /// directory, symlink, or device is rejected as [`Opened::NotRegular`] instead of being
    /// opened (or mistaken for an unreadable regular candidate). Only a proven regular file
    /// is opened.
    pub(super) fn open_file(&self, name: &OsStr) -> Result<Opened, Incomplete> {
        use rustix::fs::{openat, statat, AtFlags, FileType, Mode, OFlags};
        use rustix::io::Errno;
        match statat(&self.fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => {
                if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                    return Ok(Opened::NotRegular);
                }
            }
            // Nothing at this name: the caller decides whether absence proves the search.
            Err(Errno::NOENT) => return Ok(Opened::Missing),
            // The type cannot be established, so completeness can no longer be proven.
            Err(_) => return Err(Incomplete),
        }
        match openat(
            &self.fd,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => {
                // Re-check the opened descriptor: a replacement between the type check and
                // this open must not promote a non-regular entry to a Session.
                let file = File::from(fd);
                match file.metadata() {
                    Ok(metadata) if metadata.is_file() => Ok(Opened::Regular),
                    Ok(_) => Ok(Opened::NotRegular),
                    Err(_) => Ok(Opened::Unreadable(SessionIoError::Other)),
                }
            }
            Err(Errno::NOENT) => Ok(Opened::Missing),
            Err(Errno::LOOP) | Err(Errno::NOTDIR) => Ok(Opened::NotRegular),
            Err(Errno::PERM) | Err(Errno::ACCESS) => {
                Ok(Opened::Unreadable(SessionIoError::PermissionDenied))
            }
            Err(_) => Ok(Opened::Unreadable(SessionIoError::Other)),
        }
    }
}

/// Incremental directory enumeration. `.` and `..` are skipped; names are returned in the
/// filesystem's order.
pub(super) struct Enumerator(rustix::fs::Dir);

impl Enumerator {
    /// The next entry name, or `None` when the directory is exhausted.
    pub(super) fn next(&mut self) -> Option<Result<String, Incomplete>> {
        loop {
            match self.0.read()? {
                Ok(entry) => {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name != "." && name != ".." {
                        return Some(Ok(name));
                    }
                }
                Err(_) => return Some(Err(Incomplete)),
            }
        }
    }
}

fn errno_to_io(error: rustix::io::Errno) -> io::Error {
    io::Error::from_raw_os_error(error.raw_os_error())
}
