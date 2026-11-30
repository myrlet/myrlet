//! Worker connectivity, latest-inventory storage, and Snapshot projections.
//!
//! The inventory is latest-only: `worker.hello` replaces `inventory_json` before the Hub
//! answers `hub.welcome`. `unknownCapabilities` is derived on read from the Hub capability
//! list and never stored.

use std::collections::HashMap;

use rusqlite::params;

use myrlet_protocol::{
    HubEventEnvelope, PermissionTier, SnapshotWorker, WorkerDetailView, WorkerId, WorkerInventory,
    WorkerUpdateRequest, WorkerUpdateResponse,
};

use crate::error::StoreError;
use crate::events::insert_event;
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
        Some(insert_event(
            &tx,
            EVENT_WORKER_INVENTORY_REPORTED,
            &serde_json::json!({ "workerId": worker_id.as_str() }),
            now_ms,
        )?)
    } else {
        None
    };
    tx.commit()?;
    Ok(event)
}

/// Refresh liveness for a Worker with a live connection.
pub fn touch_worker_seen(
    conn: &rusqlite::Connection,
    worker_id: &WorkerId,
    now_ms: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE workers SET last_seen_at_ms = ?1 WHERE worker_id = ?2",
        params![now_ms, worker_id.as_str()],
    )?;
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
    let event = if changed_fields.is_empty() {
        None
    } else {
        Some(insert_event(
            &tx,
            EVENT_WORKER_UPDATED,
            &serde_json::json!({
                "workerId": worker_id.as_str(),
                "changedFields": changed_fields,
            }),
            now_ms,
        )?)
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
        "SELECT COUNT(*) FROM tasks WHERE claimed_worker_id = ?1 AND status = 'dispatched'",
        params![worker_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(count).unwrap_or(0))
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
    online_map: &HashMap<WorkerId, u64>,
) -> Result<SnapshotWorker, StoreError> {
    let online = !row.revoked && online_map.contains_key(&row.worker_id);
    let inventory = row.inventory()?;
    let unknown = unknown_capabilities(conn, &inventory)?;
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
    })
}

/// Every enrolled Worker with connectivity derived from the live connection map.
pub fn list_workers(
    conn: &rusqlite::Connection,
    online_map: &HashMap<WorkerId, u64>,
) -> Result<Vec<SnapshotWorker>, StoreError> {
    let mut workers = Vec::new();
    for row in list_worker_rows(conn)? {
        workers.push(into_snapshot(conn, row, online_map)?);
    }
    Ok(workers)
}

/// The Global-Snapshot projection of one Worker.
pub fn get_worker(
    conn: &rusqlite::Connection,
    worker_id: &WorkerId,
    online_map: &HashMap<WorkerId, u64>,
) -> Result<SnapshotWorker, StoreError> {
    let row = load_worker(conn, worker_id)?;
    into_snapshot(conn, row, online_map)
}

/// One Worker's detail. The Owner view carries status, inventory, `name`/`roles`; the
/// Admin view adds the stored tier, credential lifecycle times, and claimable Task IDs.
pub fn worker_detail_view(
    conn: &rusqlite::Connection,
    worker_id: &WorkerId,
    online_map: &HashMap<WorkerId, u64>,
    admin: bool,
    claimable_limit: usize,
) -> Result<WorkerDetailView, StoreError> {
    let row = load_worker(conn, worker_id)?;
    let claimable_task_ids = if admin && row.may_claim() {
        crate::reads::claimable_for_worker(conn, row.inventory()?.as_ref(), claimable_limit)?
    } else {
        Vec::new()
    };
    let worker = into_snapshot(conn, row.clone(), online_map)?;
    Ok(WorkerDetailView {
        worker,
        permission_tier: admin.then_some(row.permission_tier),
        created_at_ms: admin.then_some(row.created_at_ms),
        rotated_at_ms: if admin { row.rotated_at_ms } else { None },
        claimable_task_ids,
    })
}

/// The Owner view of one Worker: every administration-only field is absent.
pub fn owner_detail_view(
    conn: &rusqlite::Connection,
    worker_id: &WorkerId,
    online_map: &HashMap<WorkerId, u64>,
) -> Result<WorkerDetailView, StoreError> {
    worker_detail_view(conn, worker_id, online_map, false, 0)
}

/// The tier an Admin may display for one Worker, when it exists.
pub fn stored_permission_tier(
    conn: &rusqlite::Connection,
    worker_id: &WorkerId,
) -> Result<PermissionTier, StoreError> {
    Ok(load_worker(conn, worker_id)?.permission_tier)
}
