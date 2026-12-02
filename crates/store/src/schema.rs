//! Hub SQLite schema: the Task-centric tables, their indexes, and one settings row.
//!
//! `storage.md#tables` is the contract: there is no Delivery table, the claim, Result,
//! owner, activity summary, and run record live on the Task row itself.

use rusqlite::Connection;

/// Apply the durability pragmas and create the V1 schema on a fresh file.
pub fn initialize(conn: &Connection) -> Result<(), rusqlite::Error> {
    for pragma in [
        "PRAGMA journal_mode = WAL",
        "PRAGMA synchronous = FULL",
        "PRAGMA foreign_keys = ON",
        "PRAGMA busy_timeout = 5000",
    ] {
        apply(conn, pragma)?;
    }
    conn.execute_batch(SCHEMA)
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
    id                     TEXT PRIMARY KEY NOT NULL,
    parent_task_id         TEXT,
    root_task_id           TEXT NOT NULL,
    depth                  INTEGER NOT NULL,
    source_task_id         TEXT,
    category               TEXT NOT NULL,
    title                  TEXT NOT NULL,
    definition_json        TEXT NOT NULL,
    status                 TEXT NOT NULL,
    owner_worker_id        TEXT,
    claimed_worker_id      TEXT,
    slot_id                TEXT,
    executor_kind          TEXT,
    claimed_at_ms          INTEGER,
    cancel_state           TEXT,
    cancel_reason          TEXT,
    result_markdown        TEXT,
    result_sha256          TEXT,
    result_observed_at_ms  INTEGER,
    result_recorded_at_ms  INTEGER,
    harness_summary        TEXT,
    run_executor_kind      TEXT,
    run_model              TEXT,
    run_session_id         TEXT,
    run_started_at_ms      INTEGER,
    run_ended_at_ms        INTEGER,
    usage_input_tokens     INTEGER,
    usage_output_tokens    INTEGER,
    usage_cache_read_tokens INTEGER,
    usage_cache_write_tokens INTEGER,
    usage_reasoning_tokens INTEGER,
    created_at_ms          INTEGER NOT NULL,
    updated_at_ms          INTEGER NOT NULL,
    finished_at_ms         INTEGER
);

CREATE TABLE IF NOT EXISTS task_deps (
    task_id            TEXT NOT NULL,
    depends_on_task_id TEXT NOT NULL,
    PRIMARY KEY (task_id, depends_on_task_id)
);

CREATE TABLE IF NOT EXISTS task_progress (
    task_id              TEXT PRIMARY KEY NOT NULL,
    document_json        TEXT NOT NULL,
    observed_at_ms       INTEGER NOT NULL,
    first_accepted_at_ms INTEGER NOT NULL,
    received_at_ms       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS task_activity (
    task_id  TEXT NOT NULL,
    seq      INTEGER NOT NULL,
    kind     TEXT NOT NULL,
    text     TEXT,
    name     TEXT,
    input    TEXT,
    output   TEXT,
    is_error INTEGER,
    status   TEXT,
    PRIMARY KEY (task_id, seq)
);

CREATE TABLE IF NOT EXISTS workers (
    worker_id        TEXT PRIMARY KEY NOT NULL,
    token_sha256     TEXT NOT NULL,
    revoked          INTEGER NOT NULL DEFAULT 0,
    approval         TEXT NOT NULL DEFAULT 'pending',
    permission_tier  TEXT NOT NULL DEFAULT 'worker',
    name             TEXT,
    roles_json       TEXT NOT NULL DEFAULT '[]',
    inventory_json   TEXT,
    last_seen_at_ms  INTEGER,
    created_at_ms    INTEGER NOT NULL,
    rotated_at_ms    INTEGER
);

CREATE TABLE IF NOT EXISTS capabilities (
    name          TEXT PRIMARY KEY NOT NULL,
    description   TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS hub_settings (
    singleton               INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    require_worker_approval INTEGER NOT NULL,
    hub_id                  TEXT NOT NULL
);

INSERT OR IGNORE INTO hub_settings (singleton, require_worker_approval, hub_id)
VALUES (1, 1, 'hub_' || lower(hex(randomblob(16))));

CREATE TABLE IF NOT EXISTS enrollment_codes (
    code_sha256         TEXT PRIMARY KEY NOT NULL,
    suggested_worker_id TEXT,
    expires_at_ms       INTEGER NOT NULL,
    consumed_at_ms      INTEGER,
    created_at_ms       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS hub_events (
    seq           INTEGER PRIMARY KEY AUTOINCREMENT,
    kind          TEXT NOT NULL,
    payload_json  TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS idempotency_keys (
    op            TEXT NOT NULL,
    caller        TEXT NOT NULL,
    key           TEXT NOT NULL,
    request_sha256 TEXT NOT NULL,
    status_code   INTEGER NOT NULL,
    response_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (op, caller, key)
);

CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_task_id);
CREATE INDEX IF NOT EXISTS idx_tasks_root ON tasks(root_task_id);
CREATE INDEX IF NOT EXISTS idx_tasks_status_created ON tasks(status, created_at_ms);
-- Worker-scoped reads and task reads authorize by the committing claim.
CREATE INDEX IF NOT EXISTS idx_tasks_claimed ON tasks(claimed_worker_id);
-- One Slot runs one Task: a live claim is unique per (Worker, Slot).
CREATE UNIQUE INDEX IF NOT EXISTS idx_tasks_active_claim
    ON tasks(claimed_worker_id, slot_id) WHERE status = 'dispatched';
-- Reverse dependency lookups (a Task's direct dependents) need their own index.
CREATE INDEX IF NOT EXISTS idx_task_deps_depends_on ON task_deps(depends_on_task_id);
"#;
