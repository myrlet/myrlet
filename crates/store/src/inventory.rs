//! Worker connectivity, latest-inventory storage, and Snapshot projections.
//!
//! The inventory is latest-only: `worker.hello` replaces `inventory_json` before the Hub
//! answers `hub.welcome`. `unknownCapabilities` is derived on read from the Hub capability
//! list and never stored.

use std::collections::{HashMap, HashSet};

use rusqlite::params;

use protocol::{
    HubEventEnvelope, SnapshotWorker, WorkerDetailView, WorkerId, WorkerInventory,
    WorkerMetricSampleRecord, WorkerMetricsSummary, WorkerUpdateRequest, WorkerUpdateResponse,
    WorkerUpdatedPayload,
};

use crate::error::StoreError;
use crate::events::invalidation;
use crate::metrics;
use crate::workers::{
    list_worker_rows, load_worker, WorkerRow, EVENT_WORKER_INVENTORY_REPORTED, EVENT_WORKER_UPDATED,
};

/// Store the inventory a Worker reported in `worker.hello` as its latest one.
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

/// Apply the present Admin-set attributes (`permissionTier`, `name`, `roles`).
///
/// Each changed field is named in one `worker.updated` event; omitted fields keep their
/// stored values.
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
    let roles = request
        .roles
        .clone()
        .unwrap_or_else(|| worker.roles.clone());
    let mut changed_fields = Vec::new();
    let demoted = worker.permission_tier.is_global() && !permission_tier.is_global();
    if permission_tier != worker.permission_tier {
        changed_fields.push("permissionTier".to_string());
    }
    if name != worker.name {
        changed_fields.push("name".to_string());
    }
    if roles != worker.roles {
        changed_fields.push("roles".to_string());
    }
    if !changed_fields.is_empty() {
        tx.execute(
            "UPDATE workers SET permission_tier = ?1, name = ?2, roles_json = ?3 WHERE worker_id = ?4",
            params![
                permission_tier.as_str(),
                name,
                serde_json::to_string(&roles)?,
                worker_id.as_str()
            ],
        )?;
    }
    if demoted {
        // A standing draft grant never outlives the owner-tier authority that armed it.
        crate::commands::scheduling::clear_owned_schedules(&tx, worker_id, now_ms)?;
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
            roles,
        },
        event,
    ))
}

fn active_tasks(conn: &rusqlite::Connection, worker_id: &WorkerId) -> Result<u64, StoreError> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_claims c JOIN tasks t ON t.id = c.task_id \
         WHERE c.worker_id = ?1 AND c.released_at_ms IS NULL AND t.status IN \
         ('starting','running','idle','closing')",
        params![worker_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(count).unwrap_or(0))
}

/// Active claimed-Task counts for every Worker in one grouped read.
fn dispatched_task_counts(
    conn: &rusqlite::Connection,
) -> Result<HashMap<WorkerId, u64>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT c.worker_id, COUNT(*) FROM task_claims c JOIN tasks t ON t.id = c.task_id \
         WHERE c.released_at_ms IS NULL AND t.status IN ('starting','running','idle','closing') \
         GROUP BY c.worker_id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            WorkerId::new(row.get::<_, String>(0)?),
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
    now_ms: i64,
) -> Result<SnapshotWorker, StoreError> {
    let online = !row.revoked && online_map.contains(&row.worker_id);
    let inventory = row.inventory()?;
    let unknown = unknown_capabilities(conn, &inventory)?;
    let metrics = WorkerMetricsSummary::new(metrics::latest_sample(conn, &row.worker_id)?, now_ms);
    Ok(SnapshotWorker {
        worker_id: row.worker_id.clone(),
        online,
        revoked: row.revoked,
        approval: row.status(),
        permission_tier: row.permission_tier,
        last_seen_at_ms: row.last_seen_at_ms,
        active_tasks: active_tasks(conn, &row.worker_id)?,
        inventory,
        unknown_capabilities: unknown,
        name: row.name,
        roles: row.roles,
        metrics,
    })
}

/// Project one Worker from batch-loaded facts, without any per-Worker query.
fn into_snapshot_projected(
    row: WorkerRow,
    online_map: &HashSet<WorkerId>,
    listed: &HashSet<String>,
    dispatched: &HashMap<WorkerId, u64>,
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
        last_seen_at_ms: row.last_seen_at_ms,
        active_tasks: dispatched.get(&row.worker_id).copied().unwrap_or(0),
        inventory,
        unknown_capabilities: unknown,
        name: row.name,
        roles: row.roles,
        metrics,
    })
}

/// Inputs shared by wakeup and eligibility. No metric, task-count or catalog queries.
pub struct SchedulingWorker {
    pub worker_id: WorkerId,
    pub roles: Vec<String>,
    pub inventory: Option<WorkerInventory>,
}

impl SchedulingWorker {
    pub fn supports(&self, task: &protocol::TaskDefinition) -> bool {
        self.inventory
            .as_ref()
            .is_some_and(|inventory| task.is_supported_by(inventory))
    }
}

/// Keep the Worker-ID order from list_worker_rows for round-robin wakeups.
pub fn scheduling_workers(
    conn: &rusqlite::Connection,
    online: &HashSet<WorkerId>,
) -> Result<Vec<SchedulingWorker>, StoreError> {
    list_worker_rows(conn)?
        .into_iter()
        .filter(|row| row.may_claim() && online.contains(&row.worker_id))
        .map(|row| {
            Ok(SchedulingWorker {
                inventory: row.inventory()?,
                worker_id: row.worker_id,
                roles: row.roles,
            })
        })
        .collect()
}

/// Every enrolled Worker with connectivity derived from the live connection map.
///
/// The Hub capability list and dispatched-Task counts load once per Snapshot. Each Worker's
/// latest metric sample is its own indexed top-1 lookup, so the projection never scans the
/// retained history; freshness uses the same `nowMs` for the whole projection.
pub fn list_workers(
    conn: &rusqlite::Connection,
    online_map: &HashSet<WorkerId>,
) -> Result<Vec<SnapshotWorker>, StoreError> {
    let listed = listed_capabilities(conn)?;
    let dispatched = dispatched_task_counts(conn)?;
    let rows = list_worker_rows(conn)?;
    let mut latest_metrics = HashMap::with_capacity(rows.len());
    for row in &rows {
        if let Some(sample) = metrics::latest_sample(conn, &row.worker_id)? {
            latest_metrics.insert(row.worker_id.clone(), sample);
        }
    }
    let now_ms = protocol::now_ms();
    let mut workers = Vec::new();
    for row in rows {
        workers.push(into_snapshot_projected(
            row,
            online_map,
            &listed,
            &dispatched,
            &latest_metrics,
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
) -> Result<SnapshotWorker, StoreError> {
    let row = load_worker(conn, worker_id)?;
    into_snapshot(conn, row, online_map, protocol::now_ms())
}

/// One Worker's detail. The Owner view carries status, inventory, `name`/`roles`, and
/// permission tier; the Admin view adds credential lifecycle times and claimable Task IDs.
///
pub fn worker_detail_view(
    conn: &rusqlite::Connection,
    worker_id: &WorkerId,
    online_map: &HashSet<WorkerId>,
    caller: crate::access::WorkerView,
    claimable_limit: usize,
) -> Result<WorkerDetailView, StoreError> {
    let admin = matches!(caller, crate::access::WorkerView::Admin);
    let row = load_worker(conn, worker_id)?;
    let claimable_task_ids = if admin && row.may_claim() {
        crate::reads::claimable_for_worker(conn, row.inventory()?.as_ref(), claimable_limit)?
    } else {
        Vec::new()
    };
    let worker = into_snapshot(conn, row.clone(), online_map, protocol::now_ms())?;
    Ok(WorkerDetailView {
        worker,
        created_at_ms: admin.then_some(row.created_at_ms),
        rotated_at_ms: if admin { row.rotated_at_ms } else { None },
        claimable_task_ids,
    })
}
