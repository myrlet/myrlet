//! Private archive-file layout, atomic installation, legacy BLOB cutover, and retention.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use protocol::{ensure_private_dir, verify_private_dir, verify_private_file, TaskId};
use rusqlite::{params, Connection, OptionalExtension};
use tempfile::TempPath;

use super::ArchiveFile;
use crate::error::{stored_id, StoreError};

const LEGACY_COLUMNS: &[&str] = &[
    "task_id",
    "data",
    "raw_length",
    "raw_sha256",
    "confirmed_at_ms",
];

/// `hub/archives/<taskId>.gz`: the one canonical relative storage name for a Task archive.
pub(super) fn relative_name(task_id: &TaskId) -> String {
    format!("{}.gz", task_id.as_str())
}

pub(super) fn final_path(root: &Path, task_id: &TaskId) -> PathBuf {
    root.join(relative_name(task_id))
}

fn io_error(path: &Path, source: std::io::Error) -> StoreError {
    StoreError::Path(protocol::PathError::Io {
        path: path.to_path_buf(),
        source,
    })
}

pub(super) fn sync_dir(path: &Path) -> Result<(), StoreError> {
    fs::File::open(path)
        .and_then(|handle| handle.sync_all())
        .map_err(|source| io_error(path, source))
}

pub(super) fn ensure_root(root: &Path) -> Result<(), StoreError> {
    if let Some(parent) = root
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        match fs::symlink_metadata(parent) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(StoreError::Path(protocol::PathError::Symlink {
                    path: parent.to_path_buf(),
                }))
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(StoreError::Path(protocol::PathError::NotDirectory {
                    path: parent.to_path_buf(),
                }))
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ensure_private_dir(parent)?;
            }
            Err(source) => return Err(io_error(parent, source)),
        }
    }
    ensure_private_dir(root)?;
    Ok(())
}

fn temp_file(root: &Path) -> Result<tempfile::NamedTempFile, StoreError> {
    tempfile::Builder::new()
        .prefix(".myrlet-upload-")
        .suffix(".part")
        .rand_bytes(24)
        .tempfile_in(root)
        .map_err(|source| io_error(root, source))
}

/// Write bytes to a private sibling `.part` file, sync it, then atomically replace the target.
pub(super) fn write_atomic_bytes(
    root: &Path,
    task_id: &TaskId,
    bytes: &[u8],
) -> Result<(), StoreError> {
    ensure_root(root)?;
    let target = final_path(root, task_id);
    verify_private_file(&target)?;
    let mut temp = temp_file(root)?;
    temp.write_all(bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|source| io_error(temp.path(), source))?;
    temp.persist(&target)
        .map_err(|error| io_error(&target, error.error))?;
    sync_dir(root)
}

/// Atomically install one already verified private staging file as the canonical archive.
pub(super) fn install_archive(
    root: &Path,
    task_id: &TaskId,
    path: TempPath,
) -> Result<(), StoreError> {
    ensure_root(root)?;
    let target = final_path(root, task_id);
    verify_private_file(&target)?;
    match path.persist(&target) {
        Ok(()) => sync_dir(root),
        Err(error) => {
            // A tester-created staging file can live on a different filesystem; fall back to
            // copying into a private sibling `.part` file so the final rename stays atomic.
            let bytes = fs::read(&error.path).map_err(|source| io_error(&error.path, source))?;
            write_atomic_bytes(root, task_id, &bytes)
        }
    }
}

pub(super) fn private_file_has_len(path: &Path, len: u64) -> bool {
    verify_private_file(path).is_ok()
        && fs::metadata(path)
            .map(|metadata| metadata.is_file() && metadata.len() == len)
            .unwrap_or(false)
}

/// Remove abandoned upload `.part` files with the reserved Hub name. Confirmed bytes are
/// never touched; an unsafe or missing root is left untouched.
pub(crate) fn cleanup_partials(root: &Path) {
    if verify_private_dir(root).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for item in entries.flatten() {
        let name = item.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(random) = name
            .strip_prefix(".myrlet-upload-")
            .and_then(|rest| rest.strip_suffix(".part"))
        else {
            continue;
        };
        if random.len() == 24
            && random.bytes().all(|byte| byte.is_ascii_alphanumeric())
            && verify_private_file(&item.path()).is_ok()
        {
            let _ = fs::remove_file(item.path());
        }
    }
}

fn archive_columns(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='task_archives')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare("PRAGMA table_info(task_archives)")?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(columns)
}

/// Cut an immediately preceding BLOB-backed `task_archives` table over to disk metadata.
///
/// Files are written atomically first; the SQLite table is replaced in the same transaction.
/// On any failure the transaction rolls back and files written by this cutover are removed,
/// leaving the old schema and BLOB rows intact for operator recovery.
pub(crate) fn migrate_legacy_blobs(conn: &mut Connection, root: &Path) -> Result<(), StoreError> {
    let columns = archive_columns(conn)?;
    if columns.is_empty() {
        return Ok(());
    }
    if columns.iter().any(|column| column == "storage_path") {
        return Ok(());
    }
    let legacy_shape = columns.len() == LEGACY_COLUMNS.len()
        && LEGACY_COLUMNS
            .iter()
            .all(|column| columns.iter().any(|present| present == column));
    if !legacy_shape {
        return Ok(());
    }
    let mut written = Vec::new();
    let result = migrate_legacy_blobs_inner(conn, root, &mut written);
    if result.is_err() {
        for path in written {
            let _ = fs::remove_file(path);
        }
    }
    result
}

fn migrate_legacy_blobs_inner(
    conn: &mut Connection,
    root: &Path,
    written: &mut Vec<PathBuf>,
) -> Result<(), StoreError> {
    let tx = conn.transaction()?;
    let rows: Vec<(String, Vec<u8>, i64, String, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT task_id, data, raw_length, raw_sha256, confirmed_at_ms FROM task_archives",
        )?;
        let mapped = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        mapped.collect::<Result<Vec<_>, _>>()?
    };
    ensure_root(root)?;
    tx.execute_batch(&crate::schema::task_archives_ddl("task_archives_new"))?;
    for (raw_id, data, raw_length, raw_sha256, confirmed_at_ms) in rows {
        let task_id: TaskId = stored_id("task_archives.task_id", raw_id)?;
        let raw_length = u64::try_from(raw_length)
            .map_err(|_| StoreError::corrupt("legacy archive raw length is invalid"))?;
        let compressed_length = data.len() as u64;
        if raw_length > protocol::MAX_ARCHIVE_UNCOMPRESSED_BYTES
            || compressed_length > protocol::MAX_ARCHIVE_COMPRESSED_BYTES
        {
            return Err(StoreError::ArchiveTooLarge);
        }
        write_atomic_bytes(root, &task_id, &data)?;
        written.push(final_path(root, &task_id));
        tx.execute(
            "INSERT INTO task_archives_new(task_id,storage_path,compressed_length,raw_length, \
             raw_sha256,confirmed_at_ms,updated_at_ms,pruned_at_ms) \
             VALUES (?1,?2,?3,?4,?5,?6,?6,NULL)",
            params![
                task_id.as_str(),
                relative_name(&task_id),
                compressed_length as i64,
                raw_length as i64,
                raw_sha256,
                confirmed_at_ms
            ],
        )?;
    }
    tx.execute_batch(
        "DROP TABLE task_archives; \
         ALTER TABLE task_archives_new RENAME TO task_archives;",
    )?;
    tx.commit()?;
    Ok(())
}

/// Load one confirmed, unpruned archive's metadata row.
pub(crate) struct StoredArchive {
    pub storage_path: String,
    pub compressed_length: u64,
    pub raw_length: u64,
    pub raw_sha256: String,
}

pub(crate) fn load_metadata(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<StoredArchive>, StoreError> {
    let row: Option<(String, i64, i64, String, Option<i64>)> = conn
        .query_row(
            "SELECT storage_path, compressed_length, raw_length, raw_sha256, pruned_at_ms \
             FROM task_archives WHERE task_id=?1",
            [task_id.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((storage_path, compressed_length, raw_length, raw_sha256, pruned_at_ms)) = row else {
        return Ok(None);
    };
    if pruned_at_ms.is_some() {
        return Ok(None);
    }
    let compressed_length = u64::try_from(compressed_length)
        .map_err(|_| StoreError::corrupt("stored archive compressed length is invalid"))?;
    let raw_length = u64::try_from(raw_length)
        .map_err(|_| StoreError::corrupt("stored archive raw length is invalid"))?;
    Ok(Some(StoredArchive {
        storage_path,
        compressed_length,
        raw_length,
        raw_sha256,
    }))
}

/// Open and re-verify one confirmed archive file, returning a rewound handle for streaming.
pub(crate) fn open_verified(
    root: &Path,
    task_id: &TaskId,
    meta: StoredArchive,
) -> Result<Option<ArchiveFile>, StoreError> {
    if meta.storage_path != relative_name(task_id) {
        return Ok(None);
    }
    if verify_private_dir(root).is_err() {
        return Ok(None);
    }
    let target = final_path(root, task_id);
    let mut file = match protocol::open_private_read(&target) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    let length = match file.metadata() {
        Ok(metadata) if metadata.is_file() => metadata.len(),
        _ => return Ok(None),
    };
    if length != meta.compressed_length || length > protocol::MAX_ARCHIVE_COMPRESSED_BYTES {
        return Ok(None);
    }
    if super::walk_file(&mut file, meta.raw_length, &meta.raw_sha256, |_| {}).is_err() {
        return Ok(None);
    }
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))
        .map_err(|_| StoreError::internal("archive rewind failed"))?;
    Ok(Some(ArchiveFile {
        raw_length: meta.raw_length,
        raw_sha256: meta.raw_sha256,
        file,
    }))
}

/// Delete expired confirmed archive files and stamp their metadata, retaining the row.
pub(crate) fn prune_archives(
    conn: &Connection,
    root: &Path,
    retention_ms: Option<i64>,
    now_ms: i64,
) -> Result<usize, StoreError> {
    let Some(retention_ms) = retention_ms else {
        return Ok(0);
    };
    let cutoff = now_ms.saturating_sub(retention_ms);
    let rows: Vec<(String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT task_id, storage_path FROM task_archives \
             WHERE pruned_at_ms IS NULL AND confirmed_at_ms <= ?1",
        )?;
        let mapped = stmt.query_map(params![cutoff], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        mapped.collect::<Result<Vec<_>, _>>()?
    };
    if rows.is_empty() || verify_private_dir(root).is_err() {
        return Ok(0);
    }
    let mut pruned = 0;
    for (raw_id, storage_path) in rows {
        let task_id: TaskId = stored_id("task_archives.task_id", raw_id)?;
        if storage_path != relative_name(&task_id) {
            continue;
        }
        let path = final_path(root, &task_id);
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                if verify_private_file(&path).is_err() || fs::remove_file(&path).is_err() {
                    continue;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => continue,
        }
        conn.execute(
            "UPDATE task_archives SET pruned_at_ms=?1, updated_at_ms=?1 \
             WHERE task_id=?2 AND pruned_at_ms IS NULL",
            params![now_ms, task_id.as_str()],
        )?;
        pruned += 1;
    }
    Ok(pruned)
}
