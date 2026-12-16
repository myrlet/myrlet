//! Hub SQLite schema: the Task-centric tables, their indexes, and one settings row.
//!
//! `storage.md#tables` is the contract: there is no Delivery table, the claim, Result,
//! owner, activity summary, and run record live on the Task row itself.

use rusqlite::Connection;

use protocol::DEFAULT_HUB_PROMPT;

/// Apply the connection pragmas and create the current schema on an empty database.
///
/// There is no format or schema version marker and no migration path. The DDL runs in one
/// SQLite transaction: a database that cannot accept the schema fails without leaving a
/// partially created catalog or seed row behind. A fresh installation seeds the editable
/// Hub Prompt in that same transaction and sets the persistent WAL journal mode.
///
/// An existing non-empty database is opened as-is: no schema is created, migrated, or
/// validated, so an incompatible pre-release or foreign database fails at first use and
/// must be exported and recreated by the operator. Persistent journal mode is not changed
/// on such a database, so a foreign file is not rewritten.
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
        return Ok(());
    }
    apply(conn, "PRAGMA journal_mode = WAL")?;
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA)?;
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

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS spaces (
    id            TEXT PRIMARY KEY NOT NULL,
    name          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

INSERT OR IGNORE INTO spaces (id, name, created_at_ms, updated_at_ms)
VALUES ('general', 'General', 0, 0);

CREATE TABLE IF NOT EXISTS prompts (
    id            TEXT PRIMARY KEY NOT NULL,
    text          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tasks (
    id                     TEXT PRIMARY KEY NOT NULL,
    parent_task_id         TEXT,
    root_task_id           TEXT NOT NULL,
    depth                  INTEGER NOT NULL,
    source_task_id         TEXT REFERENCES tasks(id),
    space_id               TEXT NOT NULL REFERENCES spaces(id),
    title                  TEXT NOT NULL,
    definition_json        TEXT NOT NULL,
    status                 TEXT,
    trigger_at_ms          INTEGER AS (CASE WHEN status='draft' THEN json_extract(definition_json, '$.triggerAtMs') END),
    repeat_every_seconds   INTEGER AS (CASE WHEN status='draft' THEN json_extract(definition_json, '$.repeatEverySeconds') END),
    owner_worker_id        TEXT,
    cancel_state           TEXT,
    cancel_reason          TEXT,
    deliverable_result_markdown TEXT,
    deliverable_result_sha256 TEXT,
    deliverable_result_observed_at_ms INTEGER,
    deliverable_result_recorded_at_ms INTEGER,
    created_at_ms          INTEGER NOT NULL,
    updated_at_ms          INTEGER NOT NULL,
    finished_at_ms         INTEGER,
    terminal_at_ms         INTEGER,
    archived_at_ms         INTEGER
);

-- One claim per Task, retained until the Worker proves execution is gone (Finish) or
-- definitely never launched. `released_at_ms` frees the Slot; the row stays for history.
-- `last_rejected_request_id` is the durable correlation fence for an actionable idle start.
CREATE TABLE IF NOT EXISTS task_claims (
    task_id                  TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    worker_id                TEXT NOT NULL REFERENCES workers(worker_id),
    slot_id                  TEXT NOT NULL,
    executor_kind            TEXT NOT NULL,
    claimed_at_ms            INTEGER NOT NULL,
    claimed_context_json     TEXT NOT NULL,
    -- Ordered lifecycle report fence: the last contiguous sequence and its digest.
    lifecycle_seq            INTEGER NOT NULL DEFAULT 0,
    lifecycle_digest         TEXT,
    -- The accepted idle input that may open the next Round; cleared on Begin/Rejected.
    pending_start_request_id TEXT,
    -- The last request the serialized driver rejected; matches a `starting` wait, never idle.
    last_rejected_request_id TEXT,
    -- Retained run facts, independent of per-Round usage and of claim release.
    run_json                 TEXT,
    released_at_ms           INTEGER
);

-- At most one active claim per (worker, slot): Slot exclusivity is a database fact.
CREATE UNIQUE INDEX IF NOT EXISTS idx_task_claims_active_slot
    ON task_claims(worker_id, slot_id) WHERE released_at_ms IS NULL;
-- Worker-scoped reads and Task authorization key on the claim row.
CREATE INDEX IF NOT EXISTS idx_task_claims_worker ON task_claims(worker_id);

-- Declared dependency edges. A Task row is inserted before its edges, so the immediate
-- Task FKs are satisfiable in insertion order. `condition` is `finished` or `idle`;
-- readiness is always derived from these durable edges and the prerequisite's durable state.
CREATE TABLE IF NOT EXISTS task_dependencies (
    task_id            TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    depends_on_task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    condition          TEXT NOT NULL CHECK (condition IN ('finished', 'idle')),
    PRIMARY KEY (task_id, depends_on_task_id)
);

-- Explicit per-Space Worker grants. `general` grants collaborate to every approved Worker
-- without a row here; every other Space is restricted until an Admin writes one of these.
CREATE TABLE IF NOT EXISTS space_worker_grants (
    space_id       TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
    worker_id      TEXT NOT NULL REFERENCES workers(worker_id) ON DELETE CASCADE,
    access_level   TEXT NOT NULL CHECK (access_level IN ('read', 'execute', 'collaborate')),
    created_at_ms  INTEGER NOT NULL,
    updated_at_ms  INTEGER NOT NULL,
    PRIMARY KEY (space_id, worker_id)
);

CREATE INDEX IF NOT EXISTS idx_space_worker_grants_worker
    ON space_worker_grants(worker_id, space_id);

-- One row per contiguous interval of actual work. Round numbers are Task-local from 1.
-- Progress, Result text and Usage are Round-owned. None of them reference Activity.
CREATE TABLE IF NOT EXISTS task_rounds (
    task_id                  TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    number                   INTEGER NOT NULL,
    started_at_ms            INTEGER NOT NULL,
    ended_at_ms              INTEGER,
    reason                   TEXT,
    request_id               TEXT,
    usage_json               TEXT,
    progress_json            TEXT,
    progress_observed_at_ms  INTEGER,
    progress_first_accepted_at_ms INTEGER,
    progress_received_at_ms  INTEGER,
    result_text              TEXT,
    result_observed_at_ms    INTEGER,
    usage_observed_at_ms     INTEGER,
    PRIMARY KEY (task_id, number),
    CHECK (number > 0)
);

-- At most one open Round per Task.
CREATE UNIQUE INDEX IF NOT EXISTS idx_task_rounds_open
    ON task_rounds(task_id) WHERE ended_at_ms IS NULL;

-- Task-global Activity sequence. The canonical payload carries optional Round provenance;
-- the row has no Round foreign-key dependency.
CREATE TABLE IF NOT EXISTS task_activity (
    task_id      TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    seq          INTEGER NOT NULL,
    parent_seq   INTEGER,
    payload_json TEXT NOT NULL,
    PRIMARY KEY (task_id, seq)
);

-- Only verified whole archives enter SQLite.
CREATE TABLE task_archives (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    data BLOB NOT NULL,
    raw_length INTEGER NOT NULL,
    raw_sha256 TEXT NOT NULL,
    confirmed_at_ms INTEGER NOT NULL
);

-- One row per Artifact of a Task's one Deliverable. Bytes live under
-- hub/artifacts/{taskId}/{artifactId}; unconfirmed rows are not exposed in Task detail.
CREATE TABLE IF NOT EXISTS task_artifacts (
    task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    artifact_id         TEXT NOT NULL,
    name                TEXT NOT NULL,
    media_type          TEXT,
    size_bytes          INTEGER NOT NULL,
    sha256              TEXT NOT NULL,
    source_round_number INTEGER,
    created_at_ms       INTEGER NOT NULL,
    confirmed_at_ms     INTEGER,
    PRIMARY KEY (task_id, artifact_id)
);

-- One row per Link of a Task's one Deliverable: metadata only, never fetched.
CREATE TABLE IF NOT EXISTS task_links (
    task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    link_id             TEXT NOT NULL,
    title               TEXT,
    url                 TEXT NOT NULL,
    source_round_number INTEGER,
    PRIMARY KEY (task_id, link_id)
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

CREATE TABLE inbox_messages (
    id               TEXT PRIMARY KEY NOT NULL,
    sender_worker_id TEXT NOT NULL REFERENCES workers(worker_id),
    task_id          TEXT REFERENCES tasks(id),
    markdown         TEXT NOT NULL,
    created_at_ms    INTEGER NOT NULL,
    updated_at_ms    INTEGER NOT NULL,
    read_at_ms       INTEGER
);
CREATE INDEX idx_inbox_created ON inbox_messages(created_at_ms, id);
CREATE INDEX idx_inbox_sender ON inbox_messages(sender_worker_id, created_at_ms, id);
CREATE INDEX idx_tasks_due ON tasks(trigger_at_ms, id) WHERE trigger_at_ms IS NOT NULL;

-- Append-only Worker resource history. Every accepted sample is its own row; the latest
-- projection is `MAX(sample_seq)` per Worker and never overwrites an older sample.
CREATE TABLE IF NOT EXISTS worker_metric_samples (
    worker_id                   TEXT NOT NULL,
    sample_seq                  INTEGER NOT NULL,
    sampled_at_ms               INTEGER NOT NULL,
    interval_ms                 INTEGER NOT NULL,
    scope                       TEXT NOT NULL,
    cpu_usage_cores             REAL,
    cpu_capacity_cores          REAL,
    memory_used_bytes           INTEGER,
    memory_capacity_bytes       INTEGER,
    disk_total_bytes            INTEGER,
    disk_available_bytes        INTEGER,
    disk_read_bytes_per_second  REAL,
    disk_write_bytes_per_second REAL,
    accepted_at_ms              INTEGER NOT NULL,
    PRIMARY KEY (worker_id, sample_seq)
);

-- The time-range history read filters one Worker by its observation window.
CREATE INDEX IF NOT EXISTS idx_worker_metric_samples_time
    ON worker_metric_samples(worker_id, sampled_at_ms);
-- The retention sweep deletes only samples older than the raw retention window.
CREATE INDEX IF NOT EXISTS idx_worker_metric_samples_retention
    ON worker_metric_samples(accepted_at_ms);

CREATE TABLE IF NOT EXISTS capabilities (
    name          TEXT PRIMARY KEY NOT NULL,
    description   TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS hub_settings (
    singleton               INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    require_worker_approval INTEGER NOT NULL,
    -- The one shared Web login credential verifier. A legacy randomly generated Web Admin
    -- Token stores its lowercase hex SHA-256; an operator-chosen passphrase stores a
    -- PBKDF2-HMAC-SHA256 verifier string. At most one credential is provisioned.
    web_admin_token_hash    TEXT
);

INSERT OR IGNORE INTO hub_settings (singleton, require_worker_approval, web_admin_token_hash)
VALUES (1, 1, NULL);

-- One opaque random browser session credential per successful Web login, stored only as a
-- SHA-256 verifier. Rotation or clearance of the shared Web credential deletes every row,
-- so all previously issued browser sessions stop authenticating at once.
CREATE TABLE IF NOT EXISTS web_admin_sessions (
    session_sha256 TEXT PRIMARY KEY NOT NULL,
    created_at_ms  INTEGER NOT NULL
);

-- Independently revocable remote Admin CLI credentials: one SHA-256 verifier each,
-- never plaintext. Local Root is an OS capability and has no row here.
CREATE TABLE IF NOT EXISTS admin_credentials (
    credential_id TEXT PRIMARY KEY NOT NULL,
    token_sha256  TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

-- Short-lived one-time Device Authorization requests. The polling device code is stored
-- only as a SHA-256 verifier; the user code is a non-secret display identifier the
-- approving operator matches. `status` distinguishes pending, approved, denied, and
-- consumed requests.
CREATE TABLE IF NOT EXISTS admin_device_requests (
    request_id       TEXT PRIMARY KEY NOT NULL,
    device_code_hash TEXT NOT NULL,
    user_code        TEXT NOT NULL,
    status           TEXT NOT NULL,
    created_at_ms    INTEGER NOT NULL,
    expires_at_ms    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_admin_device_requests_created
    ON admin_device_requests(created_at_ms);
CREATE INDEX IF NOT EXISTS idx_admin_device_requests_expiry
    ON admin_device_requests(expires_at_ms);

CREATE TABLE IF NOT EXISTS enrollment_codes (
    code_sha256         TEXT PRIMARY KEY NOT NULL,
    suggested_worker_id TEXT,
    expires_at_ms       INTEGER NOT NULL,
    consumed_at_ms      INTEGER,
    created_at_ms       INTEGER NOT NULL
);


-- Durable Task-directed followUp inputs. This is the single source of truth for Task
-- inputs; the Admin Inbox notification table is separate. A row is pending until a drain
-- transaction assigns a shared batch_id and the Worker Control path accepts the batch.
CREATE TABLE IF NOT EXISTS task_inputs (
    id                   TEXT PRIMARY KEY NOT NULL,
    task_id              TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    request_id           TEXT NOT NULL,
    message              TEXT NOT NULL,
    after_round          INTEGER,
    source_task_id       TEXT REFERENCES tasks(id),
    source_round_number  INTEGER,
    created_by_worker_id TEXT REFERENCES workers(worker_id),
    status               TEXT NOT NULL CHECK (status IN ('pending','delivered','settled','failed','uncertain')),
    batch_id             TEXT,
    batch_round_number   INTEGER,
    target_round_number  INTEGER,
    outcome_reason       TEXT,
    resolution           TEXT,
    created_at_ms        INTEGER NOT NULL,
    updated_at_ms        INTEGER NOT NULL,
    delivered_at_ms      INTEGER,
    settled_at_ms        INTEGER,
    UNIQUE (task_id, request_id),
    CHECK (after_round IS NULL OR after_round > 0)
);
CREATE INDEX IF NOT EXISTS idx_task_inputs_pending
    ON task_inputs(task_id, status, created_at_ms, id);
CREATE INDEX IF NOT EXISTS idx_task_inputs_batch
    ON task_inputs(task_id, batch_id) WHERE batch_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS idempotency_keys (
    op            TEXT NOT NULL,
    caller        TEXT NOT NULL,
    key           TEXT NOT NULL,
    request_sha256 TEXT NOT NULL,
    response_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (op, caller, key)
);

CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_task_id);
CREATE INDEX IF NOT EXISTS idx_tasks_root ON tasks(root_task_id);
CREATE INDEX IF NOT EXISTS idx_tasks_status_created ON tasks(status, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_tasks_space ON tasks(space_id);
-- The global Task List and Snapshot page read newest first with no filter; this index
-- supplies their exact `(created_at_ms DESC, id DESC)` order without a temporary B-tree.
CREATE INDEX IF NOT EXISTS idx_tasks_created ON tasks(created_at_ms, id);
-- Owner-scoped Task List filters.
CREATE INDEX IF NOT EXISTS idx_tasks_owner ON tasks(owner_worker_id);
-- The periodic archival sweep touches only not-yet-archived terminal Tasks.
CREATE INDEX IF NOT EXISTS idx_tasks_archive_sweep ON tasks(terminal_at_ms)
    WHERE archived_at_ms IS NULL AND terminal_at_ms IS NOT NULL;
-- Reverse dependency lookups (a Task's direct dependents) need their own index.
CREATE INDEX IF NOT EXISTS idx_task_dependencies_depends_on ON task_dependencies(depends_on_task_id);
-- The retention sweep deletes idempotency keys by age.
CREATE INDEX IF NOT EXISTS idx_idempotency_keys_created ON idempotency_keys(created_at_ms);
-- The retention sweep deletes only abandoned receiving Artifacts, by age.
CREATE INDEX IF NOT EXISTS idx_task_artifacts_receiving ON task_artifacts(created_at_ms)
    WHERE confirmed_at_ms IS NULL;
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn table_names(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn an_existing_database_is_opened_as_is_without_a_format_marker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE evidence(value TEXT); INSERT INTO evidence VALUES ('keep')",
        )
        .unwrap();
        let before = std::fs::read(&path).unwrap();
        initialize(&conn, true).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 0, "initialization writes no format marker");
        let kept: String = conn
            .query_row("SELECT value FROM evidence", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kept, "keep");
        assert!(!table_names(&conn).contains(&"tasks".to_string()));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "opening a foreign database neither rewrites it nor changes its journal mode"
        );
    }

    #[test]
    fn a_fresh_database_gets_the_catalog_and_seed_in_one_commit() {
        let conn = Connection::open_in_memory().unwrap();
        initialize(&conn, false).unwrap();
        initialize(&conn, true).unwrap();
        assert!(table_names(&conn).contains(&"spaces".to_string()));
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 0, "initialization writes no format marker");
        let general: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM spaces WHERE id = 'general'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(general, 1);
    }
}
