//! Offline Hub restore (`myrlet restore --local --input <backup.tar.gz> --target <hub-dir>`).
//!
//! Restore runs against a stopped Hub's existing directory. The archive is fully verified
//! against its `manifest.json`, the restored SQLite database is checked read-only before any
//! WAL change, and every privileged target and staging operation is bound to opened directory
//! descriptors. Existing target contents are moved aside while the replacement is installed
//! and restored on failure.

pub(crate) mod archive;
mod database;
mod fsops;
mod lock;

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use archive::extract_and_verify;
use database::verify_staged_database;
use fsops::{DirHandle, TempDirHandle};
use lock::{TargetLock, HUB_LOCK_NAME};

/// Restore-specific failures with operator-safe messages.
#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error("the restore input and target paths must be absolute")]
    RelativePath,
    #[error("the restore target path is not usable: {0}")]
    InvalidTarget(String),
    #[error("the restore target {0:?} is not empty; pass --force to replace its contents")]
    TargetNotEmpty(PathBuf),
    #[error("refusing to restore while the Hub lock is held: {0}")]
    HubLocked(String),
    #[error("the restore target lock could not be checked: {0}")]
    Lock(String),
    #[error("the backup archive is invalid: {0}")]
    InvalidArchive(String),
    #[error("the backup archive contains an unsafe path: {0}")]
    UnsafePath(String),
    #[error("the backup manifest is missing")]
    ManifestMissing,
    #[error("the backup manifest is invalid: {0}")]
    ManifestInvalid(String),
    #[error("the backup manifest format version {0} is not supported")]
    UnsupportedFormat(u32),
    #[error("the archived file {0} does not match the manifest")]
    DigestMismatch(String),
    #[error("the restored Hub database failed verification: {0}")]
    Database(String),
    #[error("I/O error during restore: {0}")]
    Io(#[from] io::Error),
    #[error("path safety error during restore: {0}")]
    Path(#[from] protocol::PathError),
}

impl From<rusqlite::Error> for RestoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.to_string())
    }
}

/// The compact result of one completed restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreSummary {
    pub input: String,
    pub target: String,
    pub files: u32,
    pub bytes: u64,
    pub cleanup_warning: Option<String>,
}

/// Verify and restore `input` into the stopped Hub directory `target`.
pub fn restore_backup(
    input: &Path,
    target: &Path,
    force: bool,
) -> Result<RestoreSummary, RestoreError> {
    let summary = restore_backup_impl(input, target, force, FailPoint::default())?;
    if let Some(warning) = &summary.cleanup_warning {
        use std::io::Write;
        let _ = writeln!(io::stderr(), "warning: {warning}");
    }
    Ok(summary)
}

/// Test-support hook to fail after moving old entries and installing `installed_entries`
/// staged entries, so rollback can be exercised without a production failure switch.
#[cfg(feature = "test-support")]
pub fn restore_backup_with_failure_after(
    input: &Path,
    target: &Path,
    force: bool,
    installed_entries: usize,
) -> Result<RestoreSummary, RestoreError> {
    restore_backup_impl(
        input,
        target,
        force,
        FailPoint {
            after_old_moved: None,
            after_installed: Some(installed_entries),
            ..FailPoint::default()
        },
    )
}

/// Test-support hook to fail after moving `moved_entries` old entries aside.
#[cfg(feature = "test-support")]
pub fn restore_backup_with_old_move_failure_after(
    input: &Path,
    target: &Path,
    force: bool,
    moved_entries: usize,
) -> Result<RestoreSummary, RestoreError> {
    restore_backup_impl(
        input,
        target,
        force,
        FailPoint {
            after_old_moved: Some(moved_entries),
            after_installed: None,
            ..FailPoint::default()
        },
    )
}

#[derive(Clone, Copy, Default)]
struct FailPoint {
    after_old_moved: Option<usize>,
    after_installed: Option<usize>,
    cleanup: bool,
}

fn restore_backup_impl(
    input: &Path,
    target: &Path,
    force: bool,
    fail_point: FailPoint,
) -> Result<RestoreSummary, RestoreError> {
    if !input.is_absolute() || !target.is_absolute() {
        return Err(RestoreError::RelativePath);
    }
    let (target_dir, parent_dir, target_meta) = open_target_chain(target)?;
    if !force && has_non_lock_entries(&target_dir)? {
        return Err(RestoreError::TargetNotEmpty(target.to_path_buf()));
    }
    let lock = TargetLock::acquire(&target_dir, target_meta.uid(), target_meta.gid())?;
    if !force && has_non_lock_entries(&target_dir)? {
        return Err(RestoreError::TargetNotEmpty(target.to_path_buf()));
    }

    let staging = TempDirHandle::create(&parent_dir, ".myrlet-restore-")?;
    let staging_dir = staging.dir();
    let extracted = extract_and_verify(input, staging_dir)?;
    verify_staged_database(staging_dir)?;
    staging_dir.chown_tree(target_meta.uid(), target_meta.gid())?;

    verify_target_identity(target, &target_meta)?;
    lock.verify(&target_dir)?;
    let cleanup_warning = swap_into_target(
        &target_dir,
        staging_dir,
        &parent_dir,
        target,
        force,
        &lock,
        fail_point,
    )?;
    drop(lock);

    Ok(RestoreSummary {
        input: input.to_string_lossy().into_owned(),
        target: target.to_string_lossy().into_owned(),
        files: u32::try_from(extracted.len()).unwrap_or(u32::MAX),
        bytes: extracted.values().map(|file| file.size).sum(),
        cleanup_warning,
    })
}

fn open_target_chain(target: &Path) -> Result<(DirHandle, DirHandle, fs::Metadata), RestoreError> {
    if !target.is_absolute() {
        return Err(RestoreError::RelativePath);
    }
    let raw = target.as_os_str().as_bytes();
    if raw.ends_with(b"/") || raw.ends_with(b"/.") {
        return Err(RestoreError::InvalidTarget(
            "the target must not end with a trailing separator or `.` component".into(),
        ));
    }
    let mut names: Vec<OsString> = Vec::new();
    let mut components = target.components();
    match components.next() {
        Some(Component::RootDir) => {}
        _ => {
            return Err(RestoreError::InvalidTarget(
                "the target must be an absolute directory path".into(),
            ))
        }
    }
    for component in components {
        match component {
            Component::Normal(part) => names.push(part.to_os_string()),
            _ => {
                return Err(RestoreError::InvalidTarget(
                    "the target must not contain `.` or `..` components".into(),
                ))
            }
        }
    }
    if names.is_empty() {
        return Err(RestoreError::InvalidTarget(
            "the target must name a Hub directory".into(),
        ));
    }
    let root = DirHandle::open(Path::new("/")).map_err(|error| {
        RestoreError::InvalidTarget(format!("cannot open the filesystem root: {error}"))
    })?;
    validate_ancestor(&root.metadata()?, target)?;
    let last_index = names.len() - 1;
    let mut current = root;
    for (index, name) in names.iter().enumerate() {
        let next = current.open_child_dir(name).map_err(|error| {
            RestoreError::InvalidTarget(format!(
                "cannot open target path component {:?} under {}: {error}",
                name,
                target.display()
            ))
        })?;
        let metadata = next.metadata()?;
        if index == last_index {
            let mode = metadata.permissions().mode();
            if mode & 0o077 != 0 || mode & 0o700 != 0o700 {
                return Err(RestoreError::InvalidTarget(
                    "the target directory must be private (mode 0700)".into(),
                ));
            }
            // The target owner is honored only when the ancestor chain was trusted above;
            // this keeps the documented service-owned target flow while rejecting a target
            // reached through an unprivileged user's directory.
            return Ok((next, current, metadata));
        }
        validate_ancestor(&metadata, target)?;
        current = next;
    }
    unreachable!("a target with at least one normal component returns from the loop")
}

fn validate_ancestor(metadata: &fs::Metadata, target: &Path) -> Result<(), RestoreError> {
    if !metadata.is_dir() {
        return Err(RestoreError::InvalidTarget(format!(
            "an ancestor of {} is not a directory",
            target.display()
        )));
    }
    // SAFETY: geteuid takes no arguments and only reads the current process credential.
    let euid = unsafe { libc::geteuid() };
    let owner = metadata.uid();
    if owner != 0 && owner != euid {
        return Err(RestoreError::InvalidTarget(format!(
            "an ancestor of {} is owned by an untrusted user",
            target.display()
        )));
    }
    let mode = metadata.permissions().mode();
    let sticky = mode & 0o1000 != 0;
    if sticky && owner != 0 {
        return Err(RestoreError::InvalidTarget(format!(
            "a sticky ancestor of {} must be owned by root",
            target.display()
        )));
    }
    // A root-owned sticky shared ancestor such as /tmp is trusted; any other ancestor that
    // group or other users can write is not.
    if mode & 0o022 != 0 && !sticky {
        return Err(RestoreError::InvalidTarget(format!(
            "an ancestor of {} is writable by non-owner users",
            target.display()
        )));
    }
    Ok(())
}

fn verify_target_identity(target: &Path, expected: &fs::Metadata) -> Result<(), RestoreError> {
    let current = fs::symlink_metadata(target).map_err(|error| {
        RestoreError::InvalidTarget(format!(
            "cannot re-check target {}: {error}",
            target.display()
        ))
    })?;
    if current.file_type().is_symlink()
        || !current.is_dir()
        || current.dev() != expected.dev()
        || current.ino() != expected.ino()
    {
        return Err(RestoreError::InvalidTarget(
            "the target directory changed during restore".into(),
        ));
    }
    Ok(())
}

fn has_non_lock_entries(target: &DirHandle) -> Result<bool, RestoreError> {
    Ok(target
        .read_names()?
        .iter()
        .any(|name| name != HUB_LOCK_NAME))
}

fn swap_into_target(
    target_dir: &DirHandle,
    staging_dir: &DirHandle,
    parent: &DirHandle,
    target_path: &Path,
    force: bool,
    lock: &TargetLock,
    fail_point: FailPoint,
) -> Result<Option<String>, RestoreError> {
    let mut backup_temp = TempDirHandle::create(parent, ".myrlet-restore-backup-")?;
    let backup_dir = backup_temp.dir();
    // Persist the backup directory name before moving old target entries into it.
    parent.sync_all()?;
    let mut installed: Vec<OsString> = Vec::new();

    let result = (|| -> Result<(), RestoreError> {
        lock.verify(target_dir)?;
        let target_names = target_dir.read_names()?;
        if !force && target_names.iter().any(|name| name != HUB_LOCK_NAME) {
            return Err(RestoreError::TargetNotEmpty(target_path.to_path_buf()));
        }
        let mut moved_old = 0;
        for name in target_names {
            if name == HUB_LOCK_NAME {
                continue;
            }
            target_dir.rename_to(&name, backup_dir)?;
            moved_old += 1;
            if fail_point.after_old_moved == Some(moved_old) {
                return Err(injected_failure());
            }
        }
        backup_dir.sync_all()?;
        target_dir.sync_all()?;
        if fail_point.after_installed == Some(0) {
            return Err(injected_failure());
        }
        lock.verify(target_dir)?;
        if !force && has_non_lock_entries(target_dir)? {
            return Err(RestoreError::TargetNotEmpty(target_path.to_path_buf()));
        }
        for name in staging_dir.read_names()? {
            if !force {
                match target_dir.entry_stat(&name) {
                    Ok(_) => return Err(RestoreError::TargetNotEmpty(target_path.to_path_buf())),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
            staging_dir.rename_to(&name, target_dir)?;
            installed.push(name);
            if fail_point.after_installed == Some(installed.len()) {
                return Err(injected_failure());
            }
        }
        target_dir.sync_all()?;
        Ok(())
    })();

    if let Err(error) = result {
        return match rollback_swap(target_dir, backup_dir, &installed) {
            Ok(()) => Err(error),
            Err(rollback_error) => {
                let name = backup_temp.preserve();
                Err(RestoreError::Io(io::Error::other(format!(
                    "{error}; rollback failed ({rollback_error}); old target entries remain under {}",
                    target_path
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join(&name)
                        .display()
                ))))
            }
        };
    }
    let cleanup = if fail_point.cleanup {
        Err(io::Error::other("injected cleanup failure"))
    } else {
        backup_temp.cleanup()
    };
    Ok(cleanup.err().map(|error| {
        let path = target_path.with_file_name(backup_temp.preserve());
        format!(
            "restore committed; could not finish removing old entries under {}: {error}",
            path.display()
        )
    }))
}

#[test]
fn cleanup_failure_preserves_old_entries_after_commit() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source");
    let target = root.path().join("target");
    let input = root.path().join("backup.tar.gz");
    drop(crate::HubStore::open(&source.join("hub.sqlite")).unwrap());
    crate::backup::create_backup(&source, &input, 1).unwrap();
    protocol::ensure_private_dir(&target).unwrap();
    fs::write(target.join("old"), b"old").unwrap();
    let summary = restore_backup_impl(
        &input,
        &target,
        true,
        FailPoint {
            cleanup: true,
            ..FailPoint::default()
        },
    )
    .unwrap();
    assert!(target.join("hub.sqlite").exists());
    assert!(!target.join("old").exists());
    let backup = fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.join("old").exists())
        .unwrap();
    assert!(summary
        .cleanup_warning
        .unwrap()
        .contains(backup.to_str().unwrap()));
}

fn rollback_swap(
    target_dir: &DirHandle,
    backup_dir: &DirHandle,
    installed: &[OsString],
) -> io::Result<()> {
    let mut first_error = None;
    for name in installed.iter().rev() {
        if let Err(error) = target_dir.remove_entry_recursive(name) {
            if error.kind() != io::ErrorKind::NotFound && first_error.is_none() {
                first_error = Some(error);
            }
        }
    }
    for name in backup_dir.read_names()? {
        if let Err(error) = backup_dir.rename_to(&name, target_dir) {
            first_error.get_or_insert(error);
        }
    }
    target_dir.sync_all()?;
    backup_dir.sync_all()?;
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn injected_failure() -> RestoreError {
    RestoreError::Io(io::Error::other("injected restore install failure"))
}

#[test]
fn replacing_an_ancestor_invalidates_the_verified_target() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let parent = root.path().join("parent");
    let target = parent.join("target");
    fs::create_dir_all(&target)?;
    let expected = fs::metadata(&target)?;
    fs::rename(&parent, root.path().join("previous"))?;
    fs::create_dir_all(&target)?;
    assert!(matches!(
        verify_target_identity(&target, &expected),
        Err(RestoreError::InvalidTarget(_))
    ));
    Ok(())
}
