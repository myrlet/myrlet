//! Worker connectivity, latest-inventory storage, and Snapshot projections.
//!
//! The inventory is latest-only: `worker.hello` replaces `inventory_json` before the Hub
//! answers `hub.welcome`, and an inventory-refresh heartbeat replaces it under the current
//! connection fence. `unknownCapabilities` is derived on read from the Hub capability list
//! and never stored.

use std::collections::{HashMap, HashSet};

use rusqlite::params;

use protocol::{
    HubEventEnvelope, SnapshotWorker, WorkerDetailView, WorkerId, WorkerInventory,
    WorkerMetricSampleRecord, WorkerMetricsSummary, WorkerUpdateRequest, WorkerUpdateResponse,
    WorkerUpdatedPayload,
};

use crate::error::{stored_id, StoreError};
use crate::events::invalidation;
use crate::workers::{
    list_worker_rows, load_worker, WorkerRow, EVENT_WORKER_INVENTORY_REPORTED, EVENT_WORKER_UPDATED,
};

/// Store the inventory a Worker reported in `worker.hello` or an inventory-refresh heartbeat
/// as its latest one.
///
/// Returns the committed event when the reported inventory actually changed.
pub fn record_inventory(
    conn: &mut rusqlite::Connection,
    worker_id: &WorkerId,
    inventory: &WorkerInventory,
    now_ms: i64,
) -> Result<Option<HubEventEnvelope>, StoreError> {
    inventory
        .validate()
        .map_err(|source| StoreError::invalid(source.to_string()))?;
    let tx = conn.transaction()?;
    let worker = load_worker(&tx, worker_id)?;
    if worker.revoked {
        return Err(StoreError::Unauthorized);
    }
    let inventory_json = serde_json::to_string(inventory)?;
    let changed = worker.inventory_json.as_deref() != Some(inventory_json.as_str());
    tx.execute(
        "UPDATE workers SET inventory_json = ?1, last_seen_at_ms = ?2 WHERE worker_id = ?3",
        params![inventory_json, now_ms, worker_id.as_str()],
    )?;
    let event = if changed {
        Some(invalidation(
            EVENT_WORKER_INVENTORY_REPORTED,
            serde_json::json!({ "workerId": worker_id.as_str() }),
            now_ms,
        ))
    } else {
        None
    };
    tx.commit()?;
    Ok(event)
}

/// Store a Worker's last-seen time, never lowering a newer stored value.
///
/// The value is display-only; online state comes from the live connection. A revoked Worker
/// has no liveness to record: the update touches no row, which the frame handler treats as
/// a refused session so it closes instead of staying online.
pub fn touch_worker_seen(
    conn: &rusqlite::Connection,
    worker_id: &WorkerId,
    seen_at_ms: i64,
) -> Result<(), StoreError> {
    let changed = conn.execute(
        "UPDATE workers SET last_seen_at_ms = MAX(COALESCE(last_seen_at_ms, ?1), ?1) \
         WHERE worker_id = ?2 AND revoked = 0",
        params![seen_at_ms, worker_id.as_str()],
    )?;
    if changed == 0 {
        return Err(StoreError::Unauthorized);
    }
    Ok(())
}

/// Apply the present Hub-stored attributes (`permissionTier`, `name`, `draining`).
///
/// Each changed field is named in one `worker.updated` event; omitted fields keep their
/// stored values. `draining` affects only new claim admission and wakeup hints: existing
/// claims keep reporting, live control, and settlement normally.
pub fn update_worker_attributes(
    conn: &mut rusqlite::Connection,
    worker_id: &WorkerId,
    request: &WorkerUpdateRequest,
    now_ms: i64,
) -> Result<(WorkerUpdateResponse, Option<HubEventEnvelope>), StoreError> {
    request
        .validate()
        .map_err(|source| StoreError::invalid(source.to_string()))?;
    let tx = conn.transaction()?;
    let worker = load_worker(&tx, worker_id)?;
    if worker.revoked {
        return Err(StoreError::InvalidTransition);
    }
    let permission_tier = request.permission_tier.unwrap_or(worker.permission_tier);
    let name = request.name.clone().or_else(|| worker.name.clone());
    let draining = request.draining.unwrap_or(worker.draining);
    let mut changed_fields = Vec::new();
    if permission_tier != worker.permission_tier {
        changed_fields.push("permissionTier".to_string());
    }
    if name != worker.name {
        changed_fields.push("name".to_string());
    }
    if draining != worker.draining {
        changed_fields.push("draining".to_string());
    }
    if !changed_fields.is_empty() {
        tx.execute(
            "UPDATE workers SET permission_tier = ?1, name = ?2, draining = ?3 \
             WHERE worker_id = ?4",
            params![
                permission_tier.as_str(),
                name,
                draining as i64,
                worker_id.as_str()
            ],
        )?;
    }
    let event = if changed_fields.is_empty() {
        None
    } else {
        Some(invalidation(
            EVENT_WORKER_UPDATED,
            serde_json::to_value(WorkerUpdatedPayload {
                worker_id: worker_id.clone(),
                changed_fields,
            })?,
            now_ms,
        ))
    };
    tx.commit()?;
    Ok((
        WorkerUpdateResponse {
            worker_id: worker_id.clone(),
            permission_tier,
            name,
            draining,
        },
        event,
    ))
}

fn active_tasks(conn: &rusqlite::Connection, worker_id: &WorkerId) -> Result<u64, StoreError> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_claims c WHERE c.worker_id = ?1 AND c.released_at_ms IS NULL",
        params![worker_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(count).unwrap_or(0))
}

/// Active claimed-Task counts for every Worker in one grouped read.
fn claimed_task_counts(conn: &rusqlite::Connection) -> Result<HashMap<WorkerId, u64>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT c.worker_id, COUNT(*) FROM task_claims c WHERE c.released_at_ms IS NULL \
         GROUP BY c.worker_id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            stored_id::<WorkerId>("workers.worker_id", row.get::<_, String>(0)?)?,
            u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
        ))
    })?;
    let mut counts = HashMap::new();
    for row in rows {
        let (worker_id, count) = row?;
        counts.insert(worker_id, count);
    }
    Ok(counts)
}

/// The Hub capability list once, shared by every Worker projection in one Snapshot.
fn listed_capabilities(conn: &rusqlite::Connection) -> Result<HashSet<String>, StoreError> {
    let mut stmt = conn.prepare("SELECT name FROM capabilities")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<HashSet<_>, _>>()?)
}

/// Capability names a Worker reported that are absent from the Hub list; derived only.
fn unknown_capabilities(
    conn: &rusqlite::Connection,
    inventory: &Option<WorkerInventory>,
) -> Result<Vec<String>, StoreError> {
    let Some(inventory) = inventory else {
        return Ok(Vec::new());
    };
    let mut stmt = conn.prepare("SELECT name FROM capabilities")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let listed: Vec<String> = rows.collect::<Result<Vec<_>, _>>()?;
    Ok(inventory
        .capabilities
        .iter()
        .filter(|name| !listed.contains(name))
        .cloned()
        .collect())
}

fn into_snapshot(
    conn: &rusqlite::Connection,
    row: WorkerRow,
    online_map: &HashSet<WorkerId>,
    latest_metrics: &HashMap<WorkerId, WorkerMetricSampleRecord>,
    now_ms: i64,
) -> Result<SnapshotWorker, StoreError> {
    let online = !row.revoked && online_map.contains(&row.worker_id);
    let inventory = row.inventory()?;
    let unknown = unknown_capabilities(conn, &inventory)?;
    let metrics = WorkerMetricsSummary::new(latest_metrics.get(&row.worker_id).cloned(), now_ms);
    Ok(SnapshotWorker {
        worker_id: row.worker_id.clone(),
        online,
        revoked: row.revoked,
        approval: row.status(),
        permission_tier: row.permission_tier,
        draining: row.draining,
        last_seen_at_ms: row.last_seen_at_ms,
        active_tasks: active_tasks(conn, &row.worker_id)?,
        inventory,
        unknown_capabilities: unknown,
        name: row.name,
        metrics,
    })
}

/// Project one Worker from batch-loaded facts, without any per-Worker query.
fn into_snapshot_projected(
    row: WorkerRow,
    online_map: &HashSet<WorkerId>,
    listed: &HashSet<String>,
    claimed: &HashMap<WorkerId, u64>,
    latest_metrics: &HashMap<WorkerId, WorkerMetricSampleRecord>,
    now_ms: i64,
) -> Result<SnapshotWorker, StoreError> {
    let online = !row.revoked && online_map.contains(&row.worker_id);
    let inventory = row.inventory()?;
    // Preserve the reported capability order; only membership is derived from the Hub list.
    let unknown = inventory
        .as_ref()
        .map(|inventory| {
            inventory
                .capabilities
                .iter()
                .filter(|name| !listed.contains(*name))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let metrics = WorkerMetricsSummary::new(latest_metrics.get(&row.worker_id).cloned(), now_ms);
    Ok(SnapshotWorker {
        worker_id: row.worker_id.clone(),
        online,
        revoked: row.revoked,
        approval: row.status(),
        permission_tier: row.permission_tier,
        draining: row.draining,
        last_seen_at_ms: row.last_seen_at_ms,
        active_tasks: claimed.get(&row.worker_id).copied().unwrap_or(0),
        inventory,
        unknown_capabilities: unknown,
        name: row.name,
        metrics,
    })
}

/// Inputs shared by wakeup and eligibility. No metric, task-count or catalog queries.
pub struct SchedulingWorker {
    pub worker_id: WorkerId,
    pub inventory: Option<WorkerInventory>,
    /// Active (unreleased) claims the Hub currently holds for this Worker.
    pub active_claims: u64,
}

impl SchedulingWorker {
    pub fn supports(&self, task: &protocol::TaskDefinition) -> bool {
        self.inventory
            .as_ref()
            .is_some_and(|inventory| task.is_supported_by(inventory))
    }

    /// Configured Slots not occupied by an active Hub claim.
    pub fn free_slots(&self) -> u64 {
        self.inventory.as_ref().map_or(0, |inventory| {
            u64::from(inventory.slots).saturating_sub(self.active_claims)
        })
    }

    /// Whether the Worker has a configured Slot that no active claim occupies.
    ///
    /// The Hub's active claims bound the Slots a Worker can still fill: a Worker counts as
    /// free only while fewer claims are held than its reported `slots`. Wakeup uses this so
    /// a busy Worker is not hinted lower-priority Tasks; eligibility diagnostics keep the
    /// separate configured-capacity predicate.
    pub fn has_free_slot(&self) -> bool {
        self.free_slots() > 0
    }
}

/// Keep the Worker-ID order from list_worker_rows for round-robin wakeups.
pub fn scheduling_workers(
    conn: &rusqlite::Connection,
    online: &HashSet<WorkerId>,
) -> Result<Vec<SchedulingWorker>, StoreError> {
    let active_claims = claimed_task_counts(conn)?;
    list_worker_rows(conn)?
        .into_iter()
        .filter(|row| row.may_claim() && online.contains(&row.worker_id))
        .map(|row| {
            let active = active_claims.get(&row.worker_id).copied().unwrap_or(0);
            Ok(SchedulingWorker {
                inventory: row.inventory()?,
                worker_id: row.worker_id,
                active_claims: active,
            })
        })
        .collect()
}

/// Every enrolled Worker with connectivity derived from the live connection map.
///
/// The Hub capability list and claimed-Task counts load once per Snapshot. Each Worker's
/// latest metric sample is its own indexed top-1 lookup, so the projection never scans the
/// retained history; freshness uses the same `nowMs` for the whole projection.
pub fn list_workers(
    conn: &rusqlite::Connection,
    online_map: &HashSet<WorkerId>,
    latest_metrics: &HashMap<WorkerId, WorkerMetricSampleRecord>,
) -> Result<Vec<SnapshotWorker>, StoreError> {
    let listed = listed_capabilities(conn)?;
    let claimed = claimed_task_counts(conn)?;
    let rows = list_worker_rows(conn)?;
    let now_ms = protocol::now_ms();
    let mut workers = Vec::new();
    for row in rows {
        workers.push(into_snapshot_projected(
            row,
            online_map,
            &listed,
            &claimed,
            latest_metrics,
            now_ms,
        )?);
    }
    Ok(workers)
}

/// The Global-Snapshot projection of one Worker.
pub fn get_worker(
    conn: &rusqlite::Connection,
    worker_id: &WorkerId,
    online_map: &HashSet<WorkerId>,
    latest_metrics: &HashMap<WorkerId, WorkerMetricSampleRecord>,
) -> Result<SnapshotWorker, StoreError> {
    let row = load_worker(conn, worker_id)?;
    into_snapshot(conn, row, online_map, latest_metrics, protocol::now_ms())
}

/// One Worker's detail. The Owner view carries status, inventory, `name`, and
/// permission tier; the Admin view adds credential lifecycle times and claimable Task IDs.
///
pub fn worker_detail_view(
    conn: &rusqlite::Connection,
    worker_id: &WorkerId,
    online_map: &HashSet<WorkerId>,
    latest_metrics: &HashMap<WorkerId, WorkerMetricSampleRecord>,
    caller: crate::access::WorkerView,
    claimable_limit: usize,
) -> Result<WorkerDetailView, StoreError> {
    let admin = matches!(caller, crate::access::WorkerView::Admin);
    let row = load_worker(conn, worker_id)?;
    let claimable_task_ids = if admin && row.may_claim() {
        crate::reads::claimable_for_worker(
            conn,
            &row.worker_id,
            row.inventory()?.as_ref(),
            claimable_limit,
        )?
    } else {
        Vec::new()
    };
    let worker = into_snapshot(
        conn,
        row.clone(),
        online_map,
        latest_metrics,
        protocol::now_ms(),
    )?;
    Ok(WorkerDetailView {
        worker,
        created_at_ms: admin.then_some(row.created_at_ms),
        rotated_at_ms: if admin { row.rotated_at_ms } else { None },
        claimable_task_ids,
    })
}
