//! Per-Worker claimable Task scans over the queued claim order.
//!
//! The scan walks queued Tasks in deterministic claim order, streaming bounded batches and
//! filtering by Space collaborate access and the Worker's latest inventory. Hard capability
//! filtering happens before the page limit, so an ineligible prefix never hides an older
//! eligible Task.

use rusqlite::{params, Connection};

use protocol::{SpaceAccessLevel, TaskId, WorkerId, WorkerInventory};

use crate::error::StoreError;
use crate::grants;
use crate::workers::{load_worker, WorkerRow};

use super::queue::{
    decode_queued_row, queued_keyset_bounds, queued_keyset_sql, queued_row, QueuedCursor,
};

/// Smallest bound `claimable_for_worker` inspects per keyset batch.
const CLAIM_SCAN_BATCH: usize = 256;

/// One page of claimable `queued` Tasks in claim order, with the position to resume after
/// the last Task in the page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClaimablePage {
    pub tasks: Vec<TaskId>,
    /// Resume strictly after this position; `None` once the queue was exhausted before the
    /// page limit was reached.
    pub next: Option<QueuedCursor>,
}

fn load_scan_worker(
    conn: &Connection,
    worker_id: &WorkerId,
) -> Result<Option<WorkerRow>, StoreError> {
    match load_worker(conn, worker_id) {
        Ok(worker) => Ok(Some(worker)),
        Err(StoreError::NotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

fn scan_claimable_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    worker: Option<&WorkerRow>,
    inventory: Option<&WorkerInventory>,
    after: Option<&QueuedCursor>,
    limit: usize,
) -> Result<ClaimablePage, StoreError> {
    let Some(inventory) = inventory else {
        return Ok(ClaimablePage::default());
    };
    if limit == 0 {
        return Ok(ClaimablePage::default());
    }
    // Trust is stable under the store permit. The subsequent claim transaction still
    // rechecks the winning Task, Worker, grant and Slot before committing.
    let batch = i64::try_from(CLAIM_SCAN_BATCH.max(limit)).unwrap_or(i64::MAX);
    let mut stmt = conn.prepare(queued_keyset_sql(true))?;
    let mut claimable = Vec::new();
    let mut cursor: Option<QueuedCursor> = after.cloned();
    loop {
        let (after_priority, after_ms, after_id) = queued_keyset_bounds(cursor.as_ref());
        let mut rows = stmt.query(params![
            after_priority,
            after_ms,
            after_id,
            batch,
            worker_id.as_str()
        ])?;
        let mut visited = 0;
        while let Some(row) = rows.next()? {
            visited += 1;
            let (row_cursor, definition) = decode_queued_row(queued_row(row)?)?;
            let allowed = match worker {
                Some(worker) => grants::check_access(
                    worker,
                    &definition.space_id,
                    SpaceAccessLevel::Collaborate,
                    || {
                        row.get::<_, Option<String>>("grant_level")?
                            .as_deref()
                            .map(grants::parse_level)
                            .transpose()
                    },
                )?,
                None => false,
            };
            if allowed && definition.is_supported_by(inventory) {
                claimable.push(row_cursor.id.clone());
                if claimable.len() >= limit {
                    return Ok(ClaimablePage {
                        tasks: claimable,
                        next: Some(row_cursor),
                    });
                }
            }
            cursor = Some(row_cursor);
        }
        if visited < batch {
            break;
        }
    }
    Ok(ClaimablePage {
        tasks: claimable,
        next: None,
    })
}

/// Claimable `queued` Tasks this Worker's latest inventory could run, in claim order, bounded
/// by `limit`.
///
/// Hard capability filtering happens before the limit: a keyset scan walks `queued` Tasks in
/// claim order (priority descending, then FIFO `(createdAtMs, id)`), filters each batch, and
/// collects eligible IDs until `limit` is reached or the queued set is exhausted. Higher
/// priority and older eligible Tasks are therefore never hidden behind an ineligible prefix.
/// A corrupt stored definition is an error, never a silently skipped Task.
pub fn claimable_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    inventory: Option<&WorkerInventory>,
    limit: usize,
) -> Result<Vec<TaskId>, StoreError> {
    if inventory.is_none() || limit == 0 {
        return Ok(Vec::new());
    }
    let worker = load_scan_worker(conn, worker_id)?;
    Ok(scan_claimable_for_worker(conn, worker_id, worker.as_ref(), inventory, None, limit)?.tasks)
}

/// One page of claimable `queued` Tasks strictly after `after`, in claim order.
pub fn claimable_for_worker_page(
    conn: &Connection,
    worker_id: &WorkerId,
    inventory: Option<&WorkerInventory>,
    after: Option<&QueuedCursor>,
    limit: usize,
) -> Result<ClaimablePage, StoreError> {
    if inventory.is_none() || limit == 0 {
        return Ok(ClaimablePage::default());
    }
    let worker = load_scan_worker(conn, worker_id)?;
    scan_claimable_for_worker(conn, worker_id, worker.as_ref(), inventory, after, limit)
}

/// Claimability page for a Worker row its caller already loaded.
///
/// The Hub facade checks schedulability against the stored trust row anyway, so this avoids
/// reloading the same `workers` row for every wakeup pass and Worker.
pub(crate) fn claimable_for_worker_row(
    conn: &Connection,
    worker: &WorkerRow,
    inventory: Option<&WorkerInventory>,
    after: Option<&QueuedCursor>,
    limit: usize,
) -> Result<ClaimablePage, StoreError> {
    if inventory.is_none() || limit == 0 {
        return Ok(ClaimablePage::default());
    }
    scan_claimable_for_worker(
        conn,
        &worker.worker_id,
        Some(worker),
        inventory,
        after,
        limit,
    )
}
