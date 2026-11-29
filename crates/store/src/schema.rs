//! Hub SQLite schema: eight tables, the query indexes, no triggers, and one settings row.

use rusqlite::Connection;

/// Apply the durability pragmas, create the V1 schema on a fresh file, and add any
/// Worker permission-tier column to an existing database.
pub fn initialize(conn: &Connection) -> Result<(), rusqlite::Error> {
    for pragma in [
        "PRAGMA journal_mode = WAL",
        "PRAGMA synchronous = FULL",
        "PRAGMA foreign_keys = ON",
        "PRAGMA busy_timeout = 5000",
    ] {
        apply(conn, pragma)?;
    }
    conn.execute_batch(SCHEMA)?;
    // A database created before the three-tier model keeps its Worker rows; the column
    // default gives every existing Worker the least-privileged `worker` tier.
    ensure_column(
        conn,
        "workers",
        "permission_tier",
        "TEXT NOT NULL DEFAULT 'worker'",
    )?;
    Ok(())
}

/// Add `column` when a pre-existing table lacks it; `CREATE TABLE IF NOT EXISTS` never
/// changes an existing table, so this is the whole in-place schema step.
fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    declaration: &str,
) -> Result<(), rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(1)? == column {
            return Ok(());
        }
    }
    drop(rows);
    drop(stmt);
    conn.execute_batch(&format!(
        "ALTER TABLE {table} ADD COLUMN {column} {declaration}"
    ))?;
    Ok(())
}

/// Execute one statement and drain any result rows, since pragmas differ in what they report.
fn apply(conn: &Connection, sql: &str) -> Result<(), rusqlite::Error> {
    let mut stmt = conn.prepare(sql)?;
    let mut rows = stmt.query([])?;
    while rows.next()?.is_some() {}
    Ok(())
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS tasks (
    id                 TEXT PRIMARY KEY NOT NULL,
    parent_task_id     TEXT,
    root_task_id       TEXT NOT NULL,
    depth              INTEGER NOT NULL,
    source_task_id     TEXT,
    status             TEXT NOT NULL,
    version            INTEGER NOT NULL,
    category           TEXT NOT NULL,
    title              TEXT NOT NULL,
    definition_json    TEXT NOT NULL,
    created_at_ms      INTEGER NOT NULL,
    updated_at_ms      INTEGER NOT NULL,
    finished_at_ms     INTEGER
);

CREATE TABLE IF NOT EXISTS task_deps (
    task_id            TEXT NOT NULL,
    depends_on_task_id TEXT NOT NULL,
    PRIMARY KEY (task_id, depends_on_task_id)
);

CREATE TABLE IF NOT EXISTS workers (
    worker_id          TEXT PRIMARY KEY NOT NULL,
    token_sha256       TEXT NOT NULL,
    revoked            INTEGER NOT NULL DEFAULT 0,
    approval           TEXT NOT NULL DEFAULT 'pending',
    permission_tier    TEXT NOT NULL DEFAULT 'worker',
    connection_epoch   INTEGER NOT NULL DEFAULT 0,
    inventory_revision INTEGER NOT NULL DEFAULT 0,
    inventory_json     TEXT,
    reported_revision  INTEGER,
    reported_config_json TEXT,
    applied_revision   INTEGER,
    applied_config_json  TEXT,
    revision_high_water INTEGER NOT NULL DEFAULT 0,
    last_seen_at_ms    INTEGER,
    created_at_ms      INTEGER NOT NULL,
    rotated_at_ms      INTEGER
);

CREATE TABLE IF NOT EXISTS hub_settings (
    singleton                     INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    require_worker_approval       INTEGER NOT NULL,
    require_configuration_apply   INTEGER NOT NULL,
    hub_id                        TEXT NOT NULL
);

INSERT OR IGNORE INTO hub_settings (singleton, require_worker_approval, require_configuration_apply, hub_id)
VALUES (1, 1, 1, 'hub_' || lower(hex(randomblob(16))));

CREATE TABLE IF NOT EXISTS enrollment_codes (
    code_sha256         TEXT PRIMARY KEY NOT NULL,
    suggested_worker_id TEXT,
    expires_at_ms       INTEGER NOT NULL,
    consumed_at_ms      INTEGER,
    created_at_ms       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS deliveries (
    id               TEXT PRIMARY KEY NOT NULL,
    task_id          TEXT NOT NULL,
    worker_id        TEXT NOT NULL,
    slot_id          TEXT NOT NULL,
    executor_id      TEXT,
    connection_epoch INTEGER NOT NULL,
    state            TEXT NOT NULL,
    cancel_state     TEXT,
    cancel_reason    TEXT,
    created_at_ms    INTEGER NOT NULL,
    updated_at_ms    INTEGER NOT NULL,
    result_markdown  TEXT,
    result_sha256    TEXT,
    result_recorded_at_ms INTEGER
);

-- One Task has at most one Delivery for its whole life; a claim is the only creator.
CREATE UNIQUE INDEX IF NOT EXISTS idx_deliveries_task_unique ON deliveries(task_id);

CREATE TABLE IF NOT EXISTS delivery_progress (
    delivery_id         TEXT PRIMARY KEY NOT NULL,
    task_id             TEXT NOT NULL,
    text                TEXT NOT NULL,
    observed_at_ms      INTEGER NOT NULL,
    first_received_at_ms INTEGER NOT NULL,
    received_at_ms      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS hub_events (
    seq           INTEGER PRIMARY KEY AUTOINCREMENT,
    kind          TEXT NOT NULL,
    payload_json  TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS idempotency_keys (
    op            TEXT NOT NULL,
    key           TEXT NOT NULL,
    request_sha256 TEXT NOT NULL,
    status_code   INTEGER NOT NULL,
    response_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (op, key)
);

CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_task_id);
CREATE INDEX IF NOT EXISTS idx_tasks_root ON tasks(root_task_id);
CREATE INDEX IF NOT EXISTS idx_tasks_status_created ON tasks(status, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_deliveries_worker_state ON deliveries(worker_id, state);
-- Worker-scoped read authorization joins Deliveries by owner without a state predicate.
CREATE INDEX IF NOT EXISTS idx_deliveries_worker_task ON deliveries(worker_id, task_id);
-- Reverse dependency lookups (a Task's direct dependents) need their own index.
CREATE INDEX IF NOT EXISTS idx_task_deps_depends_on ON task_deps(depends_on_task_id);
"#;
