//! Hub SQLite schema: the Task-centric tables, their indexes, and one settings row.
//!
//! `storage.md#tables` is the contract: there is no Delivery table, the claim, Result,
//! owner, activity summary, and run record live on the Task row itself.

use rusqlite::{Connection, OptionalExtension};

use protocol::DEFAULT_HUB_PROMPT;

/// Apply the durability pragmas and create the V1 schema.
///
/// The DDL runs in one SQLite transaction: a database that cannot accept the new
/// schema fails without leaving a partially created catalog or seed row behind. A fresh
/// installation seeds the editable Hub Prompt in that same transaction; an existing file
/// never seeds or replaces it.
pub fn initialize(conn: &Connection, seed_hub_prompt: bool) -> Result<(), rusqlite::Error> {
    for pragma in [
        "PRAGMA journal_mode = WAL",
        "PRAGMA synchronous = FULL",
        "PRAGMA foreign_keys = ON",
        "PRAGMA busy_timeout = 5000",
    ] {
        apply(conn, pragma)?;
    }
    let tx = conn.unchecked_transaction()?;
    reject_previous_schema(&tx)?;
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

/// Fail closed when an existing database predates the current schema.
///
/// `CREATE TABLE IF NOT EXISTS` never alters an existing table, so a database from an
/// earlier cutover would otherwise open and fail later on the first read. The documented
/// no-migration policy stays in force: the check runs before the DDL, changes nothing, and
/// rolls the whole initialization back. The operator must export content with the previous
/// CLI and start the Hub from a fresh `hub.sqlite`.
fn reject_previous_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    for legacy in ["workspaces", "skills", "skill_files", "context_bindings"] {
        if table_exists(conn, legacy)? {
            return Err(previous_schema(format!(
                "existing {legacy} table predates the scoped Prompt schema"
            )));
        }
    }
    if table_exists(conn, "tasks")? {
        let columns = columns(conn, "tasks")?;
        for required in [
            "space_id",
            "terminal_at_ms",
            "archived_at_ms",
            "run_end_outcome",
        ] {
            if !columns.iter().any(|column| column == required) {
                return Err(previous_schema(format!(
                    "existing tasks table lacks {required}"
                )));
            }
        }
    }
    if table_exists(conn, "prompts")? {
        let columns = columns(conn, "prompts")?;
        if !columns.iter().any(|column| column == "id") {
            return Err(previous_schema(
                "existing prompts table lacks the id column".to_string(),
            ));
        }
    }
    if table_exists(conn, "task_archives")? {
        let columns = columns(conn, "task_archives")?;
        // The received prefix moved out of the BLOB length into its own column; a database
        // created before that would otherwise open with an archive format the writer misreads.
        if !columns.iter().any(|column| column == "received_bytes") {
            return Err(previous_schema(
                "existing task_archives table lacks received_bytes".to_string(),
            ));
        }
    }
    Ok(())
}

fn previous_schema(detail: String) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(format!(
            "{detail}; export content with the previous CLI and start the Hub from a fresh hub.sqlite"
        )),
    )
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool, rusqlite::Error> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        )
        .optional()?;
    Ok(exists.is_some())
}

fn columns(conn: &Connection, table: &str) -> Result<Vec<String>, rusqlite::Error> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql)?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<_, _>>()?;
    Ok(columns)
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
    source_task_id         TEXT,
    space_id           TEXT NOT NULL REFERENCES spaces(id),
    title                  TEXT NOT NULL,
    definition_json        TEXT NOT NULL,
    status                 TEXT NOT NULL,
    owner_worker_id        TEXT,
    claimed_worker_id      TEXT,
    slot_id                TEXT,
    executor_kind          TEXT,
    claimed_at_ms          INTEGER,
    claimed_context_json   TEXT,
    cancel_state           TEXT,
    cancel_reason          TEXT,
    deliverable_summary    TEXT,
    deliverable_result_markdown TEXT,
    deliverable_result_sha256 TEXT,
    deliverable_result_observed_at_ms INTEGER,
    deliverable_result_recorded_at_ms INTEGER,
    run_executor_kind      TEXT,
    run_model              TEXT,
    run_session_id         TEXT,
    run_started_at_ms      INTEGER,
    run_ended_at_ms        INTEGER,
    run_end_outcome        TEXT,
    usage_input_tokens     INTEGER,
    usage_output_tokens    INTEGER,
    usage_cache_read_tokens INTEGER,
    usage_cache_write_tokens INTEGER,
    usage_reasoning_tokens INTEGER,
    created_at_ms          INTEGER NOT NULL,
    updated_at_ms          INTEGER NOT NULL,
    finished_at_ms         INTEGER,
    terminal_at_ms         INTEGER,
    archived_at_ms         INTEGER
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
    task_id      TEXT NOT NULL,
    seq          INTEGER NOT NULL,
    kind         TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    PRIMARY KEY (task_id, seq)
);

-- One losslessly compressed archive per Task. Rows exist only while bytes are being
-- received or after final verification. The Hub never deletes Task-associated archive
-- data through Task retention; the archive lives as long as its Task row.
CREATE TABLE IF NOT EXISTS task_archives (
    task_id         TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    compression     TEXT NOT NULL,
    data            BLOB NOT NULL,
    received_bytes  INTEGER NOT NULL DEFAULT 0,
    raw_length      INTEGER,
    raw_sha256      TEXT,
    created_at_ms   INTEGER NOT NULL,
    updated_at_ms   INTEGER NOT NULL,
    confirmed_at_ms INTEGER
);

-- One row per Artifact of a Task's one Deliverable. Bytes live under
-- hub/artifacts/{taskId}/{artifactId}; unconfirmed rows are not exposed in Task detail.
CREATE TABLE IF NOT EXISTS task_artifacts (
    task_id         TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    artifact_id     TEXT NOT NULL,
    name            TEXT NOT NULL,
    media_type      TEXT,
    size_bytes      INTEGER NOT NULL,
    sha256          TEXT NOT NULL,
    received_bytes  INTEGER NOT NULL DEFAULT 0,
    created_at_ms   INTEGER NOT NULL,
    confirmed_at_ms INTEGER,
    PRIMARY KEY (task_id, artifact_id)
);

-- One row per Link of a Task's one Deliverable: metadata only, never fetched.
CREATE TABLE IF NOT EXISTS task_links (
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    link_id TEXT NOT NULL,
    title   TEXT,
    url     TEXT NOT NULL,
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

-- The latest projection seeks the (worker_id, sample_seq) primary key in reverse order, so
-- no separate latest index is needed. Drop the retired index so an existing database
-- converges; this is metadata-only and never rewrites rows.
DROP INDEX IF EXISTS idx_worker_metric_samples_latest;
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
    hub_id                  TEXT NOT NULL,
    -- The one shared Web login credential verifier. A legacy randomly generated Web Admin
    -- Token stores its lowercase hex SHA-256; an operator-chosen passphrase stores a
    -- PBKDF2-HMAC-SHA256 verifier string. At most one credential is provisioned.
    web_admin_token_hash    TEXT
);

INSERT OR IGNORE INTO hub_settings (singleton, require_worker_approval, hub_id, web_admin_token_hash)
VALUES (1, 1, 'hub_' || lower(hex(randomblob(16))), NULL);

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
    response_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (op, caller, key)
);

CREATE INDEX IF NOT EXISTS idx_tasks_parent ON tasks(parent_task_id);
CREATE INDEX IF NOT EXISTS idx_tasks_root ON tasks(root_task_id);
CREATE INDEX IF NOT EXISTS idx_tasks_status_created ON tasks(status, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_tasks_space ON tasks(space_id);
-- Worker-scoped reads and task reads authorize by the committing claim.
CREATE INDEX IF NOT EXISTS idx_tasks_claimed ON tasks(claimed_worker_id);
-- The global Task List and Snapshot page read newest first with no filter; this index
-- supplies their exact `(created_at_ms DESC, id DESC)` order without a temporary B-tree.
CREATE INDEX IF NOT EXISTS idx_tasks_created ON tasks(created_at_ms, id);
-- Owner-scoped Task List filters.
CREATE INDEX IF NOT EXISTS idx_tasks_owner ON tasks(owner_worker_id);
-- The periodic archival sweep touches only not-yet-archived terminal Tasks.
CREATE INDEX IF NOT EXISTS idx_tasks_archive_sweep ON tasks(terminal_at_ms)
    WHERE archived_at_ms IS NULL AND terminal_at_ms IS NOT NULL;
-- Reverse dependency lookups (a Task's direct dependents) need their own index.
CREATE INDEX IF NOT EXISTS idx_task_deps_depends_on ON task_deps(depends_on_task_id);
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
    fn a_legacy_schema_fails_without_partially_rewriting_the_database() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (
                 id TEXT PRIMARY KEY,
                 parent_task_id TEXT,
                 root_task_id TEXT,
                 status TEXT,
                 created_at_ms INTEGER,
                 category TEXT
             );",
        )
        .unwrap();

        let error = initialize(&conn, false).expect_err("the legacy tasks table has no space_id");
        assert!(error.to_string().contains("space_id"), "{error}");

        // The failed DDL batch left no new table or seed row behind.
        assert!(!table_names(&conn).contains(&"spaces".to_string()));
        let spaces: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'spaces'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(spaces, 0);

        // The operator's legacy data is untouched: no destructive rewrite or drop.
        let mut stmt = conn.prepare("PRAGMA table_info(tasks)").unwrap();
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(columns.contains(&"category".to_string()));
        assert!(!columns.contains(&"space_id".to_string()));
    }

    #[test]
    fn the_immediately_previous_schema_is_rejected_at_startup() {
        let conn = Connection::open_in_memory().unwrap();
        // The previous V1 `tasks` table has every column the DDL indexes reference, but not
        // the new lifecycle stamps, so `CREATE TABLE IF NOT EXISTS` would silently keep it.
        conn.execute_batch(
            "CREATE TABLE tasks (
                 id TEXT PRIMARY KEY,
                 parent_task_id TEXT,
                 root_task_id TEXT,
                 space_id TEXT,
                 claimed_worker_id TEXT,
                 status TEXT,
                 created_at_ms INTEGER,
                 updated_at_ms INTEGER,
                 finished_at_ms INTEGER
             );",
        )
        .unwrap();

        let error = initialize(&conn, false).expect_err("the previous schema must fail closed");
        assert!(error.to_string().contains("terminal_at_ms"), "{error}");
        // The whole initialization rolled back: no partial catalog or seed rows.
        assert!(!table_names(&conn).contains(&"spaces".to_string()));
    }

    /// A database created before the Run Record's `runEndOutcome` column would silently keep
    /// its old table under `CREATE TABLE IF NOT EXISTS` and fail later on the first read, so it
    /// must fail closed at startup with the established fresh-Hub instruction.
    #[test]
    fn a_tasks_table_without_the_run_end_outcome_column_is_rejected() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (
                 id TEXT PRIMARY KEY,
                 parent_task_id TEXT,
                 root_task_id TEXT,
                 space_id TEXT,
                 status TEXT,
                 created_at_ms INTEGER,
                 updated_at_ms INTEGER,
                 terminal_at_ms INTEGER,
                 archived_at_ms INTEGER
             );",
        )
        .unwrap();

        let error = initialize(&conn, false).expect_err("the previous schema must fail closed");
        assert!(error.to_string().contains("run_end_outcome"), "{error}");
    }

    #[test]
    fn a_legacy_table_fails_closed_with_a_migration_instruction() {
        for legacy in ["workspaces", "skills", "skill_files", "context_bindings"] {
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch(&format!(
                "CREATE TABLE {legacy} (id TEXT PRIMARY KEY NOT NULL);"
            ))
            .unwrap();

            let error = initialize(&conn, false).expect_err("a legacy table must fail closed");
            assert!(error.to_string().contains(legacy), "{legacy}: {error}");
            assert!(
                error.to_string().contains("fresh hub.sqlite"),
                "{legacy}: {error}"
            );
            // The whole initialization rolled back: no partial catalog or seed rows.
            assert!(
                !table_names(&conn).contains(&"spaces".to_string()),
                "{legacy}"
            );
            let prompts: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'prompts'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(prompts, 0, "{legacy}");
        }
    }

    #[test]
    fn an_old_prompts_table_without_an_id_column_is_rejected() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE prompts (
                 name TEXT PRIMARY KEY NOT NULL,
                 text TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );",
        )
        .unwrap();

        let error =
            initialize(&conn, false).expect_err("the named prompt catalog must fail closed");
        assert!(error.to_string().contains("prompts"), "{error}");
        assert!(error.to_string().contains("fresh hub.sqlite"), "{error}");
        // No rewrite: the operator's prompts table keeps its original shape.
        let mut stmt = conn.prepare("PRAGMA table_info(prompts)").unwrap();
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(columns, ["name", "text", "created_at_ms", "updated_at_ms"]);
    }

    #[test]
    fn a_task_archives_table_without_the_received_prefix_is_rejected() {
        let conn = Connection::open_in_memory().unwrap();
        // The previous archive format kept the received length implicitly as the BLOB length;
        // opening it under the incremental-BLOB writer would misread the capacity tail.
        conn.execute_batch(
            "CREATE TABLE task_archives (
                 task_id TEXT PRIMARY KEY NOT NULL,
                 compression TEXT NOT NULL,
                 data BLOB NOT NULL,
                 raw_length INTEGER,
                 raw_sha256 TEXT,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 confirmed_at_ms INTEGER
             );",
        )
        .unwrap();

        let error = initialize(&conn, false).expect_err("the old archive table must fail closed");
        assert!(error.to_string().contains("received_bytes"), "{error}");
        assert!(error.to_string().contains("fresh hub.sqlite"), "{error}");
        assert!(!table_names(&conn).contains(&"spaces".to_string()));
    }

    #[test]
    fn a_fresh_database_gets_the_catalog_and_seed_in_one_commit() {
        let conn = Connection::open_in_memory().unwrap();
        initialize(&conn, false).unwrap();
        assert!(table_names(&conn).contains(&"spaces".to_string()));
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
