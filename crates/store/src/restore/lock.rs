//! Target `hub.lock` acquisition and ownership normalization.

use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

use super::fsops::{chown_fd, open_new_or_existing_lock, DirHandle};
use super::RestoreError;

pub(super) const HUB_LOCK_NAME: &str = "hub.lock";

pub(super) struct TargetLock {
    file: File,
}

impl TargetLock {
    pub(super) fn acquire(target: &DirHandle, uid: u32, gid: u32) -> Result<Self, RestoreError> {
        let mut file = open_new_or_existing_lock(target, HUB_LOCK_NAME).map_err(|error| {
            RestoreError::Lock(format!("cannot open target {HUB_LOCK_NAME}: {error}"))
        })?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(RestoreError::Lock(
                "target hub.lock is not a regular file".into(),
            ));
        }
        let mode = metadata.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(RestoreError::Lock(
                "target hub.lock is accessible by group or others".into(),
            ));
        }
        if mode & 0o600 != 0o600 {
            return Err(RestoreError::Lock(
                "target hub.lock must be readable and writable by its owner".into(),
            ));
        }
        if metadata.nlink() != 1 {
            return Err(RestoreError::Lock(
                "target hub.lock has multiple hard links".into(),
            ));
        }
        verify_lock_entry(target, &metadata)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                let mut text = String::new();
                let _ = file.read_to_string(&mut text);
                let message = match text.trim().parse::<u32>() {
                    Ok(pid) => format!("target hub.lock is held by process {pid}"),
                    Err(_) => "target hub.lock is held by another process".into(),
                };
                return Err(RestoreError::HubLocked(message));
            }
            Err(std::fs::TryLockError::Error(error)) => {
                return Err(RestoreError::Lock(format!(
                    "target hub.lock could not be acquired: {error}"
                )));
            }
        }
        let mut lock = Self { file };
        lock.write_pid(target, uid, gid)?;
        Ok(lock)
    }

    fn write_pid(&mut self, target: &DirHandle, uid: u32, gid: u32) -> Result<(), RestoreError> {
        // The directory entry could have changed between open and acquiring the lock.
        self.verify(target)?;
        let metadata = self.file.metadata()?;
        if metadata.uid() != uid || metadata.gid() != gid {
            chown_fd(&self.file, uid, gid)?;
        }
        self.file.set_len(0)?;
        self.file.seek(SeekFrom::Start(0))?;
        writeln!(self.file, "{}", std::process::id())?;
        self.verify(target)
    }

    pub(super) fn verify(&self, target: &DirHandle) -> Result<(), RestoreError> {
        let metadata = self.file.metadata()?;
        if metadata.nlink() != 1 {
            return Err(RestoreError::Lock(
                "target hub.lock gained a hard link during restore".into(),
            ));
        }
        verify_lock_entry(target, &metadata)
    }
}

fn verify_lock_entry(target: &DirHandle, metadata: &Metadata) -> Result<(), RestoreError> {
    let entry = target
        .entry_stat(OsStr::new(HUB_LOCK_NAME))
        .map_err(|error| {
            RestoreError::Lock(format!("cannot re-check target {HUB_LOCK_NAME}: {error}"))
        })?;
    if entry.is_dir
        || entry.dev != metadata.dev()
        || entry.ino != metadata.ino()
        || entry.nlink != 1
    {
        return Err(RestoreError::Lock(
            "target hub.lock changed during restore".into(),
        ));
    }
    Ok(())
}

#[test]
fn replaced_lock_is_rejected_before_writing_the_pid() {
    let root = tempfile::tempdir().unwrap();
    let target = DirHandle::open(root.path()).unwrap();
    let path = root.path().join(HUB_LOCK_NAME);
    let mut file = open_new_or_existing_lock(&target, HUB_LOCK_NAME).unwrap();
    file.write_all(b"preserve").unwrap();
    file.try_lock().unwrap();
    let old = root.path().join("previous");
    std::fs::rename(&path, &old).unwrap();
    std::fs::write(&path, b"replacement").unwrap();
    let meta = file.metadata().unwrap();
    let mut lock = TargetLock { file };
    assert!(lock.write_pid(&target, meta.uid(), meta.gid()).is_err());
    assert_eq!(std::fs::read(old).unwrap(), b"preserve");
    assert_eq!(std::fs::read(path).unwrap(), b"replacement");
}
