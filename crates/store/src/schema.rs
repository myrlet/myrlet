//! Hub SQLite initialization. Only an empty database receives the fresh catalog and
//! seeds. Existing databases must match the restore fingerprint before any cutover.

mod catalog;
mod migrate;
#[cfg(test)]
mod tests;

use protocol::DEFAULT_HUB_PROMPT;
use rusqlite::{Connection, Transaction};

use catalog::is_myrlet_database;
pub(crate) use catalog::REQUIRED_TABLES;

const SCHEMA: &str = include_str!("schema/core.sql");
const MESSAGING: &str = include_str!("schema/messaging.sql");

// The equality prefix serves filters and counts. The suffix matches the descending
// page order, including multiple Tasks created in the same millisecond.
const PAGE_INDEXES: &str = "
    CREATE INDEX IF NOT EXISTS idx_tasks_space_created ON tasks(space_id, created_at_ms, id);
    CREATE INDEX IF NOT EXISTS idx_tasks_status_created_id ON tasks(status, created_at_ms, id);
    CREATE INDEX IF NOT EXISTS idx_tasks_parent_created ON tasks(parent_task_id, created_at_ms, id);
    CREATE INDEX IF NOT EXISTS idx_tasks_owner_created ON tasks(owner_worker_id, created_at_ms, id);";

// Mention routing and Space deletion probe JSON fields and Space references without
// loading the full catalog. The partial Role index matches its only live statuses and
// supplies the complete newest-first tie-breaking order.
const REFERENCE_INDEXES: &str = "
    CREATE INDEX IF NOT EXISTS idx_tasks_space_live_role
        ON tasks(
            space_id,
            json_extract(definition_json, '$.role'),
            updated_at_ms DESC,
            created_at_ms DESC,
            id DESC
        )
        WHERE status IN ('running', 'idle');
    CREATE INDEX IF NOT EXISTS idx_roles_space_id ON roles(space_id);
    CREATE INDEX IF NOT EXISTS idx_schedules_definition_space_id
        ON schedules(json_extract(definition_json, '$.spaceId'));";

// The Prometheus metrics query aggregates only Round usage counters. This covering index
// keeps it off the wide task_rounds rows while preserving exact row-level accumulation.
const ROUND_USAGE_INDEXES: &str = "
    CREATE INDEX IF NOT EXISTS idx_task_rounds_usage
        ON task_rounds(
            usage_input_tokens,
            usage_output_tokens,
            usage_cache_read_tokens,
            usage_cache_write_tokens,
            usage_reasoning_tokens
        );";

// Derived Task-wide Round statistics read only typed summary columns. This covering index
// keeps the batched aggregate off the wide task_rounds rows.
const ROUND_STATS_INDEXES: &str = "
    CREATE INDEX IF NOT EXISTS idx_task_rounds_stats
        ON task_rounds(
            task_id,
            number,
            started_at_ms,
            ended_at_ms,
            settled_received_at_ms,
            progress_known_steps,
            progress_completed_steps,
            has_usage,
            usage_input_tokens,
            usage_output_tokens,
            usage_cache_read_tokens,
            usage_cache_write_tokens,
            usage_reasoning_tokens
        );";

// Partial indexes serve archive retention, archive-filtered Task pages, the per-Task and
// per-Space Inbox summaries, and attention failure watermarks.
const PARTIAL_QUERY_INDEXES: &str = "
    CREATE INDEX IF NOT EXISTS idx_task_archives_unpruned_confirmed
        ON task_archives(confirmed_at_ms)
        WHERE pruned_at_ms IS NULL;
    CREATE INDEX IF NOT EXISTS idx_messages_inbox_task
        ON messages(task_id)
        WHERE in_inbox = 1;
    CREATE INDEX IF NOT EXISTS idx_messages_inbox_space_task
        ON messages(space_id, task_id)
        WHERE in_inbox = 1;
    CREATE INDEX IF NOT EXISTS idx_tasks_failed_terminal
        ON tasks(terminal_at_ms, id)
        WHERE status = 'failed' AND terminal_at_ms IS NOT NULL;
    CREATE INDEX IF NOT EXISTS idx_tasks_unarchived_created
        ON tasks(created_at_ms, id)
        WHERE archived_at_ms IS NULL;
    CREATE INDEX IF NOT EXISTS idx_tasks_archived_created
        ON tasks(created_at_ms, id)
        WHERE archived_at_ms IS NOT NULL;";

// Worker bearer authentication looks up a unique credential verifier, and enrollment
// redemption and retention pruning seek a pairing code's primary key, expiry, or consumption.
const AUTH_INDEXES: &str = "
    CREATE UNIQUE INDEX IF NOT EXISTS idx_workers_token_sha256 ON workers(token_sha256);
    CREATE INDEX IF NOT EXISTS idx_enrollment_codes_expires_at
        ON enrollment_codes(expires_at_ms);
    CREATE INDEX IF NOT EXISTS idx_enrollment_codes_consumed_at
        ON enrollment_codes(consumed_at_ms)
        WHERE consumed_at_ms IS NOT NULL;";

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
pub fn initialize(conn: &Connection, seed_hub_prompt: bool) -> rusqlite::Result<()> {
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
    if empty {
        apply(conn, "PRAGMA journal_mode = WAL")?;
        in_transaction(conn, |tx| create_catalog(tx, seed_hub_prompt))?;
    } else if is_myrlet_database(conn)? {
        in_transaction(conn, migrate::migrate)?;
        apply(conn, "PRAGMA journal_mode = WAL")?;
    }
    crate::usage_stats::register_u64_sum(conn)?;
    Ok(())
}

/// Keep all catalog changes atomic. Journal mode must change outside the transaction.
fn in_transaction(
    conn: &Connection,
    change: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<()>,
) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    change(&tx)?;
    tx.commit()
}

fn ensure_indexes(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(PAGE_INDEXES)?;
    tx.execute_batch(REFERENCE_INDEXES)?;
    tx.execute_batch(ROUND_USAGE_INDEXES)?;
    tx.execute_batch(ROUND_STATS_INDEXES)?;
    tx.execute_batch(PARTIAL_QUERY_INDEXES)?;
    tx.execute_batch(AUTH_INDEXES)
}

fn create_catalog(tx: &Transaction<'_>, seed_hub_prompt: bool) -> rusqlite::Result<()> {
    tx.execute_batch(SCHEMA)?;
    tx.execute_batch(MESSAGING)?;
    ensure_indexes(tx)?;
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
    Ok(())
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
fn apply(conn: &Connection, sql: &str) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query([])?;
    while rows.next()?.is_some() {}
    Ok(())
}
