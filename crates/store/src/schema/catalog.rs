//! The shared restore/startup fingerprint and read-only catalog probes.

use rusqlite::{params, Connection};

/// Required tables of a recognized Myrlet Hub database. This fingerprint gates persistent
/// WAL conversion for existing databases and restore's database verification; an unsupported
/// or foreign database is left untouched.
pub(crate) const REQUIRED_TABLES: &[&str] = &[
    "admin_credentials",
    "capabilities",
    "document_revisions",
    "documents",
    "enrollment_codes",
    "hub_settings",
    "idempotency_keys",
    "inbox_answers",
    "mcp_event_subscriptions",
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
    "webhooks",
    "workers",
];

/// Whether an existing database carries the full Myrlet table fingerprint. A foreign or
/// unsupported database is left untouched, including its journal mode.
pub(super) fn is_myrlet_database(conn: &Connection) -> Result<bool, rusqlite::Error> {
    for table in REQUIRED_TABLES {
        if !table_exists(conn, table)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn table_exists(conn: &Connection, name: &str) -> Result<bool, rusqlite::Error> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        params![name],
        |row| row.get(0),
    )
}

pub(super) fn column_exists(
    conn: &Connection,
    table: &str,
    column: &str,
) -> Result<bool, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for name in columns {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}
