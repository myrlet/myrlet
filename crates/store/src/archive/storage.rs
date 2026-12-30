//! Private archive-file layout, atomic installation, and retention.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use protocol::{ensure_private_dir, verify_private_dir, verify_private_file, TaskId};
use rusqlite::{params, Connection, OptionalExtension};
use tempfile::TempPath;

use super::ArchiveFile;
use crate::error::{stored_id, StoreError};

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

/// Stream bytes to a private sibling `.part` file, sync it, then atomically install the
/// target, replacing it only when `replace` is true. Returns whether this call installed
/// the file (`false` means a no-clobber install found an existing target).
fn stream_atomic(
    root: &Path,
    task_id: &TaskId,
    source: &mut impl std::io::Read,
    replace: bool,
) -> Result<bool, StoreError> {
    ensure_root(root)?;
    let target = final_path(root, task_id);
    verify_private_file(&target)?;
    let mut temp = temp_file(root)?;
    std::io::copy(source, temp.as_file_mut())
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|source| io_error(temp.path(), source))?;
    let result = if replace {
        temp.persist(&target)
    } else {
        temp.persist_noclobber(&target)
    };
    match result {
        Ok(_) => {
            sync_dir(root)?;
            Ok(true)
        }
        Err(error) if !replace && error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok(false)
        }
        Err(error) => Err(io_error(&target, error.error)),
    }
}

/// Atomically install one already verified private staging file as the canonical archive.
///
/// A first-time publish never replaces an existing canonical file; `Ok(false)` reports that
/// the target already exists. Only an explicit repair of a confirmed matching row passes
/// `replace = true`.
pub(super) fn install_archive(
    root: &Path,
    task_id: &TaskId,
    path: TempPath,
    replace: bool,
) -> Result<bool, StoreError> {
    ensure_root(root)?;
    let target = final_path(root, task_id);
    verify_private_file(&target)?;
    let result = if replace {
        path.persist(&target)
    } else {
        path.persist_noclobber(&target)
    };
    match result {
        Ok(()) => {
            sync_dir(root)?;
            Ok(true)
        }
        Err(error) if !replace && error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok(false)
        }
        Err(error) => {
            // A staging file can live on a different filesystem. Stream it into a private
            // sibling `.part` file so the final rename stays atomic without reading it all.
            let mut file = fs::File::open(&error.path)
                .map_err(|source| io_error(error.path.as_ref(), source))?;
            stream_atomic(root, task_id, &mut file, replace)
        }
    }
}

/// Verify the existing canonical archive file against expected uncompressed content and
/// return its compressed length. Missing, unsafe, or mismatching files return `None`.
pub(super) fn existing_archive_len(
    root: &Path,
    task_id: &TaskId,
    raw_length: u64,
    raw_sha256: &str,
) -> Option<u64> {
    if verify_private_dir(root).is_err() {
        return None;
    }
    let target = final_path(root, task_id);
    let mut file = protocol::open_private_read(&target).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    let compressed_length = metadata.len();
    if compressed_length > protocol::MAX_ARCHIVE_COMPRESSED_BYTES {
        return None;
    }
    super::walk_file(&mut file, raw_length, raw_sha256, |_| {}).ok()?;
    Some(compressed_length)
}

/// Remove abandoned upload `.part` files with the reserved Hub name.
fn cleanup_partials(root: &Path) {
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

/// At exclusive startup, discard reserved temporary files and unreferenced canonical
/// archives. Any Task that still has a metadata row, including a confirmed archive, is
/// left untouched; unsafe or missing paths are ignored.
pub(crate) fn cleanup_startup(conn: &Connection, root: &Path) -> Result<(), StoreError> {
    cleanup_partials(root);
    if verify_private_dir(root).is_err() {
        return Ok(());
    }
    let mut candidates = Vec::new();
    for item in fs::read_dir(root)
        .map_err(|source| io_error(root, source))?
        .flatten()
    {
        let name = item.file_name();
        let Some(raw_id) = name.to_str().and_then(|name| name.strip_suffix(".gz")) else {
            continue;
        };
        let Ok(task_id) = TaskId::new(raw_id) else {
            continue;
        };
        if verify_private_file(&item.path()).is_err() {
            continue;
        }
        candidates.push((task_id, item.path()));
    }
    let mut referenced = HashSet::new();
    for chunk in candidates.chunks(crate::reads::PARAM_CHUNK) {
        let sql = format!(
            "SELECT task_id FROM task_archives WHERE task_id IN ({})",
            crate::reads::placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(chunk.iter().map(|(task_id, _)| task_id.as_str())),
            |row| row.get::<_, String>(0),
        )?;
        for row in rows {
            referenced.insert(row?);
        }
    }
    let mut removed = false;
    for (task_id, path) in candidates {
        if !referenced.contains(task_id.as_str()) && fs::remove_file(path).is_ok() {
            removed = true;
        }
    }
    if removed {
        sync_dir(root)?;
    }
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

const PRUNE_ARCHIVES_SQL: &str = "SELECT task_id, storage_path FROM task_archives \
     WHERE pruned_at_ms IS NULL AND confirmed_at_ms <= ?1";

/// `EXPLAIN QUERY PLAN` for the archive retention sweep.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_prune_archives(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {PRUNE_ARCHIVES_SQL}"))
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
        let mut stmt = conn.prepare(PRUNE_ARCHIVES_SQL)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    #[test]
    fn cross_device_install_streams_instead_of_buffering_the_file() {
        let root_dir = tempfile::tempdir().unwrap();
        let root = root_dir.path().join("archives");
        protocol::ensure_private_dir(&root).unwrap();
        let Some(staged_dir) = std::env::var_os("MYRLET_TEST_OTHER_FS_DIR")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                let shm = std::path::PathBuf::from("/dev/shm");
                shm.is_dir().then_some(shm)
            })
        else {
            return;
        };
        let Ok(staged_dir) = tempfile::tempdir_in(staged_dir) else {
            return;
        };
        let root_dev = fs::metadata(&root).unwrap().dev();
        let staged_dev = fs::metadata(staged_dir.path()).unwrap().dev();
        if root_dev == staged_dev {
            return;
        }

        let bytes = vec![0xA5u8; 300 * 1024];
        let mut staged = tempfile::NamedTempFile::new_in(staged_dir.path()).unwrap();
        staged.write_all(&bytes).unwrap();
        staged.as_file().sync_all().unwrap();
        let task_id = TaskId::new("0000000000000002").unwrap();
        assert!(install_archive(&root, &task_id, staged.into_temp_path(), false).unwrap());

        let installed = final_path(&root, &task_id);
        assert_eq!(fs::read(&installed).unwrap(), bytes);
        let mode = fs::metadata(&installed).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn startup_cleanup_checks_metadata_once_for_multiple_files() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let root_dir = tempfile::tempdir().unwrap();
        let root = root_dir.path().join("archives");
        protocol::ensure_private_dir(&root).unwrap();
        for raw_id in ["0000000000000001", "0000000000000002"] {
            let task_id = TaskId::new(raw_id).unwrap();
            conn.execute(
                "INSERT INTO tasks \
                 (id, root_task_id, depth, space_id, title, definition_json, status, \
                  created_at_ms, updated_at_ms) \
                 VALUES (?1, ?1, 0, 'general', 't', '{}', 'finished', 1, 1)",
                [task_id.as_str()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO task_archives \
                 (task_id, storage_path, compressed_length, raw_length, raw_sha256, \
                  confirmed_at_ms, updated_at_ms) \
                 VALUES (?1, ?2, 1, 1, 'digest', 1, 1)",
                rusqlite::params![task_id.as_str(), relative_name(&task_id)],
            )
            .unwrap();
            protocol::write_private_file_atomic(&final_path(&root, &task_id), b"referenced")
                .unwrap();
        }
        for raw_id in ["0000000000000003", "0000000000000004"] {
            let task_id = TaskId::new(raw_id).unwrap();
            protocol::write_private_file_atomic(&final_path(&root, &task_id), b"orphan").unwrap();
        }

        let (_, statements) =
            crate::test_support::count_statements(&conn, |conn| cleanup_startup(conn, &root))
                .unwrap();
        assert_eq!(statements, 1);
        assert!(final_path(&root, &TaskId::new("0000000000000001").unwrap()).exists());
        assert!(final_path(&root, &TaskId::new("0000000000000002").unwrap()).exists());
        assert!(!final_path(&root, &TaskId::new("0000000000000003").unwrap()).exists());
        assert!(!final_path(&root, &TaskId::new("0000000000000004").unwrap()).exists());
    }
}
