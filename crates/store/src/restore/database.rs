//! Restored database verification against a secure descriptor-derived copy.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use super::fsops::{DirHandle, TempDirHandle};
use super::RestoreError;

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

pub(super) fn verify_staged_database(staging: &DirHandle) -> Result<(), RestoreError> {
    let (base_dir, base_path) = open_verify_base()?;
    let mut verify_temp = TempDirHandle::create(&base_dir, ".myrlet-verify-")?;
    let verify_path = base_path.join(verify_temp.name()).join("hub.sqlite");
    let result = (|| -> Result<(), RestoreError> {
        let mut source = staging.open_file_read(OsStr::new("hub.sqlite"))?;
        let mut destination = verify_temp
            .dir()
            .create_file_new(OsStr::new("hub.sqlite"))?;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = source.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            destination.write_all(&buffer[..read])?;
        }
        destination.sync_all()?;
        verify_database(&verify_path)
    })();
    let cleanup = verify_temp.cleanup();
    match result {
        Err(error) => Err(error),
        Ok(()) => {
            cleanup?;
            Ok(())
        }
    }
}

fn open_verify_base() -> Result<(DirHandle, PathBuf), RestoreError> {
    let candidates = [
        std::env::temp_dir(),
        PathBuf::from("/tmp"),
        PathBuf::from("/var/tmp"),
    ];
    for candidate in candidates {
        let Ok(canonical) = fs::canonicalize(&candidate) else {
            continue;
        };
        let Ok(handle) = DirHandle::open(&canonical) else {
            continue;
        };
        let metadata = handle.metadata()?;
        if !metadata.is_dir() {
            continue;
        }
        // SAFETY: geteuid takes no arguments and only reads the current process credential.
        let euid = unsafe { libc::geteuid() };
        let owner = metadata.uid();
        if owner != 0 && owner != euid {
            continue;
        }
        let mode = metadata.permissions().mode();
        if mode & 0o022 != 0 && mode & 0o1000 == 0 {
            continue;
        }
        return Ok((handle, canonical));
    }
    Err(RestoreError::Io(io::Error::other(
        "no secure temporary directory is available for database verification",
    )))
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
