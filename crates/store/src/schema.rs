//! Hub SQLite schema: the Task-centric tables, their indexes, and one settings row.
//!
//! `storage.md#tables` is the contract: there is no Delivery table, the claim, Result,
//! owner, activity summary, and run record live on the Task row itself.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};

use protocol::DEFAULT_HUB_PROMPT;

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
            drop_legacy_search_schema(conn)?;
            cutover_legacy_coordination_rows(conn)?;
            cutover_admin_credential_columns(conn)?;
            ensure_extension_columns(conn)?;
            apply(conn, "PRAGMA journal_mode = WAL")?;
        }
        return Ok(());
    }
    apply(conn, "PRAGMA journal_mode = WAL")?;
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA)?;
    tx.execute_batch(TASK_ARCHIVES_DDL)?;
    tx.execute_batch(&messages_schema_sql())?;
    tx.execute_batch(MCP_EVENTS_SCHEMA)?;
    tx.execute_batch(WEBHOOKS_SCHEMA)?;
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

const MESSAGES_TABLE_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS messages (
    id               TEXT PRIMARY KEY NOT NULL,
    space_id         TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
    sender_kind      TEXT NOT NULL CHECK (sender_kind IN ('task', 'owner', 'admin')),
    sender_worker_id TEXT REFERENCES workers(worker_id),
    task_id          TEXT REFERENCES tasks(id),
    markdown         TEXT NOT NULL,
    decision_json    TEXT,
    mentions_json    TEXT NOT NULL DEFAULT '[]',
    deliveries_json  TEXT NOT NULL DEFAULT '[]',
    in_inbox         INTEGER NOT NULL DEFAULT 0 CHECK (in_inbox IN (0, 1)),
    visibility       TEXT NOT NULL DEFAULT 'space' CHECK (visibility IN ('space', 'inbox_only')),
    created_at_ms    INTEGER NOT NULL,
    read_at_ms       INTEGER,
    withdrawn_at_ms  INTEGER,
    CHECK (
        (sender_kind = 'task' AND task_id IS NOT NULL AND sender_worker_id IS NOT NULL)
        OR (sender_kind = 'owner' AND task_id IS NULL AND sender_worker_id IS NOT NULL)
        OR (sender_kind = 'admin' AND task_id IS NULL AND sender_worker_id IS NULL)
    )
);
"#;

const MESSAGES_INDEXES_DDL: &str = r#"
CREATE INDEX IF NOT EXISTS idx_messages_space
    ON messages(space_id, created_at_ms, id) WHERE visibility = 'space';
CREATE INDEX IF NOT EXISTS idx_messages_inbox
    ON messages(created_at_ms, id) WHERE in_inbox = 1;
CREATE INDEX IF NOT EXISTS idx_messages_sender
    ON messages(sender_worker_id, created_at_ms, id);
CREATE INDEX IF NOT EXISTS idx_messages_task
    ON messages(task_id, created_at_ms, id);
"#;

fn inbox_answers_ddl(table: &str) -> String {
    format!(
        r#"
CREATE TABLE {table} (
    message_id          TEXT PRIMARY KEY NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    choice_id           TEXT,
    text                TEXT,
    responder_kind      TEXT NOT NULL CHECK (responder_kind IN ('admin', 'worker')),
    responder_worker_id TEXT REFERENCES workers(worker_id),
    answered_at_ms      INTEGER NOT NULL,
    append_json         TEXT NOT NULL,
    CHECK ((choice_id IS NOT NULL) + (text IS NOT NULL) = 1),
    CHECK (
        (responder_kind = 'admin' AND responder_worker_id IS NULL)
        OR (responder_kind = 'worker' AND responder_worker_id IS NOT NULL)
    )
);
"#
    )
}

fn messages_schema_sql() -> String {
    format!(
        "{MESSAGES_TABLE_DDL}{MESSAGES_INDEXES_DDL}{}",
        inbox_answers_ddl("inbox_answers")
    )
}

/// Drop obsolete full-text search tables and synchronization triggers from a recognized
/// existing database before serving. The current schema has no search tables; this only
/// removes leftover pre-release objects and is a no-op on a current database.
const LEGACY_SEARCH_DROP: &str = r#"
DROP TRIGGER IF EXISTS task_search_ai;
DROP TRIGGER IF EXISTS task_search_ad;
DROP TRIGGER IF EXISTS task_search_au;
DROP TRIGGER IF EXISTS message_search_ai;
DROP TRIGGER IF EXISTS message_search_ad;
DROP TRIGGER IF EXISTS message_search_au;
DROP TRIGGER IF EXISTS document_search_ai;
DROP TRIGGER IF EXISTS document_search_ad;
DROP TRIGGER IF EXISTS document_search_au;
DROP TABLE IF EXISTS task_search;
DROP TABLE IF EXISTS message_search;
DROP TABLE IF EXISTS document_search;
DROP TABLE IF EXISTS search_state;
"#;

fn drop_legacy_search_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(LEGACY_SEARCH_DROP)?;
    tx.commit()
}

/// Whether an existing database carries the full Myrlet table fingerprint. A foreign or
/// unsupported database is left untouched, including its journal mode.
fn is_myrlet_database(conn: &Connection) -> Result<bool, rusqlite::Error> {
    for table in REQUIRED_TABLES {
        if !table_exists(conn, table)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Add the scoped-credential columns to a recognized database created by the immediately
/// preceding pre-release schema. Both additions happen in one transaction, so an error
/// never leaves a half-migrated `admin_credentials` table.
fn cutover_admin_credential_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
    let mut columns = HashSet::new();
    {
        let mut stmt = conn.prepare("PRAGMA table_info(admin_credentials)")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for row in rows {
            columns.insert(row?);
        }
    }
    if columns.contains("tier") && columns.contains("label") {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    if !columns.contains("tier") {
        tx.execute_batch(
            "ALTER TABLE admin_credentials ADD COLUMN tier TEXT NOT NULL DEFAULT 'admin' \
             CHECK (tier IN ('admin', 'owner', 'readonly'))",
        )?;
    }
    if !columns.contains("label") {
        tx.execute_batch("ALTER TABLE admin_credentials ADD COLUMN label TEXT")?;
    }
    tx.commit()
}

/// Remove legacy Coordination Group shell rows (`status IS NULL`) from an existing Hub
/// database in one transaction, promoting their children to the nearest surviving ancestor.
///
/// Coordination Groups had no execution state, claim, Round, dependency, or deliverable, so
/// deleting the shell rows and recomputing the surviving children's tree position is enough
/// to keep the Task Tree consistent under the unified ten-status model.
fn cutover_legacy_coordination_rows(conn: &Connection) -> Result<(), rusqlite::Error> {
    let has_legacy: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE status IS NULL)",
        [],
        |row| row.get(0),
    )?;
    if !has_legacy {
        return Ok(());
    }
    struct StoredTask {
        parent: Option<String>,
        root: String,
        depth: i64,
        legacy: bool,
    }
    fn effective_parent(
        mut parent: Option<String>,
        tasks: &HashMap<String, StoredTask>,
    ) -> Option<String> {
        let mut seen = HashSet::new();
        while let Some(id) = parent {
            if !seen.insert(id.clone()) {
                return None;
            }
            match tasks.get(&id) {
                Some(task) if task.legacy => parent = task.parent.clone(),
                Some(_) => return Some(id),
                None => return None,
            }
        }
        None
    }
    let tx = conn.unchecked_transaction()?;
    let mut tasks: HashMap<String, StoredTask> = HashMap::new();
    {
        let mut stmt = tx
            .prepare("SELECT id, parent_task_id, root_task_id, depth, status IS NULL FROM tasks")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, bool>(4)?,
            ))
        })?;
        for row in rows {
            let (id, parent, root, depth, legacy) = row?;
            tasks.insert(
                id,
                StoredTask {
                    parent,
                    root,
                    depth,
                    legacy,
                },
            );
        }
    }
    let survivors: Vec<String> = tasks
        .iter()
        .filter(|(_, task)| !task.legacy)
        .map(|(id, _)| id.clone())
        .collect();
    let new_parents: HashMap<String, Option<String>> = survivors
        .iter()
        .map(|id| {
            (
                id.clone(),
                effective_parent(tasks[id].parent.clone(), &tasks),
            )
        })
        .collect();
    for id in &survivors {
        let mut root = id.clone();
        let mut depth = 1_i64;
        let mut seen = HashSet::from([id.clone()]);
        let mut parent = new_parents.get(id).cloned().flatten();
        while let Some(parent_id) = parent {
            if !seen.insert(parent_id.clone()) {
                root = id.clone();
                depth = 1;
                break;
            }
            root = parent_id.clone();
            depth += 1;
            parent = new_parents.get(&parent_id).cloned().flatten();
        }
        let task = &tasks[id];
        let parent = new_parents.get(id).cloned().flatten();
        if task.parent == parent && task.root == root && task.depth == depth {
            continue;
        }
        tx.execute(
            "UPDATE tasks SET parent_task_id = ?1, root_task_id = ?2, depth = ?3 WHERE id = ?4",
            params![parent, root, depth, id],
        )?;
    }
    tx.execute(
        "UPDATE tasks SET source_task_id = NULL \
         WHERE source_task_id IN (SELECT id FROM tasks WHERE status IS NULL)",
        [],
    )?;
    tx.execute("DELETE FROM tasks WHERE status IS NULL", [])?;
    tx.commit()
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, rusqlite::Error> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        params![name],
        |row| row.get(0),
    )
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for name in columns {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Add columns introduced after a pre-release database was created. Existing rows keep
/// their data, and a current database is left unchanged.
fn ensure_extension_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
    let tx = conn.unchecked_transaction()?;
    if !column_exists(&tx, "enrollment_codes", "auto_approve")? {
        tx.execute_batch(
            "ALTER TABLE enrollment_codes ADD COLUMN auto_approve INTEGER NOT NULL DEFAULT 0 \
             CHECK (auto_approve IN (0, 1));",
        )?;
    }
    if !column_exists(&tx, "webhooks", "headers_nonce")? {
        tx.execute_batch("ALTER TABLE webhooks ADD COLUMN headers_nonce BLOB;")?;
    }
    if !column_exists(&tx, "webhooks", "headers_ciphertext")? {
        tx.execute_batch("ALTER TABLE webhooks ADD COLUMN headers_ciphertext BLOB;")?;
    }
    tx.commit()
}

/// Current metadata-only `task_archives` DDL.
const TASK_ARCHIVES_DDL: &str = r#"
CREATE TABLE task_archives (
    task_id           TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    storage_path      TEXT NOT NULL,
    compressed_length INTEGER NOT NULL,
    raw_length        INTEGER NOT NULL,
    raw_sha256        TEXT NOT NULL,
    confirmed_at_ms   INTEGER NOT NULL,
    updated_at_ms     INTEGER NOT NULL,
    pruned_at_ms      INTEGER
);
"#;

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

-- Fixed coordinator-only Markdown slots: hub:memory, space:<id>:board, and
-- space:<id>:memory. Space-scoped rows cascade-delete with their Space.
CREATE TABLE IF NOT EXISTS documents (
    id                   TEXT PRIMARY KEY NOT NULL,
    space_id             TEXT REFERENCES spaces(id) ON DELETE CASCADE,
    markdown             TEXT NOT NULL,
    revision             INTEGER NOT NULL CHECK (revision >= 1),
    updated_by_kind      TEXT NOT NULL CHECK (updated_by_kind IN ('admin', 'worker')),
    updated_by_worker_id TEXT REFERENCES workers(worker_id),
    updated_at_ms        INTEGER NOT NULL,
    CHECK (
        (space_id IS NULL AND id = 'hub:memory')
        OR (space_id IS NOT NULL AND (id = 'space:' || space_id || ':board' OR id = 'space:' || space_id || ':memory'))
    ),
    CHECK (
        (updated_by_kind = 'admin' AND updated_by_worker_id IS NULL)
        OR (updated_by_kind = 'worker' AND updated_by_worker_id IS NOT NULL)
    )
);

-- Prior Document snapshots retained for rollback; pruning keeps at most the five most
-- recent prior revisions per Document in the same write transaction.
CREATE TABLE IF NOT EXISTS document_revisions (
    doc_id               TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    revision             INTEGER NOT NULL CHECK (revision >= 1),
    markdown             TEXT NOT NULL,
    updated_by_kind      TEXT NOT NULL CHECK (updated_by_kind IN ('admin', 'worker')),
    updated_by_worker_id TEXT REFERENCES workers(worker_id),
    saved_at_ms          INTEGER NOT NULL,
    PRIMARY KEY (doc_id, revision),
    CHECK (
        (updated_by_kind = 'admin' AND updated_by_worker_id IS NULL)
        OR (updated_by_kind = 'worker' AND updated_by_worker_id IS NOT NULL)
    )
);

CREATE TABLE IF NOT EXISTS roles (
    name          TEXT PRIMARY KEY NOT NULL,
    description   TEXT NOT NULL DEFAULT '',
    prompt_key    TEXT,
    space_id      TEXT REFERENCES spaces(id),
    priority      INTEGER NOT NULL DEFAULT 1,
    tags_json     TEXT NOT NULL DEFAULT '[]',
    routing_json  TEXT NOT NULL DEFAULT '{}',
    execution_json TEXT NOT NULL DEFAULT '{}',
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
    handle                 TEXT,
    priority               INTEGER NOT NULL DEFAULT 1 CHECK (priority IN (0, 1, 2)),
    title                  TEXT NOT NULL,
    definition_json        TEXT NOT NULL,
    status                 TEXT NOT NULL,
    owner_worker_id        TEXT,
    created_by_worker_id   TEXT,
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
    archived_at_ms         INTEGER,
    failure_diagnostic     TEXT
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
    access_level   TEXT NOT NULL CHECK (access_level IN ('read', 'collaborate')),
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
    settled_received_at_ms   INTEGER,
    reason                   TEXT,
    request_id               TEXT,
    progress_json            TEXT,
    progress_known_steps     INTEGER NOT NULL DEFAULT 0 CHECK (progress_known_steps >= 0),
    progress_completed_steps INTEGER NOT NULL DEFAULT 0 CHECK (progress_completed_steps >= 0),
    progress_observed_at_ms  INTEGER,
    progress_first_accepted_at_ms INTEGER,
    progress_received_at_ms  INTEGER,
    result_text              TEXT,
    has_result               INTEGER NOT NULL DEFAULT 0 CHECK (has_result IN (0, 1)),
    result_observed_at_ms    INTEGER,
    has_usage                INTEGER NOT NULL DEFAULT 0 CHECK (has_usage IN (0, 1)),
    -- Unsigned 64-bit counters keep the exact u64 bit pattern in SQLite's signed 64-bit
    -- INTEGER; Rust decodes the bits back to u64 so the full wire range round-trips.
    usage_input_tokens       INTEGER,
    usage_output_tokens      INTEGER,
    usage_cache_read_tokens  INTEGER,
    usage_cache_write_tokens INTEGER,
    usage_reasoning_tokens   INTEGER,
    usage_observed_at_ms     INTEGER,
    -- Optional tool-call telemetry; NULL on rows from before it was observed.
    tool_duration_ms         INTEGER CHECK (tool_duration_ms >= 0),
    tool_call_count          INTEGER CHECK (tool_call_count >= 0),
    tool_error_count         INTEGER CHECK (tool_error_count >= 0),
    tool_observed_at_ms      INTEGER,
    PRIMARY KEY (task_id, number),
    CHECK (number > 0)
);

-- At most one open Round per Task.
CREATE UNIQUE INDEX IF NOT EXISTS idx_task_rounds_open
    ON task_rounds(task_id) WHERE ended_at_ms IS NULL;

-- Task-global Activity sequence. The canonical payload carries optional Round provenance;
-- the row has no Round foreign-key dependency.
CREATE TABLE IF NOT EXISTS task_activity (
    task_id        TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    seq            INTEGER NOT NULL,
    parent_seq     INTEGER,
    payload_json   TEXT NOT NULL,
    -- Hub-assigned first-successful-insert receipt time. Immutable on upsert; historical
    -- rows with unknown receipt stay NULL and are never backfilled.
    received_at_ms INTEGER,
    PRIMARY KEY (task_id, seq)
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
    draining         INTEGER NOT NULL DEFAULT 0 CHECK (draining IN (0, 1)),
    name             TEXT,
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
    -- The one shared Web login credential verifier. A legacy randomly generated Web Admin
    -- Token stores its lowercase hex SHA-256; an operator-chosen passphrase stores a
    -- PBKDF2-HMAC-SHA256 verifier string. At most one credential is provisioned.
    web_admin_token_hash    TEXT,
    -- Nullable runtime overrides; NULL falls back to the hub.yaml startup default.
    archive_retention_days INTEGER
        CHECK (archive_retention_days IS NULL OR archive_retention_days > 0),
    mcp_mode TEXT
        CHECK (mcp_mode IS NULL OR mcp_mode IN ('read_only', 'light_actions', 'full')),
    mcp_allow_admin_token INTEGER
        CHECK (mcp_allow_admin_token IS NULL OR mcp_allow_admin_token IN (0, 1)),
    mcp_oauth_allowed_subjects_json TEXT,
    mcp_oauth_allowed_emails_json TEXT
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

-- Independently revocable remote CLI/API credentials: one SHA-256 verifier each,
-- never plaintext. Local Root is an OS capability and has no row here.
CREATE TABLE IF NOT EXISTS admin_credentials (
    credential_id TEXT PRIMARY KEY NOT NULL,
    token_sha256  TEXT NOT NULL,
    tier          TEXT NOT NULL DEFAULT 'admin'
                  CHECK (tier IN ('admin', 'owner', 'readonly')),
    label         TEXT,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS enrollment_codes (
    code_sha256         TEXT PRIMARY KEY NOT NULL,
    suggested_worker_id TEXT,
    auto_approve        INTEGER NOT NULL DEFAULT 0 CHECK (auto_approve IN (0, 1)),
    expires_at_ms       INTEGER NOT NULL,
    consumed_at_ms      INTEGER,
    created_at_ms       INTEGER NOT NULL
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
CREATE INDEX IF NOT EXISTS idx_tasks_status_created ON tasks(status, created_at_ms);
-- The claim and wakeup scans order queued Tasks by priority then FIFO arrival; this index
-- supplies `(priority DESC, created_at_ms ASC, id ASC)` for one status without sorting.
CREATE INDEX IF NOT EXISTS idx_tasks_queued_order
    ON tasks(status, priority DESC, created_at_ms, id);
CREATE INDEX IF NOT EXISTS idx_tasks_space ON tasks(space_id);
-- Readable handles are unique per Space only while the Task is non-terminal.
CREATE UNIQUE INDEX IF NOT EXISTS idx_tasks_space_active_handle
    ON tasks(space_id, handle)
    WHERE handle IS NOT NULL AND status NOT IN ('finished', 'failed', 'cancelled');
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
-- Standalone Schedules: a Task Definition template with a next trigger time and optional
-- repeat interval. Due firing creates a normal Task transactionally with a durable
-- per-occurrence identity (`schedule_occurrences`), preventing duplicate Tasks for one
-- occurrence across restart or concurrent due scans.
CREATE TABLE IF NOT EXISTS schedules (
    id                    TEXT PRIMARY KEY NOT NULL,
    name                  TEXT NOT NULL,
    definition_json       TEXT NOT NULL,
    next_trigger_at_ms    INTEGER,
    repeat_every_seconds  INTEGER,
    enabled               INTEGER NOT NULL DEFAULT 1,
    created_by_worker_id  TEXT,
    created_at_ms         INTEGER NOT NULL,
    updated_at_ms         INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_schedules_due
    ON schedules(next_trigger_at_ms, id)
    WHERE enabled = 1 AND next_trigger_at_ms IS NOT NULL;

-- Durable per-occurrence identity: one Schedule occurrence instant can create at most one
-- Task. The Task ID and occurrence are written in the same transaction as the Task.
CREATE TABLE IF NOT EXISTS schedule_occurrences (
    schedule_id       TEXT NOT NULL REFERENCES schedules(id) ON DELETE CASCADE,
    occurrence_at_ms  INTEGER NOT NULL,
    task_id           TEXT NOT NULL REFERENCES tasks(id),
    created_at_ms     INTEGER NOT NULL,
    PRIMARY KEY (schedule_id, occurrence_at_ms)
);
-- The retention sweep deletes only abandoned receiving Artifacts, by age.
CREATE INDEX IF NOT EXISTS idx_task_artifacts_receiving ON task_artifacts(created_at_ms)
    WHERE confirmed_at_ms IS NULL;
"#;

/// Remote MCP Events subscriptions (`mcp-events.md`). The subscription row owns the
/// encrypted Standard Webhooks signing key; delivery attempts stay in memory.
const MCP_EVENTS_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS mcp_event_subscriptions (
    id                TEXT PRIMARY KEY NOT NULL,
    principal_kind    TEXT NOT NULL CHECK (principal_kind IN ('admin', 'oauth')),
    principal_id      TEXT NOT NULL,
    event_name        TEXT NOT NULL,
    filter_json       TEXT NOT NULL,
    callback_url      TEXT NOT NULL,
    secret_nonce      BLOB NOT NULL,
    secret_ciphertext BLOB NOT NULL,
    secret_version    INTEGER NOT NULL DEFAULT 1 CHECK (secret_version >= 1),
    created_at_ms     INTEGER NOT NULL,
    updated_at_ms     INTEGER NOT NULL,
    expires_at_ms     INTEGER NOT NULL,
    revoked_at_ms     INTEGER
);

CREATE INDEX IF NOT EXISTS idx_mcp_event_subscriptions_event
    ON mcp_event_subscriptions(event_name)
    WHERE revoked_at_ms IS NULL;
CREATE INDEX IF NOT EXISTS idx_mcp_event_subscriptions_principal
    ON mcp_event_subscriptions(principal_kind, principal_id);
"#;

/// Dynamic outbound webhook definitions (`webhooks.md`). Static `hub.yaml` webhooks stay in
/// configuration; only SQLite-managed entries live here. Secret and bearer material are
/// sealed with the shared Hub-local AES-256-GCM master key.
const WEBHOOKS_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS webhooks (
    id                 TEXT PRIMARY KEY NOT NULL,
    url                TEXT NOT NULL,
    events_json        TEXT NOT NULL,
    space_id           TEXT,
    task_id            TEXT,
    worker_id          TEXT,
    enabled            INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    secret_nonce       BLOB,
    secret_ciphertext  BLOB,
    bearer_nonce       BLOB,
    bearer_ciphertext  BLOB,
    headers_nonce      BLOB,
    headers_ciphertext BLOB,
    created_at_ms      INTEGER NOT NULL,
    updated_at_ms      INTEGER NOT NULL
);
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

    fn table_columns(conn: &Connection, table: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap();
        stmt.query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn a_fresh_database_gets_the_catalog_and_seed_in_one_commit() {
        let conn = Connection::open_in_memory().unwrap();
        initialize(&conn, true).unwrap();
        initialize(&conn, false).unwrap();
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
        let prompt: i64 = conn
            .query_row("SELECT COUNT(*) FROM prompts WHERE id = 'hub'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(prompt, 1);
        let names = table_names(&conn);
        for expected in [
            "documents",
            "document_revisions",
            "schedules",
            "schedule_occurrences",
            "tasks",
            "task_rounds",
            "task_claims",
            "messages",
            "inbox_answers",
            "admin_credentials",
            "mcp_event_subscriptions",
            "webhooks",
        ] {
            assert!(
                names.contains(&expected.to_string()),
                "missing {expected}: {names:?}"
            );
        }
        for removed in [
            "admin_device_requests",
            "worker_metric_samples",
            "mcp_event_deliveries",
            "inbox_messages",
            "search_state",
            "task_search",
            "message_search",
            "document_search",
        ] {
            assert!(
                !names.contains(&removed.to_string()),
                "removed table {removed} remains: {names:?}"
            );
        }
        let task_columns = table_columns(&conn, "tasks");
        for removed in ["trigger_at_ms", "repeat_every_seconds"] {
            assert!(!task_columns.contains(&removed.to_string()), "{removed}");
        }
        for expected in [
            "created_by_worker_id",
            "handle",
            "priority",
            "failure_diagnostic",
        ] {
            assert!(
                task_columns.contains(&expected.to_string()),
                "missing Task column {expected}: {task_columns:?}"
            );
        }
        let message_columns = table_columns(&conn, "messages");
        assert!(!message_columns.contains(&"updated_at_ms".to_string()));
        for expected in [
            "space_id",
            "sender_kind",
            "mentions_json",
            "deliveries_json",
            "in_inbox",
            "visibility",
            "read_at_ms",
            "decision_json",
            "withdrawn_at_ms",
        ] {
            assert!(
                message_columns.contains(&expected.to_string()),
                "{expected}"
            );
        }
        let messages_sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'messages'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            messages_sql.contains("'task'")
                && messages_sql.contains("'owner'")
                && messages_sql.contains("'admin'")
        );
        assert!(messages_sql.contains("'space'") && messages_sql.contains("'inbox_only'"));
        let grants_sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'space_worker_grants'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(grants_sql.contains("'read'") && grants_sql.contains("'collaborate'"));
        assert!(!grants_sql.contains("'execute'"), "{grants_sql}");
        let round_columns = table_columns(&conn, "task_rounds");
        for expected in [
            "progress_known_steps",
            "progress_completed_steps",
            "has_result",
            "has_usage",
            "usage_input_tokens",
            "usage_output_tokens",
            "usage_cache_read_tokens",
            "usage_cache_write_tokens",
            "usage_reasoning_tokens",
            "tool_duration_ms",
            "tool_call_count",
            "tool_error_count",
            "tool_observed_at_ms",
        ] {
            assert!(
                round_columns.contains(&expected.to_string()),
                "missing Round column {expected}: {round_columns:?}"
            );
        }
        assert!(!round_columns.contains(&"usage_json".to_string()));
        let hub_columns = table_columns(&conn, "hub_settings");
        for expected in [
            "archive_retention_days",
            "mcp_mode",
            "mcp_allow_admin_token",
            "mcp_oauth_allowed_subjects_json",
            "mcp_oauth_allowed_emails_json",
        ] {
            assert!(
                hub_columns.contains(&expected.to_string()),
                "missing hub_settings column {expected}: {hub_columns:?}"
            );
        }
        assert!(table_columns(&conn, "workers").contains(&"draining".to_string()));
        let archive_columns = table_columns(&conn, "task_archives");
        assert!(!archive_columns.contains(&"data".to_string()));
        for expected in [
            "storage_path",
            "compressed_length",
            "raw_length",
            "raw_sha256",
            "confirmed_at_ms",
            "updated_at_ms",
            "pruned_at_ms",
        ] {
            assert!(
                archive_columns.contains(&expected.to_string()),
                "missing task_archives column {expected}: {archive_columns:?}"
            );
        }
        let handle_index: String = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type = 'index' \
                 AND name = 'idx_tasks_space_active_handle'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(handle_index.contains("failed"), "{handle_index}");
        let queued_index: String = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type = 'index' \
                 AND name = 'idx_tasks_queued_order'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(queued_index.contains("priority DESC"), "{queued_index}");
        assert!(is_myrlet_database(&conn).unwrap());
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
    fn foreign_database_with_tasks_and_spaces_tables_is_opened_as_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks(item TEXT); INSERT INTO tasks VALUES ('foreign-task'); \
             CREATE TABLE spaces(room TEXT); INSERT INTO spaces VALUES ('foreign-space');",
        )
        .unwrap();
        let before = std::fs::read(&path).unwrap();
        initialize(&conn, true).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "delete");
        let task: String = conn
            .query_row("SELECT item FROM tasks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(task, "foreign-task");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "a foreign database with common tasks/spaces names must stay byte-identical"
        );
        let names = table_names(&conn);
        assert!(!names.contains(&"mcp_event_subscriptions".to_string()));
        assert!(!names.contains(&"mcp_event_deliveries".to_string()));
        assert!(!names.contains(&"webhooks".to_string()));
    }

    #[test]
    fn an_incompatible_pre_release_database_is_opened_as_is_without_migration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            initialize(&conn, false).unwrap();
            conn.execute_batch("DROP TABLE webhooks; PRAGMA journal_mode = DELETE;")
                .unwrap();
            conn.execute(
                "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) \
                 VALUES ('kept', 'Kept', 1, 1)",
                [],
            )
            .unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        let conn = Connection::open(&path).unwrap();
        initialize(&conn, false).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "delete");
        assert!(!table_exists(&conn, "webhooks").unwrap());
        let kept: String = conn
            .query_row("SELECT name FROM spaces WHERE id = 'kept'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(kept, "Kept");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "an incompatible pre-release database must not be migrated or rewritten"
        );
    }

    #[test]
    fn a_corrupt_database_file_is_rejected_without_rewriting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub.sqlite");
        std::fs::write(&path, b"not a sqlite database").unwrap();
        let before = std::fs::read(&path).unwrap();
        let conn = Connection::open(&path).unwrap();
        let error = initialize(&conn, false).unwrap_err();
        assert!(error.to_string().contains("not a database"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn an_existing_myrlet_database_switches_to_wal_mode_and_reopens_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            initialize(&conn, true).unwrap();
            conn.execute(
                "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) \
                 VALUES ('kept', 'Kept', 1, 1)",
                [],
            )
            .unwrap();
            // A restored or VACUUM INTO copy can reopen in rollback-journal mode.
            let mode: String = conn
                .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
                .unwrap();
            assert_eq!(mode.to_ascii_lowercase(), "delete");
        }
        let conn = Connection::open(&path).unwrap();
        initialize(&conn, false).unwrap();
        initialize(&conn, false).unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        let general: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM spaces WHERE id = 'general'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(general, 1);
        let kept: String = conn
            .query_row("SELECT name FROM spaces WHERE id = 'kept'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(kept, "Kept");
        let prompt: i64 = conn
            .query_row("SELECT COUNT(*) FROM prompts WHERE id = 'hub'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(prompt, 1);
        assert!(is_myrlet_database(&conn).unwrap());
    }

    #[test]
    fn an_existing_database_drops_legacy_search_tables_and_triggers_on_initialize() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub.sqlite");
        let conn = Connection::open(&path).unwrap();
        initialize(&conn, false).unwrap();
        conn.execute(
            "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) \
             VALUES ('kept', 'Kept', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE task_search USING fts5(title); \
             CREATE VIRTUAL TABLE message_search USING fts5(markdown); \
             CREATE VIRTUAL TABLE document_search USING fts5(markdown); \
             CREATE TABLE search_state (singleton INTEGER PRIMARY KEY NOT NULL, \
                 rebuild_pending INTEGER NOT NULL DEFAULT 0); \
             CREATE TRIGGER task_search_ai AFTER INSERT ON tasks BEGIN \
                 INSERT INTO task_search(rowid, title) VALUES (new.rowid, new.title); END; \
             CREATE TRIGGER task_search_ad AFTER DELETE ON tasks BEGIN \
                 DELETE FROM task_search WHERE rowid = old.rowid; END; \
             CREATE TRIGGER task_search_au AFTER UPDATE OF title ON tasks BEGIN \
                 UPDATE task_search SET title = new.title WHERE rowid = new.rowid; END; \
             CREATE TRIGGER message_search_ai AFTER INSERT ON messages BEGIN \
                 INSERT INTO message_search(rowid, markdown) VALUES (new.rowid, new.markdown); END; \
             CREATE TRIGGER message_search_ad AFTER DELETE ON messages BEGIN \
                 DELETE FROM message_search WHERE rowid = old.rowid; END; \
             CREATE TRIGGER message_search_au AFTER UPDATE OF markdown ON messages BEGIN \
                 UPDATE message_search SET markdown = new.markdown WHERE rowid = new.rowid; END; \
             CREATE TRIGGER document_search_ai AFTER INSERT ON documents BEGIN \
                 INSERT INTO document_search(rowid, markdown) VALUES (new.rowid, new.markdown); END; \
             CREATE TRIGGER document_search_ad AFTER DELETE ON documents BEGIN \
                 DELETE FROM document_search WHERE rowid = old.rowid; END; \
             CREATE TRIGGER document_search_au AFTER UPDATE OF markdown ON documents BEGIN \
                 UPDATE document_search SET markdown = new.markdown WHERE rowid = new.rowid; END;",
        )
        .unwrap();
        assert!(table_exists(&conn, "task_search").unwrap());
        assert!(table_exists(&conn, "search_state").unwrap());

        initialize(&conn, false).unwrap();
        initialize(&conn, false).unwrap();

        for table in [
            "task_search",
            "message_search",
            "document_search",
            "search_state",
        ] {
            assert!(
                !table_exists(&conn, table).unwrap(),
                "legacy table {table} remains"
            );
        }
        let triggers: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'trigger' \
                 AND (name LIKE 'task_search_%' OR name LIKE 'message_search_%' \
                 OR name LIKE 'document_search_%')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 0, "legacy search triggers remain");
        let leftovers: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_schema WHERE name LIKE 'task_search%' \
                 OR name LIKE 'message_search%' OR name LIKE 'document_search%' \
                 OR name = 'search_state'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(leftovers, 0, "legacy search schema objects remain");
        let kept: String = conn
            .query_row("SELECT name FROM spaces WHERE id = 'kept'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(kept, "Kept");
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        assert!(is_myrlet_database(&conn).unwrap());
    }

    fn legacy_database_with_nullable_task_status() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        let legacy_schema = SCHEMA.replace(
            "    status                 TEXT NOT NULL,",
            "    status                 TEXT,",
        );
        assert_ne!(legacy_schema, SCHEMA);
        conn.execute_batch(&legacy_schema).unwrap();
        conn.execute_batch(TASK_ARCHIVES_DDL).unwrap();
        conn.execute_batch(&messages_schema_sql()).unwrap();
        conn.execute_batch(MCP_EVENTS_SCHEMA).unwrap();
        conn.execute_batch(WEBHOOKS_SCHEMA).unwrap();
        conn
    }

    fn insert_legacy_task(
        conn: &Connection,
        id: &str,
        parent: Option<&str>,
        root: &str,
        depth: i64,
        status: Option<&str>,
        source: Option<&str>,
    ) {
        conn.execute(
            "INSERT INTO tasks (id, parent_task_id, root_task_id, depth, source_task_id, \
             space_id, title, definition_json, status, created_at_ms, updated_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, 'general', ?1, ?6, ?7, 1, 1)",
            params![
                id,
                parent,
                root,
                depth,
                source,
                serde_json::json!({ "title": id, "prompt": "p" }).to_string(),
                status
            ],
        )
        .unwrap();
    }

    #[test]
    fn legacy_coordination_shell_rows_are_cut_over_and_children_reparented() {
        let conn = legacy_database_with_nullable_task_status();
        insert_legacy_task(
            &conn,
            "PARENT0000000001",
            None,
            "PARENT0000000001",
            1,
            Some("finished"),
            None,
        );
        insert_legacy_task(
            &conn,
            "GROUP00000000002",
            Some("PARENT0000000001"),
            "PARENT0000000001",
            2,
            None,
            None,
        );
        insert_legacy_task(
            &conn,
            "CHILD00000000003",
            Some("GROUP00000000002"),
            "PARENT0000000001",
            3,
            Some("queued"),
            None,
        );
        insert_legacy_task(
            &conn,
            "EMPTY00000000004",
            None,
            "EMPTY00000000004",
            1,
            None,
            None,
        );
        insert_legacy_task(
            &conn,
            "ROOTCHLD00000005",
            Some("EMPTY00000000004"),
            "EMPTY00000000004",
            2,
            Some("finished"),
            None,
        );
        insert_legacy_task(
            &conn,
            "SOURCE0000000006",
            None,
            "SOURCE0000000006",
            1,
            Some("finished"),
            Some("EMPTY00000000004"),
        );

        initialize(&conn, false).unwrap();
        initialize(&conn, false).unwrap();

        let legacy: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM tasks WHERE status IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(legacy, 0);
        let group_gone: i64 = conn
            .query_row("SELECT COUNT(*) FROM tasks WHERE id = 'GROUP00000000002' OR id = 'EMPTY00000000004'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(group_gone, 0);

        let (parent, root, depth): (Option<String>, String, i64) = conn
            .query_row(
                "SELECT parent_task_id, root_task_id, depth FROM tasks WHERE id = 'CHILD00000000003'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(parent.as_deref(), Some("PARENT0000000001"));
        assert_eq!(root, "PARENT0000000001");
        assert_eq!(depth, 2);

        let (parent, root, depth): (Option<String>, String, i64) = conn
            .query_row(
                "SELECT parent_task_id, root_task_id, depth FROM tasks WHERE id = 'ROOTCHLD00000005'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(parent, None);
        assert_eq!(root, "ROOTCHLD00000005");
        assert_eq!(depth, 1);

        let source: Option<String> = conn
            .query_row(
                "SELECT source_task_id FROM tasks WHERE id = 'SOURCE0000000006'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(source, None);
        assert!(is_myrlet_database(&conn).unwrap());
    }

    #[test]
    fn cutover_adds_tier_and_label_to_the_preceding_admin_credentials_table() {
        let conn = Connection::open_in_memory().unwrap();
        initialize(&conn, false).unwrap();
        conn.execute_batch(
            "DROP TABLE admin_credentials; \
             CREATE TABLE admin_credentials ( \
                 credential_id TEXT PRIMARY KEY NOT NULL, \
                 token_sha256  TEXT NOT NULL, \
                 created_at_ms INTEGER NOT NULL \
             ); \
             INSERT INTO admin_credentials VALUES ('adm_legacy', 'hash', 7);",
        )
        .unwrap();
        initialize(&conn, false).unwrap();
        initialize(&conn, false).unwrap();

        let mut stmt = conn
            .prepare("PRAGMA table_info(admin_credentials)")
            .unwrap();
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert!(columns.contains(&"tier".to_string()), "{columns:?}");
        assert!(columns.contains(&"label".to_string()), "{columns:?}");
        let (tier, label): (String, Option<String>) = conn
            .query_row(
                "SELECT tier, label FROM admin_credentials WHERE credential_id = 'adm_legacy'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(tier, "admin");
        assert_eq!(label, None);
        assert!(conn
            .execute(
                "INSERT INTO admin_credentials \
                 (credential_id, token_sha256, tier, created_at_ms) \
                 VALUES ('adm_bad', 'hash', 'superuser', 8)",
                [],
            )
            .is_err());
    }

    #[test]
    fn an_existing_webhook_and_enrollment_schema_gets_the_extension_columns() {
        let conn = Connection::open_in_memory().unwrap();
        let old_schema = SCHEMA.replace(
            "    auto_approve        INTEGER NOT NULL DEFAULT 0 CHECK (auto_approve IN (0, 1)),\n",
            "",
        );
        assert_ne!(old_schema, SCHEMA);
        let old_webhooks = WEBHOOKS_SCHEMA
            .replace("    headers_nonce      BLOB,\n", "")
            .replace("    headers_ciphertext BLOB,\n", "");
        assert_ne!(old_webhooks, WEBHOOKS_SCHEMA);
        conn.execute_batch(&old_schema).unwrap();
        conn.execute_batch(TASK_ARCHIVES_DDL).unwrap();
        conn.execute_batch(&messages_schema_sql()).unwrap();
        conn.execute_batch(MCP_EVENTS_SCHEMA).unwrap();
        conn.execute_batch(&old_webhooks).unwrap();
        conn.execute(
            "INSERT INTO enrollment_codes \
             (code_sha256, suggested_worker_id, expires_at_ms, consumed_at_ms, created_at_ms) \
             VALUES ('hash', NULL, 10, NULL, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO webhooks \
             (id, url, events_json, space_id, task_id, worker_id, enabled, \
              secret_nonce, secret_ciphertext, bearer_nonce, bearer_ciphertext, \
              created_at_ms, updated_at_ms) \
             VALUES ('legacy', 'https://example.com/h', '[\"task.failed\"]', NULL, NULL, \
              NULL, 1, NULL, NULL, NULL, NULL, 1, 1)",
            [],
        )
        .unwrap();

        initialize(&conn, false).unwrap();
        initialize(&conn, false).unwrap();

        let enrollment_columns = table_columns(&conn, "enrollment_codes");
        assert!(enrollment_columns.contains(&"auto_approve".to_string()));
        let webhook_columns = table_columns(&conn, "webhooks");
        assert!(webhook_columns.contains(&"headers_nonce".to_string()));
        assert!(webhook_columns.contains(&"headers_ciphertext".to_string()));
        let auto_approve: i64 = conn
            .query_row(
                "SELECT auto_approve FROM enrollment_codes WHERE code_sha256 = 'hash'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(auto_approve, 0);
        let legacy: String = conn
            .query_row("SELECT id FROM webhooks WHERE id = 'legacy'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(legacy, "legacy");
    }
}
