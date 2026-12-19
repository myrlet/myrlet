//! Target `hub.lock` acquisition and ownership normalization.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

use super::fsops::{chown_fd, open_new_or_existing_lock, DirHandle};
use super::RestoreError;

pub(super) const HUB_LOCK_NAME: &str = "hub.lock";

pub(super) struct TargetLock {
    _file: File,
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
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(RestoreError::Lock(
                "target hub.lock is accessible by group or others".into(),
            ));
        }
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
        if metadata.uid() != uid || metadata.gid() != gid {
            chown_fd(&file, uid, gid)?;
        }
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(format!("{}\n", std::process::id()).as_bytes())?;
        Ok(Self { _file: file })
    }
}
