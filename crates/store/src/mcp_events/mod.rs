//! Durable Remote MCP Events subscriptions (`mcp-events.md`).
//!
//! Only dynamic subscription metadata and its sealed Standard Webhooks signing key live in
//! SQLite. Notification occurrences and delivery attempts stay in memory on the Hub.

mod subscriptions;

use protocol::EventFilter;
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::StoreError;

pub(crate) use subscriptions::{
    ensure_subscription_capacity, list_subscriptions, load_subscription,
    load_subscription_with_key, load_subscriptions_for_event, revoke_subscription,
    revoke_subscription_by_id, subscription_secret_matches, upsert_subscription,
};
pub use subscriptions::{NewSubscription, StoredSubscription};

/// Whether every resource named by one subscription filter is currently readable by the
/// global Admin/OAuth management principal.
pub(crate) fn filter_targets_visible(
    conn: &Connection,
    filter: &EventFilter,
) -> Result<bool, StoreError> {
    if let Some(space_id) = &filter.space_id {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM spaces WHERE id = ?1)",
            params![space_id.as_str()],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(false);
        }
    }
    if let Some(task_id) = &filter.task_id {
        let task_space: Option<String> = conn
            .query_row(
                "SELECT space_id FROM tasks WHERE id = ?1",
                params![task_id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(task_space) = task_space else {
            return Ok(false);
        };
        if filter
            .space_id
            .as_ref()
            .is_some_and(|space_id| space_id.as_str() != task_space)
        {
            return Ok(false);
        }
    }
    if let Some(worker_id) = &filter.worker_id {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM workers WHERE worker_id = ?1)",
            params![worker_id.as_str()],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(false);
        }
    }
    Ok(true)
}
