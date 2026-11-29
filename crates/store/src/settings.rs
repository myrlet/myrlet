//! The single Security & Trust policy stored in the `hub_settings` row.

use rusqlite::{params, Connection, Transaction};

use myrlet_protocol::{HubEventEnvelope, SecurityTrustSettings, UpdateSecurityTrustRequest};

use crate::error::StoreError;
use crate::events::insert_event;

pub const EVENT_SECURITY_TRUST_UPDATED: &str = "settings.security_trust";

/// Read the stored policy; the schema always seeds the singleton row.
pub fn load_settings(conn: &Connection) -> Result<SecurityTrustSettings, StoreError> {
    let require_worker_approval: i64 = conn.query_row(
        "SELECT require_worker_approval FROM hub_settings WHERE singleton = 1",
        [],
        |row| row.get(0),
    )?;
    Ok(SecurityTrustSettings {
        require_worker_approval: require_worker_approval != 0,
    })
}

/// Read the Hub installation ID; the schema seeds exactly one stable `hub_` value.
pub fn load_hub_id(conn: &Connection) -> Result<String, StoreError> {
    let hub_id = conn.query_row(
        "SELECT hub_id FROM hub_settings WHERE singleton = 1",
        [],
        |row| row.get(0),
    )?;
    Ok(hub_id)
}

fn write_settings(tx: &Transaction<'_>, settings: SecurityTrustSettings) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE hub_settings SET require_worker_approval = ?1 WHERE singleton = 1",
        params![i64::from(settings.require_worker_approval)],
    )?;
    Ok(())
}

/// Merge a settings patch over the stored policy. Policies never act retroactively.
pub fn update_settings(
    conn: &mut Connection,
    request: &UpdateSecurityTrustRequest,
    now_ms: i64,
) -> Result<(SecurityTrustSettings, HubEventEnvelope), StoreError> {
    let tx = conn.transaction()?;
    let current = load_settings(&tx)?;
    let next = request.clone().merged_over(current);
    write_settings(&tx, next)?;
    let event = insert_event(
        &tx,
        EVENT_SECURITY_TRUST_UPDATED,
        &serde_json::json!({
            "requireWorkerApproval": next.require_worker_approval,
        }),
        now_ms,
    )?;
    tx.commit()?;
    Ok((next, event))
}
