//! Offline Hub restore (`myrlet restore --local --input <backup.tar.gz> --target <hub-dir>`).
//!
//! Restore runs against a stopped Hub's existing directory. The archive is fully verified
//! against its `manifest.json`, the restored SQLite database is checked read-only before any
//! WAL change, and every privileged target operation is bound to one opened directory handle.
//! Existing target contents are moved aside while the replacement is installed and restored
//! on failure.

mod archive;
mod fsops;
mod lock;

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use archive::extract_and_verify;
use fsops::DirHandle;
use lock::TargetLock;

use rusqlite::{Connection, OpenFlags};

const REQUIRED_TABLES: &[&str] = &[
    "admin_credentials",
    "capabilities",
    "document_revisions",
    "documents",
    "enrollment_codes",
    "hub_settings",
    "idempotency_keys",
    "inbox_answers",
    "messages",
    "prompts",
    "roles",
    "schedule_occurrences",
    "schedules",
    "space_worker_grants",
    "spaces",
    "task_activity",
    "task_archives",
    "task_artifacts",
    "task_claims",
    "task_dependencies",
    "task_links",
    "task_rounds",
    "tasks",
    "web_admin_sessions",
    "workers",
];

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
}

/// Verify and restore `input` into the stopped Hub directory `target`.
pub fn restore_backup(
    input: &Path,
    target: &Path,
    force: bool,
) -> Result<RestoreSummary, RestoreError> {
    restore_backup_impl(input, target, force, FailPoint::default())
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
        },
    )
}

#[derive(Clone, Copy, Default)]
struct FailPoint {
    after_old_moved: Option<usize>,
    after_installed: Option<usize>,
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
    validate_target_path(target)?;
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| RestoreError::InvalidTarget("target has no parent directory".into()))?;
    let target_dir = open_target(target)?;
    let target_meta = target_dir.metadata()?;
    if !force && has_non_lock_entries(&target_dir)? {
        return Err(RestoreError::TargetNotEmpty(target.to_path_buf()));
    }
    let lock = TargetLock::acquire(&target_dir, target_meta.uid(), target_meta.gid())?;
    if !force && has_non_lock_entries(&target_dir)? {
        return Err(RestoreError::TargetNotEmpty(target.to_path_buf()));
    }

    let staging = {
        tempfile::Builder::new()
            .prefix(".myrlet-restore-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(parent)?
    };
    let extracted = extract_and_verify(input, staging.path())?;
    verify_database(&staging.path().join("hub.sqlite"))?;
    remove_sqlite_sidecars(&staging.path().join("hub.sqlite"))?;
    let staging_dir = DirHandle::open(staging.path())?;
    staging_dir.chown_tree(target_meta.uid(), target_meta.gid())?;

    verify_target_identity(target, &target_meta)?;
    swap_into_target(&target_dir, staging.path(), parent, fail_point)?;
    drop(lock);

    Ok(RestoreSummary {
        input: input.to_string_lossy().into_owned(),
        target: target.to_string_lossy().into_owned(),
        files: u32::try_from(extracted.len()).unwrap_or(u32::MAX),
        bytes: extracted.values().map(|file| file.size).sum(),
    })
}

fn validate_target_path(target: &Path) -> Result<(), RestoreError> {
    if !target.is_absolute() {
        return Err(RestoreError::RelativePath);
    }
    if target
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(RestoreError::InvalidTarget(
            "the target must not contain `..` components".into(),
        ));
    }
    if target.file_name().is_none() {
        return Err(RestoreError::InvalidTarget(
            "the target must name a Hub directory".into(),
        ));
    }
    for ancestor in target.ancestors() {
        let metadata = fs::symlink_metadata(ancestor).map_err(|error| {
            RestoreError::InvalidTarget(format!(
                "the target directory must exist and be accessible: {}: {error}",
                ancestor.display()
            ))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(RestoreError::InvalidTarget(format!(
                "{} must not be a symlink",
                ancestor.display()
            )));
        }
        if !metadata.is_dir() {
            return Err(RestoreError::InvalidTarget(format!(
                "{} must be a directory",
                ancestor.display()
            )));
        }
        let mode = metadata.permissions().mode();
        if mode & 0o022 != 0 && mode & 0o1000 == 0 {
            return Err(RestoreError::InvalidTarget(format!(
                "{} is writable by non-owner users",
                ancestor.display()
            )));
        }
    }
    Ok(())
}

fn open_target(target: &Path) -> Result<DirHandle, RestoreError> {
    let handle = DirHandle::open(target).map_err(|error| {
        RestoreError::InvalidTarget(format!(
            "cannot open target directory {}: {error}",
            target.display()
        ))
    })?;
    let metadata = handle.metadata()?;
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(RestoreError::InvalidTarget(
            "the target directory must be private (mode 0700)".into(),
        ));
    }
    verify_target_identity(target, &metadata)?;
    Ok(handle)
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
        .any(|name| name != lock::HUB_LOCK_NAME))
}

fn swap_into_target(
    target_dir: &DirHandle,
    staging_path: &Path,
    parent: &Path,
    fail_point: FailPoint,
) -> Result<(), RestoreError> {
    let backup_temp = tempfile::Builder::new()
        .prefix(".myrlet-restore-backup-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)?;
    let backup_dir = DirHandle::open(backup_temp.path())?;
    let staging_dir = DirHandle::open(staging_path)?;
    let mut installed = Vec::new();

    let result = (|| -> Result<(), RestoreError> {
        let mut moved_old = 0;
        for name in target_dir.read_names()? {
            if name == lock::HUB_LOCK_NAME {
                continue;
            }
            target_dir.rename_to(&name, &backup_dir, &name)?;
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
        for name in staging_dir.read_names()? {
            staging_dir.rename_to(&name, target_dir, &name)?;
            installed.push(name);
            if fail_point.after_installed == Some(installed.len()) {
                return Err(injected_failure());
            }
        }
        target_dir.sync_all()?;
        Ok(())
    })();

    if let Err(error) = result {
        return match rollback_swap(target_dir, &backup_dir, &installed) {
            Ok(()) => Err(error),
            Err(rollback_error) => {
                let preserved = backup_temp.keep();
                Err(RestoreError::Io(io::Error::other(format!(
                    "{error}; rollback failed ({rollback_error}); old target entries remain at {}",
                    preserved.display()
                ))))
            }
        };
    }
    drop(backup_dir);
    drop(backup_temp);
    Ok(())
}

fn rollback_swap(
    target_dir: &DirHandle,
    backup_dir: &DirHandle,
    installed: &[std::ffi::OsString],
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
        if let Err(error) = backup_dir.rename_to(&name, target_dir, &name) {
            if first_error.is_none() {
                first_error = Some(error);
            }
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

fn verify_database(path: &Path) -> Result<(), RestoreError> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(RestoreError::Database(
            "hub.sqlite is empty or not a regular file".into(),
        ));
    }
    let read_only = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let mut statement = read_only.prepare("PRAGMA integrity_check")?;
    let results: Vec<String> = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if results.len() != 1 || results[0] != "ok" {
        return Err(RestoreError::Database(format!(
            "PRAGMA integrity_check failed: {}",
            results.join("; ")
        )));
    }
    let tables: HashSet<String> = {
        let mut statement = read_only.prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )?;
        let names = statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        names
    };
    for required in REQUIRED_TABLES {
        if !tables.contains(*required) {
            return Err(RestoreError::Database(format!(
                "hub.sqlite is not a Myrlet database: missing table {required}"
            )));
        }
    }
    let has_general: bool = read_only.query_row(
        "SELECT EXISTS(SELECT 1 FROM spaces WHERE id = 'general')",
        [],
        |row| row.get(0),
    )?;
    if !has_general {
        return Err(RestoreError::Database(
            "hub.sqlite is not a Myrlet database: missing general Space".into(),
        ));
    }
    drop(statement);
    drop(read_only);
    remove_sqlite_sidecars(path)?;

    let connection = Connection::open(path)?;
    let mode: String = connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(RestoreError::Database(format!(
            "PRAGMA journal_mode returned {mode:?}, expected wal"
        )));
    }
    let (busy, _log, _checkpointed): (i64, i64, i64) =
        connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    if busy != 0 {
        return Err(RestoreError::Database(
            "PRAGMA wal_checkpoint(TRUNCATE) reported a busy checkpoint".into(),
        ));
    }
    drop(connection);
    remove_sqlite_sidecars(path)?;
    Ok(())
}

fn remove_sqlite_sidecars(database: &Path) -> Result<(), RestoreError> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = database.as_os_str().to_owned();
        sidecar.push(suffix);
        match fs::remove_file(Path::new(&sidecar)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(RestoreError::Io(error)),
        }
    }
    Ok(())
}
