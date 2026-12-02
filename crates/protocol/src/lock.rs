//! Exclusive single-instance OS file locks for the Hub and Worker (`storage.md`).
//!
//! `hub/hub.lock` and `worker/worker.lock` are held for the process lifetime and released
//! by the kernel on any exit, so a second process on the same `MYRLET_HOME` fails closed
//! instead of sharing or corrupting state. The PID inside the file is diagnostics only and
//! is never trusted for logic.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::paths::{
    ensure_private_dir, verify_private_file, verify_private_file_handle, PathError,
};

/// One held single-instance lock; dropping it (or exiting) releases the kernel lock.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

/// Failure to acquire a single-instance lock.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error(transparent)]
    Path(#[from] PathError),
    #[error("{path:?} is already held by process {pid}")]
    HeldBy { path: PathBuf, pid: u32 },
    #[error("{path:?} is already held by another process (holder PID not recorded)")]
    Held { path: PathBuf },
    #[error("I/O error at {path:?}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl InstanceLock {
    /// Take the exclusive non-blocking lock at `path`, creating the private parent and a
    /// `0600` lock file when absent. A held lock fails closed naming the recorded PID.
    pub fn acquire(path: &Path) -> Result<Self, LockError> {
        let parent = path.parent().ok_or_else(|| PathError::NotDirectory {
            path: path.to_path_buf(),
        })?;
        ensure_private_dir(parent)?;
        verify_private_file(path)?;

        let mut file = open_private(path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(held_error(path, &mut file)),
            Err(TryLockError::Error(source)) => return Err(io_error(path, source)),
        }
        record_pid(&mut file, path)?;
        Ok(Self { _file: file })
    }
}

/// Open (never truncating) a private lock file, creating it `0600` when absent. The opened
/// handle is re-verified so the lock is held on the file that passed the checks.
fn open_private(path: &Path) -> Result<File, LockError> {
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    let file = options
        .open(path)
        .map_err(|source| io_error(path, source))?;
    verify_private_file_handle(path, &file)?;
    Ok(file)
}

/// Replace the diagnostic PID so the next failed acquire can name this holder.
fn record_pid(file: &mut File, path: &Path) -> Result<(), LockError> {
    let pid = std::process::id();
    file.set_len(0).map_err(|source| io_error(path, source))?;
    file.seek(SeekFrom::Start(0))
        .map_err(|source| io_error(path, source))?;
    file.write_all(format!("{pid}\n").as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|source| io_error(path, source))
}

/// Build the diagnostic error, reading the holder PID only if the file names one.
fn held_error(path: &Path, file: &mut File) -> LockError {
    let mut text = String::new();
    match file
        .take(32)
        .read_to_string(&mut text)
        .ok()
        .and_then(|_| text.trim().parse::<u32>().ok())
    {
        Some(pid) => LockError::HeldBy {
            path: path.to_path_buf(),
            pid,
        },
        None => LockError::Held {
            path: path.to_path_buf(),
        },
    }
}

fn io_error(path: &Path, source: std::io::Error) -> LockError {
    LockError::Io {
        path: path.to_path_buf(),
        source,
    }
}
