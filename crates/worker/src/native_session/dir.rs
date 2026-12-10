//! Directory traversal for the resolver: fd-relative, no-follow, and incremental.
//!
//! On Unix the configured root is opened once and every descendant is opened relative to a
//! directory descriptor with `O_NOFOLLOW`; entries are read one at a time so the caller's
//! budget bounds the actual filesystem work and memory. On other targets the same operations
//! use `std::fs`, without the descriptor guarantees.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use super::SessionIoError;

/// A directory operation could not be completed, so search completeness is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Incomplete;

/// What one directory entry is, as far as the search needs to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryKind {
    File,
    Dir,
    Symlink,
    /// A FIFO, socket, device, or a filesystem that did not report a type.
    Unknown,
}

/// One enumerated entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    pub name: String,
    pub kind: EntryKind,
}

/// The result of attempting to open one candidate name as a Session file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenedFile {
    /// An openable regular file.
    Regular,
    /// A directory, symlink, FIFO, device, or other non-regular entry.
    NotRegular,
}

/// Why a candidate could not be opened as a regular file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenFileError {
    /// The entry disappeared between enumeration and opening.
    Vanished,
    /// The entry exists but cannot be opened.
    Unreadable(SessionIoError),
}

/// One opened directory.
pub(super) struct Dir {
    path: PathBuf,
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
}

impl Dir {
    /// Open the configured root and confirm it is a real directory.
    pub(super) fn open_root(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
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
        #[cfg(not(unix))]
        {
            let canonical = path.canonicalize()?;
            if !std::fs::metadata(&canonical)?.is_dir() {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            Ok(Self { path: canonical })
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Open one child directory. `None` means the entry is missing, a symlink, or not a
    /// directory; it is never followed.
    pub(super) fn open_child(&self, name: &OsStr) -> Result<Option<Self>, Incomplete> {
        #[cfg(unix)]
        {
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
        #[cfg(not(unix))]
        {
            let path = self.path.join(name);
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.file_type().is_dir() => Ok(Some(Self { path })),
                Ok(_) => Ok(None),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(_) => Err(Incomplete),
            }
        }
    }

    /// Begin enumerating this directory one entry at a time.
    pub(super) fn enumerate(&self) -> Result<Enumerator, Incomplete> {
        #[cfg(unix)]
        {
            use rustix::fs::Dir as RustixDir;
            let dir = RustixDir::read_from(&self.fd).map_err(|_| Incomplete)?;
            Ok(Enumerator {
                inner: Inner::Unix(dir),
            })
        }
        #[cfg(not(unix))]
        {
            let read = std::fs::read_dir(&self.path).map_err(|_| Incomplete)?;
            Ok(Enumerator {
                inner: Inner::Portable(read),
            })
        }
    }

    /// Try to open `name` as a regular file, without following a symlink and without
    /// blocking on a FIFO. Its contents are never read.
    pub(super) fn open_file(&self, name: &OsStr) -> Result<OpenedFile, OpenFileError> {
        #[cfg(unix)]
        {
            use rustix::fs::{openat, Mode, OFlags};
            use rustix::io::Errno;
            match openat(
                &self.fd,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(fd) => {
                    let file = File::from(fd);
                    match file.metadata() {
                        Ok(metadata) if metadata.is_file() => Ok(OpenedFile::Regular),
                        Ok(_) => Ok(OpenedFile::NotRegular),
                        Err(_) => Err(OpenFileError::Unreadable(SessionIoError::Other)),
                    }
                }
                Err(Errno::NOENT) => Err(OpenFileError::Vanished),
                Err(Errno::LOOP) | Err(Errno::NOTDIR) => Ok(OpenedFile::NotRegular),
                Err(Errno::PERM) | Err(Errno::ACCESS) => {
                    Err(OpenFileError::Unreadable(SessionIoError::PermissionDenied))
                }
                Err(_) => Err(OpenFileError::Unreadable(SessionIoError::Other)),
            }
        }
        #[cfg(not(unix))]
        {
            let path = self.path.join(name);
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.file_type().is_file() => match File::open(path) {
                    Ok(_) => Ok(OpenedFile::Regular),
                    Err(error) => Err(OpenFileError::Unreadable(SessionIoError::from_io(&error))),
                },
                Ok(_) => Ok(OpenedFile::NotRegular),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    Err(OpenFileError::Vanished)
                }
                Err(error) => Err(OpenFileError::Unreadable(SessionIoError::from_io(&error))),
            }
        }
    }
}

/// Incremental directory enumeration. `.` and `..` are skipped; every other entry is
/// returned once, until the directory is exhausted or an error occurs.
pub(super) struct Enumerator {
    inner: Inner,
}

enum Inner {
    #[cfg(unix)]
    Unix(rustix::fs::Dir),
    #[cfg(not(unix))]
    Portable(std::fs::ReadDir),
}

impl Enumerator {
    /// The next entry, or `None` when the directory is exhausted.
    pub(super) fn next(&mut self) -> Option<Result<Entry, Incomplete>> {
        loop {
            let entry = match &mut self.inner {
                #[cfg(unix)]
                Inner::Unix(dir) => match dir.read()? {
                    Ok(entry) => {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        if name == "." || name == ".." {
                            continue;
                        }
                        Entry {
                            name,
                            kind: unix_kind(entry.file_type()),
                        }
                    }
                    Err(_) => return Some(Err(Incomplete)),
                },
                #[cfg(not(unix))]
                Inner::Portable(read) => {
                    let entry = read.next()?;
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(_) => return Some(Err(Incomplete)),
                    };
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name == "." || name == ".." {
                        continue;
                    }
                    let kind = match entry.file_type() {
                        Ok(file_type) if file_type.is_file() => EntryKind::File,
                        Ok(file_type) if file_type.is_dir() => EntryKind::Dir,
                        Ok(file_type) if file_type.is_symlink() => EntryKind::Symlink,
                        Ok(_) => EntryKind::Unknown,
                        Err(_) => return Some(Err(Incomplete)),
                    };
                    Entry { name, kind }
                }
            };
            return Some(Ok(entry));
        }
    }
}

#[cfg(unix)]
fn unix_kind(file_type: rustix::fs::FileType) -> EntryKind {
    use rustix::fs::FileType;
    match file_type {
        FileType::RegularFile => EntryKind::File,
        FileType::Directory => EntryKind::Dir,
        FileType::Symlink => EntryKind::Symlink,
        FileType::Unknown => EntryKind::Unknown,
        _ => EntryKind::Unknown,
    }
}

#[cfg(unix)]
fn errno_to_io(error: rustix::io::Errno) -> io::Error {
    io::Error::from_raw_os_error(error.raw_os_error())
}
