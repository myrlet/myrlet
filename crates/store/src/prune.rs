//! On-demand retention pruning and SQLite space reclamation for Hub Local Root.

use std::fs;
use std::path::Path;

use protocol::{verify_private_dir, verify_private_file, PruneSummary, TaskId};
use rusqlite::{params, Connection};

use crate::error::{stored_id, StoreError};
use crate::HubStore;

const MAX_INCREMENTAL_VACUUM_PAGES: i64 = 16_384;
const MAX_LEGACY_VACUUM_BYTES: i64 = 64 * 1024 * 1024;

impl HubStore {
    /// Remove old terminal archive files and expired idempotency keys, then reclaim SQLite
    /// space. A dry run reports eligible work without changing files or the database.
    pub async fn prune(
        &self,
        older_than_ms: i64,
        dry_run: bool,
        now_ms: i64,
    ) -> Result<PruneSummary, StoreError> {
        if older_than_ms <= 0 {
            return Err(StoreError::InvalidInput(
                "--older-than must be a positive duration".to_string(),
            ));
        }
        let _prune = self.backup_gate.write().await;
        let archives_root = self.archives_root.clone();
        let hub_dir = self.hub_dir.clone();
        self.db
            .call(move |conn| {
                prune(
                    conn,
                    &archives_root,
                    hub_dir.as_deref(),
                    older_than_ms,
                    dry_run,
                    now_ms,
                )
            })
            .await
    }
}

fn prune(
    conn: &mut Connection,
    archives_root: &Path,
    hub_dir: Option<&Path>,
    older_than_ms: i64,
    dry_run: bool,
    now_ms: i64,
) -> Result<PruneSummary, StoreError> {
    let archive_cutoff = now_ms.saturating_sub(older_than_ms);
    let candidates = archive_candidates(conn, archive_cutoff)?;
    if dry_run {
        let (files, archive_bytes) = inspect_archives(archives_root, &candidates);
        let idempotency_keys = count_expired_idempotency_keys(conn, now_ms)?;
        return Ok(PruneSummary {
            dry_run: true,
            files,
            idempotency_keys,
            bytes_freed: archive_bytes,
        });
    }

    let database_bytes_before = hub_dir.map_or(0, sqlite_disk_bytes);
    let tx = conn.transaction()?;
    let mut files = 0u32;
    let mut archive_bytes = 0u64;
    if verify_private_dir(archives_root).is_ok() {
        for (task_id, storage_path) in candidates {
            let relative = format!("{}.gz", task_id.as_str());
            if storage_path != relative {
                continue;
            }
            let path = archives_root.join(&relative);
            match archive_file_state(&path) {
                ArchiveFileState::Unsafe => continue,
                ArchiveFileState::Missing => {}
                ArchiveFileState::Present(length) => match fs::remove_file(&path) {
                    Ok(()) => {
                        files = files.saturating_add(1);
                        archive_bytes = archive_bytes.saturating_add(length);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => continue,
                },
            }
            tx.execute(
                "UPDATE task_archives SET pruned_at_ms=?1, updated_at_ms=?1 \
                 WHERE task_id=?2 AND pruned_at_ms IS NULL",
                params![now_ms, task_id.as_str()],
            )?;
        }
    }
    let idempotency_keys =
        crate::idempotency::prune_idempotency_keys(&tx, now_ms, crate::idempotency::RETENTION_MS)?;
    tx.commit()?;

    if hub_dir.is_some() {
        reclaim_sqlite(conn)?;
        checkpoint_truncate(conn)?;
    }
    let database_bytes_after = hub_dir.map_or(0, sqlite_disk_bytes);
    let database_freed = database_bytes_before.saturating_sub(database_bytes_after);
    Ok(PruneSummary {
        dry_run: false,
        files,
        idempotency_keys: u64::try_from(idempotency_keys).unwrap_or(u64::MAX),
        bytes_freed: archive_bytes.saturating_add(database_freed),
    })
}

fn archive_candidates(
    conn: &Connection,
    cutoff_ms: i64,
) -> Result<Vec<(TaskId, String)>, StoreError> {
    let mut statement = conn.prepare(
        "SELECT a.task_id, a.storage_path FROM task_archives AS a \
         JOIN tasks AS t ON t.id = a.task_id \
         WHERE a.pruned_at_ms IS NULL \
           AND t.status IN ('finished', 'failed', 'cancelled') \
           AND t.terminal_at_ms IS NOT NULL \
           AND t.terminal_at_ms < ?1 \
         ORDER BY a.task_id",
    )?;
    let rows = statement.query_map(params![cutoff_ms], |row| {
        let raw_id: String = row.get(0)?;
        let task_id = stored_id("task_archives.task_id", raw_id)?;
        Ok((task_id, row.get(1)?))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn inspect_archives(archives_root: &Path, candidates: &[(TaskId, String)]) -> (u32, u64) {
    if verify_private_dir(archives_root).is_err() {
        return (0, 0);
    }
    let mut files = 0u32;
    let mut bytes = 0u64;
    for (task_id, storage_path) in candidates {
        let relative = format!("{}.gz", task_id.as_str());
        if storage_path != &relative {
            continue;
        }
        if let ArchiveFileState::Present(length) = archive_file_state(&archives_root.join(relative))
        {
            files = files.saturating_add(1);
            bytes = bytes.saturating_add(length);
        }
    }
    (files, bytes)
}

fn count_expired_idempotency_keys(conn: &Connection, now_ms: i64) -> Result<u64, StoreError> {
    let cutoff = now_ms.saturating_sub(crate::idempotency::RETENTION_MS);
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM idempotency_keys WHERE created_at_ms < ?1",
        [cutoff],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(count).unwrap_or(0))
}

enum ArchiveFileState {
    Present(u64),
    Missing,
    Unsafe,
}

fn archive_file_state(path: &Path) -> ArchiveFileState {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            ArchiveFileState::Unsafe
        }
        Ok(_) if verify_private_file(path).is_err() => ArchiveFileState::Unsafe,
        Ok(metadata) => ArchiveFileState::Present(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ArchiveFileState::Missing,
        Err(_) => ArchiveFileState::Unsafe,
    }
}

fn sqlite_disk_bytes(hub_dir: &Path) -> u64 {
    ["hub.sqlite", "hub.sqlite-wal", "hub.sqlite-shm"]
        .iter()
        .filter_map(|name| fs::symlink_metadata(hub_dir.join(name)).ok())
        .filter(|metadata| metadata.file_type().is_file())
        .map(|metadata| metadata.len())
        .sum()
}

fn ignore_busy(error: rusqlite::Error) -> Result<(), rusqlite::Error> {
    match &error {
        rusqlite::Error::SqliteFailure(code, _)
            if matches!(
                code.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            Ok(())
        }
        _ => Err(error),
    }
}

fn reclaim_sqlite(conn: &Connection) -> Result<(), StoreError> {
    let busy: i64 = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| row.get(0))?;
    if busy != 0 {
        return Ok(());
    }

    let auto_vacuum: i64 = conn.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
    let freelist_pages: i64 = conn.query_row("PRAGMA freelist_count", [], |row| row.get(0))?;
    if freelist_pages > 0 {
        if auto_vacuum == 2 {
            let pages = freelist_pages.min(MAX_INCREMENTAL_VACUUM_PAGES);
            conn.execute_batch(&format!("PRAGMA incremental_vacuum({pages})"))?;
        } else {
            let page_size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
            let free_bytes = freelist_pages.saturating_mul(page_size);
            if free_bytes <= MAX_LEGACY_VACUUM_BYTES {
                match conn.execute_batch("VACUUM") {
                    Ok(()) => {}
                    Err(error) => ignore_busy(error)?,
                }
            }
        }
    }
    checkpoint_truncate(conn)
}

fn checkpoint_truncate(conn: &Connection) -> Result<(), StoreError> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .or_else(ignore_busy)?;
    Ok(())
}
