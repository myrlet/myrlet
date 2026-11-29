//! Exclusive single-instance OS file locks (`storage.md`): one Hub or Worker per data root.
//!
//! The lock is a non-blocking `flock` on an owner-only, symlink-free file held for the
//! process lifetime; the kernel releases it on any exit, so stale files need no cleanup.

#![cfg(unix)]

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use crate::paths::{ensure_private_dir, PathError};

const LOCK_MODE: u32 = 0o600;

/// Failure to take an exclusive single-instance lock.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("another process {holder} holds {path:?}", holder = describe_holder(pid))]
    Held { path: PathBuf, pid: Option<u32> },
    #[error("cannot lock {path:?}: {source}")]
    Path { path: PathBuf, source: PathError },
    #[error("I/O error at {path:?}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

/// A held lock. The open descriptor **is** the lock: closing it releases the `flock`.
#[derive(Debug)]
pub struct SingleInstanceLock {
    _file: File,
}

impl SingleInstanceLock {
    /// Take the exclusive, non-blocking lock at `path`, or name its holder.
    ///
    /// The parent directory is created `0700`/verified first; the lock file is opened
    /// `O_NOFOLLOW` as `0600` and must already be owner-only, so a symlink or a permissive
    /// file fails closed instead of being shared or rewritten.
    pub fn acquire(path: &Path) -> Result<Self, LockError> {
        let parent = path.parent().ok_or_else(|| LockError::Path {
            path: path.to_path_buf(),
            source: PathError::NotDirectory,
        })?;
        ensure_private_dir(parent).map_err(|source| LockError::Path {
            path: path.to_path_buf(),
            source,
        })?;

        let mut file = open_lock_file(path)?;
        match lock_exclusive(&file) {
            Ok(()) => {}
            Err(error) if would_block(&error) => {
                return Err(LockError::Held {
                    path: path.to_path_buf(),
                    pid: read_pid(&mut file),
                });
            }
            Err(source) => {
                return Err(LockError::Io {
                    path: path.to_path_buf(),
                    source,
                });
            }
        }
        file.set_len(0)
            .and_then(|()| file.write_all(format!("{}\n", std::process::id()).as_bytes()))
            .map_err(|source| LockError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        Ok(Self { _file: file })
    }
}

fn open_lock_file(path: &Path) -> Result<File, LockError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(LOCK_MODE)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|source| open_error(path, source))?;
    let metadata = file.metadata().map_err(|source| LockError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if !metadata.is_file() {
        return Err(LockError::Path {
            path: path.to_path_buf(),
            source: PathError::NotRegularFile,
        });
    }
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(LockError::Path {
            path: path.to_path_buf(),
            source: PathError::PermissiveMode {
                path: path.to_path_buf(),
                mode,
            },
        });
    }
    Ok(file)
}

/// `O_NOFOLLOW` reports a symlink as `ELOOP`; normalize it to the path rule it stands for.
fn open_error(path: &Path, source: std::io::Error) -> LockError {
    if source.raw_os_error() == Some(libc::ELOOP) {
        return LockError::Path {
            path: path.to_path_buf(),
            source: PathError::Symlink,
        };
    }
    LockError::Io {
        path: path.to_path_buf(),
        source,
    }
}

fn lock_exclusive(file: &File) -> std::io::Result<()> {
    // SAFETY: `flock` takes a descriptor and a flag mask; it dereferences no pointers.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn would_block(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(code) if code == libc::EWOULDBLOCK || code == libc::EAGAIN)
}

/// Best-effort holder PID: a failed acquire may race its holder's own write.
fn read_pid(file: &mut File) -> Option<u32> {
    let mut text = String::new();
    file.take(32).read_to_string(&mut text).ok()?;
    text.trim().parse().ok()
}

fn describe_holder(pid: &Option<u32>) -> String {
    pid.map_or_else(|| "(pid unknown)".to_owned(), |pid| format!("(pid {pid})"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn lock_path() -> (tempfile::TempDir, PathBuf) {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("hub").join("hub.lock");
        (directory, path)
    }

    #[test]
    fn second_acquire_reports_the_holder_and_drop_releases() {
        let (_directory, path) = lock_path();
        let first = SingleInstanceLock::acquire(&path).expect("first acquire");
        match SingleInstanceLock::acquire(&path) {
            Err(LockError::Held { pid, .. }) => assert_eq!(pid, Some(std::process::id())),
            other => panic!("expected Held, got {other:?}"),
        }
        drop(first);
        SingleInstanceLock::acquire(&path).expect("re-acquire after drop");
    }

    #[test]
    fn lock_file_is_private_and_records_the_pid() {
        let (_directory, path) = lock_path();
        let _lock = SingleInstanceLock::acquire(&path).expect("acquire");
        let metadata = fs::metadata(&path).expect("metadata");
        assert_eq!(metadata.permissions().mode() & 0o777, LOCK_MODE);
        assert_eq!(
            fs::read_to_string(&path).expect("read lock"),
            format!("{}\n", std::process::id())
        );
    }

    #[test]
    fn stale_lock_file_is_acquirable_and_overwritten() {
        let (_directory, path) = lock_path();
        ensure_private_dir(path.parent().expect("parent")).expect("parent dir");
        fs::write(&path, format!("{}\n", u32::MAX)).expect("stale lock");
        fs::set_permissions(&path, fs::Permissions::from_mode(LOCK_MODE)).expect("private mode");

        let _lock = SingleInstanceLock::acquire(&path).expect("acquire stale file");
        assert_eq!(
            fs::read_to_string(&path).expect("read lock"),
            format!("{}\n", std::process::id())
        );
    }

    #[test]
    fn symlinked_lock_path_is_rejected() {
        let (_directory, path) = lock_path();
        ensure_private_dir(path.parent().expect("parent")).expect("parent dir");
        let target = path.parent().expect("parent").join("target.lock");
        fs::write(&target, b"").expect("target file");
        fs::set_permissions(&target, fs::Permissions::from_mode(LOCK_MODE)).expect("private mode");
        symlink(&target, &path).expect("symlink");

        match SingleInstanceLock::acquire(&path) {
            Err(LockError::Path {
                source: PathError::Symlink,
                ..
            }) => {}
            other => panic!("expected a rejected symlink, got {other:?}"),
        }
    }
}
