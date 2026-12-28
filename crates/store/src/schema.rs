//! Hub SQLite initialization. Only an empty database receives the fresh catalog and
//! seeds. Existing databases must match the restore fingerprint before any cutover.

mod catalog;
mod migrate;
#[cfg(test)]
mod tests;

use protocol::DEFAULT_HUB_PROMPT;
use rusqlite::Connection;

use catalog::is_myrlet_database;
pub(crate) use catalog::REQUIRED_TABLES;

const SCHEMA: &str = include_str!("schema/core.sql");
const MESSAGING: &str = include_str!("schema/messaging.sql");

// The equality prefix serves filters and counts. The suffix matches the descending
// page order, including multiple Tasks created in the same millisecond.
const PAGE_INDEXES: &str = "
    CREATE INDEX IF NOT EXISTS idx_tasks_space_created ON tasks(space_id, created_at_ms, id);
    CREATE INDEX IF NOT EXISTS idx_tasks_status_created_id ON tasks(status, created_at_ms, id);";

/// Apply the connection pragmas and create the current schema on an empty database.
///
/// There is no format or schema version marker. The fresh DDL runs in one SQLite transaction:
/// a database that cannot accept the schema fails without leaving a partially created catalog
/// or seed row behind. A fresh installation seeds the editable Hub Prompt in that same
/// transaction and sets the persistent WAL journal mode.
///
/// An existing database carrying the full current Myrlet table fingerprint drops any obsolete
/// full-text search tables and triggers, cuts over legacy Coordination Group shell rows, then
/// switches to WAL journal mode. Any other non-empty database is left untouched, including its
/// journal mode; a foreign or incompatible pre-release database fails at first use and must be
/// exported and recreated by the operator.
pub fn initialize(conn: &Connection, seed_hub_prompt: bool) -> Result<(), rusqlite::Error> {
    let empty: bool = conn.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema)",
        [],
        |row| row.get(0),
    )?;
    for pragma in [
        "PRAGMA synchronous = FULL",
        "PRAGMA foreign_keys = ON",
        "PRAGMA busy_timeout = 5000",
    ] {
        apply(conn, pragma)?;
    }
    if !empty {
        if is_myrlet_database(conn)? {
            migrate::migrate(conn)?;
            apply(conn, "PRAGMA journal_mode = WAL")?;
        }
        return Ok(());
    }
    apply(conn, "PRAGMA journal_mode = WAL")?;
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA)?;
    tx.execute_batch(MESSAGING)?;
    tx.execute_batch(PAGE_INDEXES)?;
    if seed_hub_prompt {
        // A real initialization stamp: the UI renders `updatedAtMs` relative to now, and a
        // zero would present the freshly seeded default as thousands of days old.
        let now_ms = initialization_timestamp_ms();
        tx.execute(
            "INSERT OR IGNORE INTO prompts (id, text, created_at_ms, updated_at_ms) \
             VALUES ('hub', ?1, ?2, ?2)",
            rusqlite::params![DEFAULT_HUB_PROMPT, now_ms],
        )?;
    }
    tx.commit()
}

/// The wall-clock stamp for a row created by this initialization.
fn initialization_timestamp_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
        .max(1)
}

/// Execute one statement and drain any result rows, since pragmas differ in what they report.
fn apply(conn: &Connection, sql: &str) -> Result<(), rusqlite::Error> {
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query([])?;
    while rows.next()?.is_some() {}
    Ok(())
}
