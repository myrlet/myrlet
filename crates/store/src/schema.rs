//! Hub SQLite schema: the Task-centric tables, their indexes, and one settings row.
//!
//! `storage.md#tables` is the contract: there is no Delivery table, the claim, Result,
//! owner, activity summary, and run record live on the Task row itself.

use rusqlite::{params, Connection, OptionalExtension};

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
    "workers",
];

/// Apply the connection pragmas, create the current schema on an empty database, or migrate
/// the immediately preceding shapes in place.
///
/// There is no format or schema version marker. The fresh DDL runs in one SQLite transaction:
/// a database that cannot accept the schema fails without leaving a partially created catalog
/// or seed row behind. A fresh installation seeds the editable Hub Prompt in that same
/// transaction and sets the persistent WAL journal mode.
///
/// An existing database with the preceding `task_rounds` shape is migrated in one transaction
/// to the typed derived Round Summary columns, backfilling from the stored JSON before
/// dropping `usage_json`. An existing database with a preceding Tasks shape gains the missing
/// dedicated `handle` and `priority` columns (and the `roles` table and partial handle index
/// when `handle` was absent), and has the duplicated definition fields removed in one
/// transaction so the dedicated columns are the single authoritative source. A failed
/// migration rolls back and leaves the old database untouched. Any other non-empty database
/// is opened as-is: no schema is created, migrated, or validated, so an incompatible
/// pre-release or foreign database fails at first use and must be exported and recreated by
/// the operator. An existing recognized Myrlet database is switched to WAL journal mode;
/// a foreign file is not rewritten.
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
        migrate_worker_draining_column(conn)?;
        migrate_hub_settings_runtime_columns(conn)?;
        migrate_round_summary_columns(conn)?;
        migrate_round_tool_columns(conn)?;
        migrate_task_definition_payload(conn)?;
        migrate_task_failure_diagnostic_column(conn)?;
        migrate_failed_handle_index(conn)?;
        migrate_messages_table(conn)?;
        migrate_search_index(conn)?;
        migrate_mcp_events_tables(conn)?;
        migrate_webhooks_table(conn)?;
        if table_exists(conn, "search_state")?
            && table_exists(conn, "task_search")?
            && table_exists(conn, "message_search")?
            && table_exists(conn, "document_search")?
        {
            recover_pending_search_rebuild(conn)?;
        }
        if is_myrlet_database(conn)? {
            apply(conn, "PRAGMA journal_mode = WAL")?;
        }
        return Ok(());
    }
    apply(conn, "PRAGMA journal_mode = WAL")?;
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SCHEMA)?;
    tx.execute_batch(&task_archives_ddl("task_archives"))?;
    tx.execute_batch(&messages_schema_sql())?;
    tx.execute_batch(SEARCH_SCHEMA)?;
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

/// Columns of the immediately preceding `workers` shape before the Hub-side `draining`
/// operational switch was added.
const PRECEDING_WORKERS_COLUMNS: &[&str] = &[
    "worker_id",
    "token_sha256",
    "revoked",
    "approval",
    "permission_tier",
    "name",
    "inventory_json",
    "last_seen_at_ms",
    "created_at_ms",
    "rotated_at_ms",
];

/// Add the Hub-side `draining` switch to a database carrying the immediately preceding
/// `workers` shape. Every existing Worker starts non-draining.
fn migrate_worker_draining_column(conn: &Connection) -> Result<(), rusqlite::Error> {
    let columns = table_columns(conn, "workers")?;
    if columns.is_empty() || columns.iter().any(|present| present == "draining") {
        return Ok(());
    }
    let is_preceding_shape = columns.len() == PRECEDING_WORKERS_COLUMNS.len()
        && PRECEDING_WORKERS_COLUMNS
            .iter()
            .all(|column| columns.iter().any(|present| present == column));
    if !is_preceding_shape {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "ALTER TABLE workers ADD COLUMN draining INTEGER NOT NULL DEFAULT 0 \
         CHECK (draining IN (0, 1));",
    )?;
    tx.commit()
}

const TASKS_TABLE_COLUMNS: &[&str] = &[
    "id",
    "parent_task_id",
    "root_task_id",
    "depth",
    "source_task_id",
    "space_id",
    "handle",
    "priority",
    "title",
    "definition_json",
    "status",
    "owner_worker_id",
    "created_by_worker_id",
    "cancel_state",
    "cancel_reason",
    "deliverable_result_markdown",
    "deliverable_result_sha256",
    "deliverable_result_observed_at_ms",
    "deliverable_result_recorded_at_ms",
    "created_at_ms",
    "updated_at_ms",
    "finished_at_ms",
    "terminal_at_ms",
    "archived_at_ms",
];

/// Read every column name of one table in physical order; empty when the table is absent.
fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    rows.collect()
}

/// Dedicated Task columns added after the original definition-only shape. A preceding Tasks
/// table differs from the current one only by the ones it lacks.
const ADDED_TASK_COLUMNS: &[&str] = &["handle", "priority"];

/// Complete the dedicated Task/`roles` columns, ensure the claim-order index exists, and
/// remove Task-definition fields that are also written to dedicated Task columns from older
/// stored JSON payloads. The update is idempotent and runs only for a Tasks table shape this
/// cutover completes, so foreign databases are left untouched; malformed JSON errors and
/// rolls back. A migrated database does not run the fresh-install schema batch, so the
/// `idx_tasks_queued_order` index is created here as well.
fn migrate_task_definition_payload(conn: &Connection) -> Result<(), rusqlite::Error> {
    let columns = table_columns(conn, "tasks")?;
    let missing: Vec<&str> = ADDED_TASK_COLUMNS
        .iter()
        .copied()
        .filter(|column| !columns.iter().any(|present| present == column))
        .collect();
    let matches_shape = columns.len() == TASKS_TABLE_COLUMNS.len() - missing.len()
        && TASKS_TABLE_COLUMNS.iter().all(|column| {
            missing.contains(column) || columns.iter().any(|present| present == column)
        });
    if !matches_shape {
        return Ok(());
    }
    let legacy_keys = "json_type(definition_json, '$.title') IS NOT NULL \
         OR json_type(definition_json, '$.spaceId') IS NOT NULL \
         OR json_type(definition_json, '$.parentTaskId') IS NOT NULL \
         OR json_type(definition_json, '$.sourceTaskId') IS NOT NULL \
         OR json_type(definition_json, '$.dependencies') IS NOT NULL \
         OR json_type(definition_json, '$.handle') IS NOT NULL \
         OR json_type(definition_json, '$.priority') IS NOT NULL";
    let tx = conn.unchecked_transaction()?;
    if missing.contains(&"handle") {
        tx.execute_batch(
            "ALTER TABLE tasks ADD COLUMN handle TEXT; \
             CREATE UNIQUE INDEX IF NOT EXISTS idx_tasks_space_active_handle \
                 ON tasks(space_id, handle) \
                 WHERE handle IS NOT NULL AND status NOT IN ('finished', 'failed', 'cancelled'); \
             CREATE TABLE IF NOT EXISTS roles ( \
                 name TEXT PRIMARY KEY NOT NULL, \
                 description TEXT NOT NULL DEFAULT '', \
                 prompt_key TEXT, \
                 space_id TEXT REFERENCES spaces(id), \
                 priority INTEGER NOT NULL DEFAULT 1, \
                 tags_json TEXT NOT NULL DEFAULT '[]', \
                 routing_json TEXT NOT NULL DEFAULT '{}', \
                 execution_json TEXT NOT NULL DEFAULT '{}', \
                 created_at_ms INTEGER NOT NULL, \
                 updated_at_ms INTEGER NOT NULL \
             );",
        )?;
    }
    if missing.contains(&"priority") {
        tx.execute_batch(
            "ALTER TABLE tasks ADD COLUMN priority INTEGER NOT NULL DEFAULT 1 \
             CHECK (priority IN (0, 1, 2));",
        )?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_tasks_queued_order \
         ON tasks(status, priority DESC, created_at_ms, id);",
    )?;
    let roles_columns = table_columns(&tx, "roles")?;
    if !roles_columns.is_empty() && !roles_columns.iter().any(|column| column == "priority") {
        tx.execute_batch("ALTER TABLE roles ADD COLUMN priority INTEGER NOT NULL DEFAULT 1;")?;
    }
    tx.execute(
        &format!(
            "UPDATE tasks SET definition_json = json_remove(definition_json, \
             '$.dependencies', '$.title', '$.spaceId', '$.parentTaskId', '$.sourceTaskId', \
             '$.handle', '$.priority') \
             WHERE {legacy_keys}"
        ),
        [],
    )
    .map_err(|error| migration_error(format!("stored Task definition is unreadable: {error}")))?;
    tx.commit()
}

/// Add the nullable Task failure diagnostic column to a database carrying the immediately
/// preceding complete Tasks shape. The fresh schema already includes it.
fn migrate_task_failure_diagnostic_column(conn: &Connection) -> Result<(), rusqlite::Error> {
    let columns = table_columns(conn, "tasks")?;
    if columns.is_empty() || columns.iter().any(|column| column == "failure_diagnostic") {
        return Ok(());
    }
    let is_preceding_shape = columns.len() == TASKS_TABLE_COLUMNS.len()
        && TASKS_TABLE_COLUMNS
            .iter()
            .all(|column| columns.iter().any(|present| present == column));
    if !is_preceding_shape {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch("ALTER TABLE tasks ADD COLUMN failure_diagnostic TEXT;")?;
    tx.commit()
}

/// Rebuild the active-handle partial index on a database created before `failed` was a
/// terminal status. The old predicate still treated a failed Task's handle as active, so the
/// index must be replaced in place; a fresh database already has the current predicate.
fn migrate_failed_handle_index(conn: &Connection) -> Result<(), rusqlite::Error> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = 'idx_tasks_space_active_handle'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let Some(sql) = sql else {
        return Ok(());
    };
    if sql.contains("failed") {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "DROP INDEX IF EXISTS idx_tasks_space_active_handle; \
         CREATE UNIQUE INDEX idx_tasks_space_active_handle \
             ON tasks(space_id, handle) \
             WHERE handle IS NOT NULL AND status NOT IN ('finished', 'failed', 'cancelled');",
    )?;
    tx.commit()
}

/// Columns of the immediately preceding `hub_settings` shape before runtime overrides
/// were added.
const PRECEDING_HUB_SETTINGS_COLUMNS: &[&str] = &[
    "singleton",
    "require_worker_approval",
    "web_admin_token_hash",
];

const RUNTIME_HUB_SETTINGS_COLUMNS: &[&str] = &[
    "archive_retention_days",
    "mcp_mode",
    "mcp_allow_admin_token",
    "mcp_oauth_allowed_subjects_json",
    "mcp_oauth_allowed_emails_json",
];

/// Add the nullable runtime-override columns to a database carrying the immediately
/// preceding `hub_settings` shape. Every existing override starts NULL (hub.yaml default).
fn migrate_hub_settings_runtime_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
    let columns = table_columns(conn, "hub_settings")?;
    if columns.is_empty()
        || columns
            .iter()
            .any(|present| RUNTIME_HUB_SETTINGS_COLUMNS.contains(&present.as_str()))
    {
        return Ok(());
    }
    let is_preceding_shape = columns.len() == PRECEDING_HUB_SETTINGS_COLUMNS.len()
        && PRECEDING_HUB_SETTINGS_COLUMNS
            .iter()
            .all(|column| columns.iter().any(|present| present == column));
    if !is_preceding_shape {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "ALTER TABLE hub_settings ADD COLUMN archive_retention_days INTEGER \
             CHECK (archive_retention_days IS NULL OR archive_retention_days > 0); \
         ALTER TABLE hub_settings ADD COLUMN mcp_mode TEXT \
             CHECK (mcp_mode IS NULL OR mcp_mode IN ('read_only', 'light_actions', 'full')); \
         ALTER TABLE hub_settings ADD COLUMN mcp_allow_admin_token INTEGER \
             CHECK (mcp_allow_admin_token IS NULL OR mcp_allow_admin_token IN (0, 1)); \
         ALTER TABLE hub_settings ADD COLUMN mcp_oauth_allowed_subjects_json TEXT; \
         ALTER TABLE hub_settings ADD COLUMN mcp_oauth_allowed_emails_json TEXT;",
    )?;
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

const OLD_TASK_ROUND_COLUMNS: &[&str] = &[
    "task_id",
    "number",
    "started_at_ms",
    "ended_at_ms",
    "settled_received_at_ms",
    "reason",
    "request_id",
    "usage_json",
    "progress_json",
    "progress_observed_at_ms",
    "progress_first_accepted_at_ms",
    "progress_received_at_ms",
    "result_text",
    "result_observed_at_ms",
    "usage_observed_at_ms",
];

/// The immediately preceding `task_rounds` shape before per-Round tool metrics.
const PRECEDING_TASK_ROUND_COLUMNS: &[&str] = &[
    "task_id",
    "number",
    "started_at_ms",
    "ended_at_ms",
    "settled_received_at_ms",
    "reason",
    "request_id",
    "progress_json",
    "progress_known_steps",
    "progress_completed_steps",
    "progress_observed_at_ms",
    "progress_first_accepted_at_ms",
    "progress_received_at_ms",
    "result_text",
    "has_result",
    "result_observed_at_ms",
    "has_usage",
    "usage_input_tokens",
    "usage_output_tokens",
    "usage_cache_read_tokens",
    "usage_cache_write_tokens",
    "usage_reasoning_tokens",
    "usage_observed_at_ms",
];

const ROUND_TOOL_METRIC_COLUMNS: &[&str] = &[
    "tool_duration_ms",
    "tool_call_count",
    "tool_error_count",
    "tool_observed_at_ms",
];

const ROUND_TOOL_METRIC_DDL: &str = r#"
ALTER TABLE task_rounds ADD COLUMN tool_duration_ms INTEGER CHECK (tool_duration_ms >= 0);
ALTER TABLE task_rounds ADD COLUMN tool_call_count INTEGER CHECK (tool_call_count >= 0);
ALTER TABLE task_rounds ADD COLUMN tool_error_count INTEGER CHECK (tool_error_count >= 0);
ALTER TABLE task_rounds ADD COLUMN tool_observed_at_ms INTEGER;
"#;

const DERIVED_TASK_ROUND_COLUMNS: &[&str] = &[
    "progress_known_steps",
    "progress_completed_steps",
    "has_result",
    "has_usage",
    "usage_input_tokens",
    "usage_output_tokens",
    "usage_cache_read_tokens",
    "usage_cache_write_tokens",
    "usage_reasoning_tokens",
];

const ROUND_DERIVED_DDL: &str = r#"
ALTER TABLE task_rounds ADD COLUMN progress_known_steps INTEGER NOT NULL DEFAULT 0 CHECK (progress_known_steps >= 0);
ALTER TABLE task_rounds ADD COLUMN progress_completed_steps INTEGER NOT NULL DEFAULT 0 CHECK (progress_completed_steps >= 0);
ALTER TABLE task_rounds ADD COLUMN has_result INTEGER NOT NULL DEFAULT 0 CHECK (has_result IN (0, 1));
ALTER TABLE task_rounds ADD COLUMN has_usage INTEGER NOT NULL DEFAULT 0 CHECK (has_usage IN (0, 1));
ALTER TABLE task_rounds ADD COLUMN usage_input_tokens INTEGER;
ALTER TABLE task_rounds ADD COLUMN usage_output_tokens INTEGER;
ALTER TABLE task_rounds ADD COLUMN usage_cache_read_tokens INTEGER;
ALTER TABLE task_rounds ADD COLUMN usage_cache_write_tokens INTEGER;
ALTER TABLE task_rounds ADD COLUMN usage_reasoning_tokens INTEGER;
"#;

struct LegacyRoundRow {
    task_id: String,
    number: i64,
    progress_json: Option<String>,
    result_text: Option<String>,
    usage_json: Option<String>,
}

fn task_round_columns(conn: &Connection) -> Result<Vec<String>, rusqlite::Error> {
    let mut stmt = conn.prepare("PRAGMA table_info(task_rounds)")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    rows.collect()
}

fn migrate_round_summary_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
    let columns = task_round_columns(conn)?;
    if columns.is_empty() {
        return Ok(());
    }
    let has_derived = DERIVED_TASK_ROUND_COLUMNS
        .iter()
        .all(|column| columns.iter().any(|present| present == column));
    if has_derived && !columns.iter().any(|column| column == "usage_json") {
        return Ok(());
    }
    let is_old_shape = columns.len() == OLD_TASK_ROUND_COLUMNS.len()
        && OLD_TASK_ROUND_COLUMNS
            .iter()
            .all(|column| columns.iter().any(|present| present == column));
    if !is_old_shape {
        return Ok(());
    }

    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(ROUND_DERIVED_DDL)?;
    let rows: Vec<LegacyRoundRow> = {
        let mut stmt = tx.prepare(
            "SELECT task_id, number, progress_json, result_text, usage_json FROM task_rounds",
        )?;
        let mapped = stmt.query_map([], |row| {
            Ok(LegacyRoundRow {
                task_id: row.get(0)?,
                number: row.get(1)?,
                progress_json: row.get(2)?,
                result_text: row.get(3)?,
                usage_json: row.get(4)?,
            })
        })?;
        let mut rows = Vec::new();
        for row in mapped {
            rows.push(row?);
        }
        rows
    };
    for LegacyRoundRow {
        task_id,
        number,
        progress_json,
        result_text,
        usage_json,
    } in rows
    {
        let (known_steps, completed_steps) = match progress_json.as_deref() {
            None => (0_i64, 0_i64),
            Some(raw) => {
                let document: protocol::ProgressFileDocument =
                    serde_json::from_str(raw).map_err(|error| {
                        migration_error(format!(
                            "stored Round {task_id}/{number} progress is unreadable: {error}"
                        ))
                    })?;
                let known = i64::try_from(document.progress.len()).map_err(|_| {
                    migration_error("stored Round step count is out of range".into())
                })?;
                let completed = i64::try_from(
                    document
                        .progress
                        .iter()
                        .filter(|step| step.status.is_terminal())
                        .count(),
                )
                .map_err(|_| migration_error("stored Round step count is out of range".into()))?;
                (known, completed)
            }
        };
        let has_result = if result_text
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
        {
            1_i64
        } else {
            0_i64
        };
        let usage = usage_json
            .as_deref()
            .map(|raw| {
                serde_json::from_str::<protocol::Usage>(raw).map_err(|error| {
                    migration_error(format!(
                        "stored Round {task_id}/{number} usage is unreadable: {error}"
                    ))
                })
            })
            .transpose()?;
        let (
            has_usage,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            reasoning_tokens,
        ) = match usage {
            Some(usage) => (
                1_i64,
                usage.input_tokens.map(|value| value as i64),
                usage.output_tokens.map(|value| value as i64),
                usage.cache_read_tokens.map(|value| value as i64),
                usage.cache_write_tokens.map(|value| value as i64),
                usage.reasoning_tokens.map(|value| value as i64),
            ),
            None => (0_i64, None, None, None, None, None),
        };
        tx.execute(
            "UPDATE task_rounds SET progress_known_steps = ?1, progress_completed_steps = ?2, \
             has_result = ?3, has_usage = ?4, usage_input_tokens = ?5, usage_output_tokens = ?6, \
             usage_cache_read_tokens = ?7, usage_cache_write_tokens = ?8, \
             usage_reasoning_tokens = ?9 WHERE task_id = ?10 AND number = ?11",
            params![
                known_steps,
                completed_steps,
                has_result,
                has_usage,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                reasoning_tokens,
                task_id,
                number,
            ],
        )?;
    }
    tx.execute_batch("ALTER TABLE task_rounds DROP COLUMN usage_json")?;
    tx.commit()
}

/// Add the nullable per-Round tool-metric columns to the immediately preceding
/// `task_rounds` shape. Existing rows keep unknown (`NULL`) metrics; any other database
/// shape is left untouched.
fn migrate_round_tool_columns(conn: &Connection) -> Result<(), rusqlite::Error> {
    let columns = task_round_columns(conn)?;
    if columns.is_empty()
        || columns
            .iter()
            .any(|column| ROUND_TOOL_METRIC_COLUMNS.contains(&column.as_str()))
    {
        return Ok(());
    }
    let is_preceding_shape = columns.len() == PRECEDING_TASK_ROUND_COLUMNS.len()
        && PRECEDING_TASK_ROUND_COLUMNS
            .iter()
            .all(|column| columns.iter().any(|present| present == column));
    if !is_preceding_shape {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(ROUND_TOOL_METRIC_DDL)?;
    tx.commit()
}

const LEGACY_INBOX_COLUMNS: &[&str] = &[
    "id",
    "sender_worker_id",
    "task_id",
    "markdown",
    "decision_json",
    "created_at_ms",
    "read_at_ms",
    "withdrawn_at_ms",
];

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

/// External-content FTS5 tables and their synchronization triggers for full-text search.
///
/// `task_search` indexes Task titles and Task Result Markdown, `message_search` indexes
/// Space Chat message Markdown (`visibility = 'space'` only), and `document_search` indexes
/// Coordinator Document Markdown. Credential and token tables are never indexed.
const SEARCH_SCHEMA: &str = r#"
CREATE VIRTUAL TABLE IF NOT EXISTS task_search USING fts5(
    title,
    deliverable_result_markdown,
    content='tasks',
    content_rowid='rowid',
    tokenize='unicode61'
);
CREATE VIRTUAL TABLE IF NOT EXISTS message_search USING fts5(
    markdown,
    content='messages',
    content_rowid='rowid',
    tokenize='unicode61'
);
CREATE VIRTUAL TABLE IF NOT EXISTS document_search USING fts5(
    markdown,
    content='documents',
    content_rowid='rowid',
    tokenize='unicode61'
);

CREATE TABLE IF NOT EXISTS search_state (
    singleton       INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    rebuild_pending INTEGER NOT NULL DEFAULT 0 CHECK (rebuild_pending IN (0, 1))
);
INSERT OR IGNORE INTO search_state (singleton, rebuild_pending) VALUES (1, 0);

CREATE TRIGGER IF NOT EXISTS task_search_ai AFTER INSERT ON tasks BEGIN
    INSERT INTO task_search(rowid, title, deliverable_result_markdown)
    VALUES (new.rowid, new.title, new.deliverable_result_markdown);
END;
CREATE TRIGGER IF NOT EXISTS task_search_ad AFTER DELETE ON tasks BEGIN
    INSERT INTO task_search(task_search, rowid, title, deliverable_result_markdown)
    VALUES ('delete', old.rowid, old.title, old.deliverable_result_markdown);
END;
CREATE TRIGGER IF NOT EXISTS task_search_au AFTER UPDATE OF title, deliverable_result_markdown ON tasks BEGIN
    INSERT INTO task_search(task_search, rowid, title, deliverable_result_markdown)
    VALUES ('delete', old.rowid, old.title, old.deliverable_result_markdown);
    INSERT INTO task_search(rowid, title, deliverable_result_markdown)
    VALUES (new.rowid, new.title, new.deliverable_result_markdown);
END;

CREATE TRIGGER IF NOT EXISTS message_search_ai AFTER INSERT ON messages
WHEN new.visibility = 'space' BEGIN
    INSERT INTO message_search(rowid, markdown) VALUES (new.rowid, new.markdown);
END;
CREATE TRIGGER IF NOT EXISTS message_search_ad AFTER DELETE ON messages
WHEN old.visibility = 'space' BEGIN
    INSERT INTO message_search(message_search, rowid, markdown)
    VALUES ('delete', old.rowid, old.markdown);
END;
CREATE TRIGGER IF NOT EXISTS message_search_au AFTER UPDATE OF markdown, visibility ON messages BEGIN
    INSERT INTO message_search(message_search, rowid, markdown)
    SELECT 'delete', old.rowid, old.markdown WHERE old.visibility = 'space';
    INSERT INTO message_search(rowid, markdown)
    SELECT new.rowid, new.markdown WHERE new.visibility = 'space';
END;

CREATE TRIGGER IF NOT EXISTS document_search_ai AFTER INSERT ON documents BEGIN
    INSERT INTO document_search(rowid, markdown) VALUES (new.rowid, new.markdown);
END;
CREATE TRIGGER IF NOT EXISTS document_search_ad AFTER DELETE ON documents BEGIN
    INSERT INTO document_search(document_search, rowid, markdown)
    VALUES ('delete', old.rowid, old.markdown);
END;
CREATE TRIGGER IF NOT EXISTS document_search_au AFTER UPDATE OF markdown ON documents BEGIN
    INSERT INTO document_search(document_search, rowid, markdown)
    VALUES ('delete', old.rowid, old.markdown);
    INSERT INTO document_search(rowid, markdown) VALUES (new.rowid, new.markdown);
END;
"#;

/// Persist the pending-rebuild marker before a maintenance `VACUUM` can renumber implicit
/// rowids. The marker is cleared only by the transactional rebuild that follows.
pub(crate) fn mark_search_rebuild_pending(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute(
        "INSERT INTO search_state (singleton, rebuild_pending) VALUES (1, 1) \
         ON CONFLICT(singleton) DO UPDATE SET rebuild_pending = 1",
        [],
    )?;
    Ok(())
}

/// Rebuild all three FTS5 indexes inside the caller's transaction. `message_search` is
/// cleared and repopulated only from `visibility = 'space'` rows so an Inbox-only message
/// can never enter the index through a rebuild.
fn rebuild_search_index(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "INSERT INTO task_search(task_search) VALUES('rebuild'); \
         INSERT INTO document_search(document_search) VALUES('rebuild'); \
         INSERT INTO message_search(message_search) VALUES('delete-all'); \
         INSERT INTO message_search(rowid, markdown) \
         SELECT rowid, markdown FROM messages WHERE visibility = 'space';",
    )
}

/// Rebuild the indexes and clear the pending marker in one transaction. Used after a
/// maintenance `VACUUM` and when startup recovers an interrupted rebuild.
pub(crate) fn finish_search_rebuild(conn: &Connection) -> Result<(), rusqlite::Error> {
    let tx = conn.unchecked_transaction()?;
    rebuild_search_index(&tx)?;
    tx.execute(
        "INSERT INTO search_state (singleton, rebuild_pending) VALUES (1, 0) \
         ON CONFLICT(singleton) DO UPDATE SET rebuild_pending = 0",
        [],
    )?;
    tx.commit()
}

/// Complete an interrupted maintenance rebuild recorded by the pending marker before the
/// Hub serves requests.
fn recover_pending_search_rebuild(conn: &Connection) -> Result<(), rusqlite::Error> {
    let pending: i64 = conn.query_row(
        "SELECT COALESCE((SELECT rebuild_pending FROM search_state WHERE singleton = 1), 0)",
        [],
        |row| row.get(0),
    )?;
    if pending != 0 {
        finish_search_rebuild(conn)?;
    }
    Ok(())
}

/// Create and backfill the full-text search index for a database carrying the preceding
/// schema shape (Tasks, unified `messages`, and `documents` present, FTS tables absent).
///
/// Existing Space Chat rows are indexed only when `visibility = 'space'`; `inbox_only`
/// rows remain outside the index. Reopening an already migrated database is idempotent.
fn migrate_search_index(conn: &Connection) -> Result<(), rusqlite::Error> {
    if !table_exists(conn, "tasks")?
        || !table_exists(conn, "messages")?
        || !table_exists(conn, "documents")?
    {
        return Ok(());
    }
    let has_columns = |table: &str, expected: &[&str]| -> Result<bool, rusqlite::Error> {
        let columns = table_columns(conn, table)?;
        Ok(expected
            .iter()
            .all(|column| columns.iter().any(|present| present == column)))
    };
    if !has_columns(
        "tasks",
        &[
            "id",
            "space_id",
            "title",
            "deliverable_result_markdown",
            "updated_at_ms",
        ],
    )? || !has_columns(
        "messages",
        &["id", "space_id", "markdown", "visibility", "created_at_ms"],
    )? || !has_columns(
        "documents",
        &["id", "space_id", "markdown", "updated_at_ms"],
    )? {
        return Ok(());
    }
    let task_missing = !table_exists(conn, "task_search")?;
    let message_missing = !table_exists(conn, "message_search")?;
    let document_missing = !table_exists(conn, "document_search")?;
    let state_missing = !table_exists(conn, "search_state")?;
    if !task_missing && !message_missing && !document_missing && !state_missing {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(SEARCH_SCHEMA)?;
    if task_missing {
        tx.execute_batch(
            "INSERT INTO task_search(rowid, title, deliverable_result_markdown) \
             SELECT rowid, title, deliverable_result_markdown FROM tasks;",
        )?;
    }
    if message_missing {
        tx.execute_batch(
            "INSERT INTO message_search(rowid, markdown) \
             SELECT rowid, markdown FROM messages WHERE visibility = 'space';",
        )?;
    }
    if document_missing {
        tx.execute_batch(
            "INSERT INTO document_search(rowid, markdown) \
             SELECT rowid, markdown FROM documents;",
        )?;
    }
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

fn table_exists(conn: &Connection, name: &str) -> Result<bool, rusqlite::Error> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        params![name],
        |row| row.get(0),
    )
}

// Migrate the immediately preceding inbox_messages shape into the unified messages
// table in one transaction. Legacy Inbox rows become task-originated, inbox-only rows and
// keep their answers; any row whose originating Task is unavailable rolls the whole
// cutover back so operator data is never guessed or dropped.
fn migrate_messages_table(conn: &Connection) -> Result<(), rusqlite::Error> {
    if table_exists(conn, "messages")? || !table_exists(conn, "inbox_messages")? {
        return Ok(());
    }
    let mut stmt = conn.prepare("PRAGMA table_info(inbox_messages)")?;
    let columns: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    let matching_shape = columns.len() == LEGACY_INBOX_COLUMNS.len()
        && LEGACY_INBOX_COLUMNS
            .iter()
            .all(|column| columns.iter().any(|present| present == column));
    if !matching_shape {
        return Ok(());
    }
    let orphaned: i64 = conn.query_row(
        "SELECT COUNT(*) FROM inbox_messages m LEFT JOIN tasks t ON t.id = m.task_id \
         WHERE t.id IS NULL",
        [],
        |row| row.get(0),
    )?;
    if orphaned > 0 {
        return Err(migration_error(
            "stored Inbox message has no originating Task; export and recreate the database".into(),
        ));
    }
    let has_answers = table_exists(conn, "inbox_answers")?;
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(MESSAGES_TABLE_DDL)?;
    tx.execute_batch(MESSAGES_INDEXES_DDL)?;
    tx.execute_batch(
        "INSERT INTO messages (id, space_id, sender_kind, sender_worker_id, task_id, markdown, \
         decision_json, mentions_json, deliveries_json, in_inbox, visibility, created_at_ms, \
         read_at_ms, withdrawn_at_ms) \
         SELECT m.id, t.space_id, 'task', m.sender_worker_id, m.task_id, m.markdown, \
         m.decision_json, '[]', '[]', 1, 'inbox_only', m.created_at_ms, m.read_at_ms, \
         m.withdrawn_at_ms FROM inbox_messages m JOIN tasks t ON t.id = m.task_id",
    )?;
    if has_answers {
        tx.execute_batch(&inbox_answers_ddl("inbox_answers_new"))?;
        tx.execute_batch(
            "INSERT INTO inbox_answers_new SELECT * FROM inbox_answers; \
             DROP TABLE inbox_answers; \
             DROP TABLE inbox_messages; \
             ALTER TABLE inbox_answers_new RENAME TO inbox_answers;",
        )?;
    } else {
        tx.execute_batch(&inbox_answers_ddl("inbox_answers"))?;
        tx.execute_batch("DROP TABLE inbox_messages;")?;
    }
    tx.commit()
}

fn migration_error(message: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            message,
        )),
    )
}

/// Current metadata-only `task_archives` DDL, also used by the legacy BLOB cutover.
pub(crate) fn task_archives_ddl(table: &str) -> String {
    format!(
        r#"
CREATE TABLE {table} (
    task_id           TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    storage_path      TEXT NOT NULL,
    compressed_length INTEGER NOT NULL,
    raw_length        INTEGER NOT NULL,
    raw_sha256        TEXT NOT NULL,
    confirmed_at_ms   INTEGER NOT NULL,
    updated_at_ms     INTEGER NOT NULL,
    pruned_at_ms      INTEGER
);
"#
    )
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
    status                 TEXT,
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

-- Independently revocable remote Admin CLI credentials: one SHA-256 verifier each,
-- never plaintext. Local Root is an OS capability and has no row here.
CREATE TABLE IF NOT EXISTS admin_credentials (
    credential_id TEXT PRIMARY KEY NOT NULL,
    token_sha256  TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS enrollment_codes (
    code_sha256         TEXT PRIMARY KEY NOT NULL,
    suggested_worker_id TEXT,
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

/// Create the MCP Events subscription table and drop the superseded delivery outbox for an
/// existing recognized Myrlet database. A foreign or unsupported database is left untouched.
fn migrate_mcp_events_tables(conn: &Connection) -> Result<(), rusqlite::Error> {
    if !is_myrlet_database(conn)? {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch("DROP TABLE IF EXISTS mcp_event_deliveries;")?;
    tx.execute_batch(MCP_EVENTS_SCHEMA)?;
    tx.commit()
}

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
    created_at_ms      INTEGER NOT NULL,
    updated_at_ms      INTEGER NOT NULL
);
"#;

/// Create the dynamic webhooks table for an existing recognized Myrlet database. A foreign
/// or unsupported database is left untouched.
fn migrate_webhooks_table(conn: &Connection) -> Result<(), rusqlite::Error> {
    if !is_myrlet_database(conn)? {
        return Ok(());
    }
    conn.execute_batch(WEBHOOKS_SCHEMA)
}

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
    fn a_recognized_pre_events_database_gains_the_mcp_events_tables() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(&task_archives_ddl("task_archives"))
            .unwrap();
        conn.execute_batch(&messages_schema_sql()).unwrap();
        conn.execute_batch(SEARCH_SCHEMA).unwrap();
        assert!(is_myrlet_database(&conn).unwrap());
        assert!(!table_exists(&conn, "mcp_event_subscriptions").unwrap());
        conn.execute(
            "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) \
             VALUES ('kept', 'Kept', 1, 1)",
            [],
        )
        .unwrap();

        initialize(&conn, false).unwrap();
        assert!(table_exists(&conn, "mcp_event_subscriptions").unwrap());
        assert!(!table_exists(&conn, "mcp_event_deliveries").unwrap());
        assert!(table_exists(&conn, "webhooks").unwrap());
        let kept: String = conn
            .query_row("SELECT name FROM spaces WHERE id = 'kept'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(kept, "Kept");
        // Reopening a migrated database is idempotent.
        initialize(&conn, false).unwrap();
        let names = table_names(&conn);
        assert!(names.contains(&"mcp_event_subscriptions".to_string()));
        assert!(!names.contains(&"mcp_event_deliveries".to_string()));
        assert!(names.contains(&"webhooks".to_string()));
    }

    #[test]
    fn a_recognized_pre_webhooks_database_gains_the_webhooks_table_without_losing_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(&task_archives_ddl("task_archives"))
            .unwrap();
        conn.execute_batch(&messages_schema_sql()).unwrap();
        conn.execute_batch(SEARCH_SCHEMA).unwrap();
        conn.execute_batch(MCP_EVENTS_SCHEMA).unwrap();
        assert!(is_myrlet_database(&conn).unwrap());
        assert!(!table_exists(&conn, "webhooks").unwrap());
        conn.execute(
            "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) \
             VALUES ('kept', 'Kept', 1, 1)",
            [],
        )
        .unwrap();
        initialize(&conn, false).unwrap();
        assert!(table_exists(&conn, "webhooks").unwrap());
        let kept: String = conn
            .query_row("SELECT name FROM spaces WHERE id = 'kept'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(kept, "Kept");
        initialize(&conn, false).unwrap();
        assert!(table_exists(&conn, "webhooks").unwrap());
    }

    #[test]
    fn a_preceding_mcp_events_database_drops_the_delivery_outbox_and_keeps_subscriptions() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(&task_archives_ddl("task_archives"))
            .unwrap();
        conn.execute_batch(&messages_schema_sql()).unwrap();
        conn.execute_batch(SEARCH_SCHEMA).unwrap();
        conn.execute_batch(MCP_EVENTS_SCHEMA).unwrap();
        conn.execute_batch(
            "CREATE TABLE mcp_event_deliveries ( \
                subscription_id TEXT NOT NULL, event_id TEXT NOT NULL, body BLOB NOT NULL, \
                PRIMARY KEY (subscription_id, event_id)); \
             INSERT INTO mcp_event_subscriptions \
                (id, principal_kind, principal_id, event_name, filter_json, callback_url, \
                 secret_nonce, secret_ciphertext, secret_version, created_at_ms, \
                 updated_at_ms, expires_at_ms, revoked_at_ms) \
                VALUES ('sub_kept', 'admin', 'adm_1', 'task.failed', '{}', \
                        'https://example.test/hook', X'01', X'02', 1, 1, 1, 9999999999999, NULL); \
             INSERT INTO mcp_event_deliveries VALUES ('sub_kept', 'evt_old', X'7b7d');",
        )
        .unwrap();
        assert!(is_myrlet_database(&conn).unwrap());
        initialize(&conn, false).unwrap();
        assert!(!table_exists(&conn, "mcp_event_deliveries").unwrap());
        assert!(table_exists(&conn, "mcp_event_subscriptions").unwrap());
        let kept: String = conn
            .query_row(
                "SELECT id FROM mcp_event_subscriptions WHERE id = 'sub_kept'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kept, "sub_kept");
        // Reopening is idempotent.
        initialize(&conn, false).unwrap();
        assert!(!table_exists(&conn, "mcp_event_deliveries").unwrap());
        assert!(table_exists(&conn, "mcp_event_subscriptions").unwrap());
    }

    #[test]
    fn an_existing_myrlet_database_switches_to_wal_mode() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            initialize(&conn, true).unwrap();
            // A restored or VACUUM INTO copy can reopen in rollback-journal mode.
            let mode: String = conn
                .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
                .unwrap();
            assert_eq!(mode.to_ascii_lowercase(), "delete");
        }
        let conn = Connection::open(&path).unwrap();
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
        ] {
            assert!(
                !names.contains(&removed.to_string()),
                "removed table {removed} remains: {names:?}"
            );
        }
        let task_columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('tasks') ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        for removed in ["trigger_at_ms", "repeat_every_seconds"] {
            assert!(!task_columns.contains(&removed.to_string()), "{removed}");
        }
        assert!(task_columns.contains(&"created_by_worker_id".to_string()));
        let message_columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('messages') ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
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
        assert!(!names.contains(&"inbox_messages".to_string()));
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
        let round_columns = task_round_columns(&conn).unwrap();
        for expected in DERIVED_TASK_ROUND_COLUMNS {
            assert!(
                round_columns.contains(&expected.to_string()),
                "missing Round column {expected}: {round_columns:?}"
            );
        }
        assert!(!round_columns.contains(&"usage_json".to_string()));
    }

    const OLD_TASK_ROUNDS_DDL: &str = r#"
CREATE TABLE task_rounds (
    task_id                  TEXT NOT NULL,
    number                   INTEGER NOT NULL,
    started_at_ms            INTEGER NOT NULL,
    ended_at_ms              INTEGER,
    settled_received_at_ms   INTEGER,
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
"#;

    #[test]
    fn the_preceding_round_schema_migrates_with_typed_derived_columns() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(OLD_TASK_ROUNDS_DDL).unwrap();
        let id = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        let progress = r#"{"progress":[
            {"index":1,"title":"a","status":"done","estimateMin":1},
            {"index":2,"title":"b","status":"running","estimateMin":2},
            {"index":3,"title":"c","status":"skipped","estimateMin":1}
        ]}"#;
        let usage = r#"{"inputTokens":18446744073709551615,
            "outputTokens":9223372036854775808,"cacheReadTokens":0,
            "cacheWriteTokens":null,"reasoningTokens":7}"#;
        conn.execute(
            "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, reason, \
             progress_json, progress_observed_at_ms, progress_first_accepted_at_ms, \
             progress_received_at_ms, result_text, result_observed_at_ms, usage_json, \
             usage_observed_at_ms) VALUES (?1, 1, 100, 300, 'idle', ?2, 10, 10, 20, 'final', 20, ?3, 30)",
            params![id.as_str(), progress, usage],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_rounds (task_id, number, started_at_ms, result_text) \
             VALUES (?1, 2, 500, '   ')",
            params![id.as_str()],
        )
        .unwrap();

        initialize(&conn, false).unwrap();
        let columns = task_round_columns(&conn).unwrap();
        assert!(!columns.iter().any(|column| column == "usage_json"));
        for expected in DERIVED_TASK_ROUND_COLUMNS {
            assert!(
                columns.iter().any(|column| column == expected),
                "missing migrated column {expected}: {columns:?}"
            );
        }
        // A migrated database is already current and reopens idempotently.
        initialize(&conn, false).unwrap();

        let first = crate::rounds::read_round_detail(&conn, &id, 1).unwrap();
        assert_eq!(first.summary.completed_steps, 2);
        assert_eq!(first.summary.known_steps, 3);
        assert!(first.summary.has_result);
        assert_eq!(first.result.as_deref(), Some("final"));
        assert_eq!(
            first.summary.usage,
            Some(protocol::Usage {
                input_tokens: Some(u64::MAX),
                output_tokens: Some(i64::MAX as u64 + 1),
                cache_read_tokens: Some(0),
                cache_write_tokens: None,
                reasoning_tokens: Some(7),
            })
        );
        assert_eq!(first.progress.as_ref().unwrap().len(), 3);

        let second = crate::rounds::read_round_detail(&conn, &id, 2).unwrap();
        assert_eq!(second.summary.completed_steps, 0);
        assert_eq!(second.summary.known_steps, 0);
        assert!(!second.summary.has_result);
        assert!(second.summary.usage.is_none());
        assert!(second.result.is_none());
    }

    const PRECEDING_TASK_ROUNDS_DDL: &str = r#"
CREATE TABLE task_rounds (
    task_id                  TEXT NOT NULL,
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
    usage_input_tokens       INTEGER,
    usage_output_tokens      INTEGER,
    usage_cache_read_tokens  INTEGER,
    usage_cache_write_tokens INTEGER,
    usage_reasoning_tokens   INTEGER,
    usage_observed_at_ms     INTEGER,
    PRIMARY KEY (task_id, number),
    CHECK (number > 0)
);
"#;

    #[test]
    fn the_preceding_round_schema_gains_nullable_tool_metric_columns() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(PRECEDING_TASK_ROUNDS_DDL).unwrap();
        let id = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        conn.execute(
            "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, reason, \
             has_result, result_text) VALUES (?1, 1, 100, 300, 'idle', 1, 'done')",
            params![id.as_str()],
        )
        .unwrap();

        initialize(&conn, false).unwrap();
        let columns = task_round_columns(&conn).unwrap();
        for expected in ROUND_TOOL_METRIC_COLUMNS {
            assert!(
                columns.iter().any(|column| column == expected),
                "missing migrated column {expected}: {columns:?}"
            );
        }
        let row = crate::rounds::load_round(&conn, &id, 1).unwrap();
        assert_eq!(row.tool_duration_ms, None);
        assert_eq!(row.tool_call_count, None);
        assert_eq!(row.tool_error_count, None);
        assert_eq!(row.result_text.as_deref(), Some("done"));
        // Reopening a migrated database is idempotent.
        initialize(&conn, false).unwrap();
    }

    const TASKS_DDL: &str = r#"
CREATE TABLE tasks (
    id                     TEXT PRIMARY KEY NOT NULL,
    parent_task_id         TEXT,
    root_task_id           TEXT NOT NULL,
    depth                  INTEGER NOT NULL,
    source_task_id         TEXT,
    space_id               TEXT NOT NULL,
    title                  TEXT NOT NULL,
    definition_json        TEXT NOT NULL,
    status                 TEXT,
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
    archived_at_ms         INTEGER
);
"#;

    fn insert_task_definition_row(conn: &Connection, id: &str, definition_json: &str) {
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
             created_at_ms, updated_at_ms) VALUES (?1, ?1, 1, 'general', 'title', ?2, 1, 1)",
            params![id, definition_json],
        )
        .unwrap();
    }

    #[test]
    fn the_preceding_task_definition_json_migrates_to_columns_only_payload() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(TASKS_DDL).unwrap();
        let legacy = r#"{"title":"Old","prompt":"p","spaceId":"general",
            "parentTaskId":null,"sourceTaskId":null,"dependencies":[],
            "tags":["a"],"metadata":{}}"#;
        insert_task_definition_row(&conn, "ABCDEFGHJKMNPQRS", legacy);

        initialize(&conn, false).unwrap();
        let raw: String = conn
            .query_row(
                "SELECT definition_json FROM tasks WHERE id = 'ABCDEFGHJKMNPQRS'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        for removed in [
            "title",
            "spaceId",
            "parentTaskId",
            "sourceTaskId",
            "dependencies",
        ] {
            assert!(value.get(removed).is_none(), "{removed} remains in {value}");
        }
        assert_eq!(value["prompt"], "p");
        assert_eq!(value["tags"][0], "a");

        // Reopening an already migrated database is idempotent.
        initialize(&conn, false).unwrap();
        let after: String = conn
            .query_row(
                "SELECT definition_json FROM tasks WHERE id = 'ABCDEFGHJKMNPQRS'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(after, raw);
    }

    #[test]
    fn a_failed_task_definition_migration_rolls_back_and_preserves_legacy_json() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(TASKS_DDL).unwrap();
        let legacy = r#"{"title":"Old","prompt":"p","spaceId":"general"}"#;
        insert_task_definition_row(&conn, "ABCDEFGHJKMNPQRS", legacy);
        insert_task_definition_row(&conn, "ABCDEFGHJKMNPQRT", "not json");

        let error = initialize(&conn, false).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("stored Task definition is unreadable"),
            "{error}"
        );
        let kept: String = conn
            .query_row(
                "SELECT definition_json FROM tasks WHERE id = 'ABCDEFGHJKMNPQRS'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            kept, legacy,
            "the valid row was rolled back with the failure"
        );
        let corrupt: String = conn
            .query_row(
                "SELECT definition_json FROM tasks WHERE id = 'ABCDEFGHJKMNPQRT'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(corrupt, "not json");
    }

    const LEGACY_INBOX_DDL: &str = r#"
CREATE TABLE spaces (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
INSERT INTO spaces VALUES ('general', 'General', 0, 0);
CREATE TABLE workers (
    worker_id TEXT PRIMARY KEY NOT NULL,
    token_sha256 TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0,
    approval TEXT NOT NULL DEFAULT 'pending',
    permission_tier TEXT NOT NULL DEFAULT 'worker',
    name TEXT,
    inventory_json TEXT,
    last_seen_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    rotated_at_ms INTEGER
);
INSERT INTO workers (worker_id, token_sha256, created_at_ms)
VALUES ('0000000000000000', 'hash', 1);
CREATE TABLE tasks (
    id TEXT PRIMARY KEY NOT NULL,
    space_id TEXT NOT NULL
);
INSERT INTO tasks VALUES ('ABCDEFGHJKMNPQRS', 'general');
CREATE TABLE inbox_messages (
    id               TEXT PRIMARY KEY NOT NULL,
    sender_worker_id TEXT NOT NULL REFERENCES workers(worker_id),
    task_id          TEXT NOT NULL REFERENCES tasks(id),
    markdown         TEXT NOT NULL,
    decision_json    TEXT,
    created_at_ms    INTEGER NOT NULL,
    read_at_ms       INTEGER,
    withdrawn_at_ms  INTEGER
);
CREATE INDEX idx_inbox_created ON inbox_messages(created_at_ms, id);
CREATE TABLE inbox_answers (
    message_id          TEXT PRIMARY KEY NOT NULL REFERENCES inbox_messages(id) ON DELETE CASCADE,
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
"#;

    #[test]
    fn the_preceding_inbox_messages_shape_migrates_to_unified_messages() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(LEGACY_INBOX_DDL).unwrap();
        conn.execute(
            "INSERT INTO inbox_messages (id, sender_worker_id, task_id, markdown, decision_json, \
             created_at_ms, read_at_ms) VALUES ('msg_00000000000000000000000000000001', \
             '0000000000000000', 'ABCDEFGHJKMNPQRS', 'hello', '{\"choices\":[]}', 10, 20)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO inbox_answers (message_id, choice_id, responder_kind, answered_at_ms, \
             append_json) VALUES ('msg_00000000000000000000000000000001', 'go', 'admin', 30, '{}')",
            [],
        )
        .unwrap();

        initialize(&conn, false).unwrap();
        let names = table_names(&conn);
        assert!(names.contains(&"messages".to_string()));
        assert!(!names.contains(&"inbox_messages".to_string()));
        let row: (String, String, String, i64, String) = conn
            .query_row(
                "SELECT space_id, sender_kind, visibility, in_inbox, markdown FROM messages \
                 WHERE id = 'msg_00000000000000000000000000000001'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "general".into(),
                "task".into(),
                "inbox_only".into(),
                1,
                "hello".into()
            )
        );
        let answer: (String, String) = conn
            .query_row(
                "SELECT choice_id, responder_kind FROM inbox_answers",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(answer, ("go".into(), "admin".into()));
        // Reopening an already migrated database is idempotent.
        initialize(&conn, false).unwrap();
    }

    #[test]
    fn an_orphaned_legacy_inbox_message_rolls_back_the_messages_cutover() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(LEGACY_INBOX_DDL).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
        conn.execute(
            "INSERT INTO inbox_messages (id, sender_worker_id, task_id, markdown, created_at_ms) \
             VALUES ('msg_00000000000000000000000000000001', '0000000000000000', \
             'ABCDEFGHJKMNPQRT', 'orphan', 10)",
            [],
        )
        .unwrap();
        let error = initialize(&conn, false).unwrap_err();
        assert!(error.to_string().contains("no originating Task"), "{error}");
        let names = table_names(&conn);
        assert!(names.contains(&"inbox_messages".to_string()));
        assert!(!names.contains(&"messages".to_string()));
    }

    #[test]
    fn a_failed_round_migration_rolls_back_to_the_old_schema_and_data() {
        for (progress, usage, needle) in [
            ("{not json", None, "progress is unreadable"),
            (
                r#"{"progress":[]}"#,
                Some("{not json"),
                "usage is unreadable",
            ),
        ] {
            let conn = Connection::open_in_memory().unwrap();
            conn.execute_batch(OLD_TASK_ROUNDS_DDL).unwrap();
            conn.execute(
                "INSERT INTO task_rounds (task_id, number, started_at_ms, progress_json, usage_json) \
                 VALUES (?1, 1, 100, ?2, ?3)",
                params![
                    protocol::TaskId::new("ABCDEFGHJKMNPQRS")
                        .unwrap()
                        .as_str(),
                    progress,
                    usage
                ],
            )
            .unwrap();
            let error = initialize(&conn, false).unwrap_err();
            assert!(error.to_string().contains(needle), "{error}");
            let columns = task_round_columns(&conn).unwrap();
            assert!(columns.iter().any(|column| column == "usage_json"));
            assert!(!columns
                .iter()
                .any(|column| column == "progress_known_steps"));
            let kept: Option<String> = conn
                .query_row("SELECT usage_json FROM task_rounds", [], |row| row.get(0))
                .unwrap();
            assert_eq!(kept.as_deref(), usage);
        }
    }

    const PRECEDING_PRIORITY_DDL: &str = r#"
CREATE TABLE spaces (
    id            TEXT PRIMARY KEY NOT NULL,
    name          TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
INSERT INTO spaces (id, name, created_at_ms, updated_at_ms)
VALUES ('general', 'General', 1, 1);
CREATE TABLE tasks (
    id                     TEXT PRIMARY KEY NOT NULL,
    parent_task_id         TEXT,
    root_task_id           TEXT NOT NULL,
    depth                  INTEGER NOT NULL,
    source_task_id         TEXT REFERENCES tasks(id),
    space_id               TEXT NOT NULL REFERENCES spaces(id),
    handle                 TEXT,
    title                  TEXT NOT NULL,
    definition_json        TEXT NOT NULL,
    status                 TEXT,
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
    archived_at_ms         INTEGER
);
CREATE TABLE roles (
    name          TEXT PRIMARY KEY NOT NULL,
    description   TEXT NOT NULL DEFAULT '',
    prompt_key    TEXT,
    space_id      TEXT REFERENCES spaces(id),
    tags_json     TEXT NOT NULL DEFAULT '[]',
    routing_json  TEXT NOT NULL DEFAULT '{}',
    execution_json TEXT NOT NULL DEFAULT '{}',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
"#;

    /// A database at the immediately preceding Tasks/`roles` shape (with `handle`, without
    /// `priority`) gains both `priority` columns in one transaction, defaulting existing
    /// rows to `normal` (rank 1), and reopens idempotently.
    #[test]
    fn the_preceding_tasks_and_roles_gain_priority_columns_with_normal_default() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(PRECEDING_PRIORITY_DDL).unwrap();
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
             status, created_at_ms, updated_at_ms) \
             VALUES ('ABCDEFGHJKMNPQRS', 'ABCDEFGHJKMNPQRS', 1, 'general', 'old', \
             '{\"prompt\":\"p\"}', 'queued', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO roles (name, description, created_at_ms, updated_at_ms) \
             VALUES ('reviewer', '', 1, 1)",
            [],
        )
        .unwrap();

        initialize(&conn, false).unwrap();
        let columns = table_columns(&conn, "tasks").unwrap();
        assert!(
            columns.iter().any(|column| column == "priority"),
            "{columns:?}"
        );
        let roles_columns = table_columns(&conn, "roles").unwrap();
        assert!(
            roles_columns.iter().any(|column| column == "priority"),
            "{roles_columns:?}"
        );
        let task_rank: i64 = conn
            .query_row(
                "SELECT priority FROM tasks WHERE id = 'ABCDEFGHJKMNPQRS'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(task_rank, 1, "existing Tasks default to normal");
        let role_rank: i64 = conn
            .query_row(
                "SELECT priority FROM roles WHERE name = 'reviewer'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(role_rank, 1, "existing Roles default to normal");
        let queued_index: Option<String> = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type = 'index' \
                 AND name = 'idx_tasks_queued_order'",
                [],
                |row| row.get(0),
            )
            .optional()
            .unwrap();
        assert!(
            queued_index
                .as_deref()
                .is_some_and(|sql| sql.contains("priority DESC")),
            "the migrated database gains the claim-order index: {queued_index:?}"
        );

        // Reopening an already migrated database is idempotent.
        initialize(&conn, false).unwrap();
    }

    #[test]
    fn the_preceding_schema_backfills_the_search_index_and_reopens_idempotently() {
        let conn = Connection::open_in_memory().unwrap();
        initialize(&conn, false).unwrap();
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
             status, created_at_ms, updated_at_ms) \
             VALUES ('ABCDEFGHJKMNPQRS', 'ABCDEFGHJKMNPQRS', 1, 'general', 'Legacy task title', \
             '{}', 'queued', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, space_id, sender_kind, markdown, in_inbox, visibility, \
             created_at_ms) VALUES ('msg_00000000000000000000000000000001', 'general', 'admin', \
             'Legacy space message', 0, 'space', 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, space_id, sender_kind, markdown, in_inbox, visibility, \
             created_at_ms) VALUES ('msg_00000000000000000000000000000002', 'general', 'admin', \
             'Hidden inbox term', 1, 'inbox_only', 3)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO documents (id, space_id, markdown, revision, updated_by_kind, \
             updated_at_ms) VALUES ('hub:memory', NULL, 'Legacy hub document', 1, 'admin', 4)",
            [],
        )
        .unwrap();

        // Remove the search index to model the immediately preceding database shape.
        conn.execute_batch(
            "DROP TRIGGER task_search_ai; DROP TRIGGER task_search_ad; DROP TRIGGER task_search_au; \
             DROP TRIGGER message_search_ai; DROP TRIGGER message_search_ad; \
             DROP TRIGGER message_search_au; DROP TRIGGER document_search_ai; \
             DROP TRIGGER document_search_ad; DROP TRIGGER document_search_au; \
             DROP TABLE task_search; DROP TABLE message_search; DROP TABLE document_search;",
        )
        .unwrap();

        initialize(&conn, false).unwrap();
        let count = |table: &str, term: &str| -> i64 {
            conn.query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE {table} MATCH '{term}'"),
                [],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(count("task_search", "legacy"), 1);
        assert_eq!(count("message_search", "legacy"), 1);
        assert_eq!(count("message_search", "hidden"), 0);
        assert_eq!(count("document_search", "legacy"), 1);

        // The recreated triggers keep indexing subsequent writes, and reopening is idempotent.
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
             status, created_at_ms, updated_at_ms) \
             VALUES ('ABCDEFGHJKMNPQRT', 'ABCDEFGHJKMNPQRT', 1, 'general', 'Fresh trigger title', \
             '{}', 'queued', 5, 5)",
            [],
        )
        .unwrap();
        assert_eq!(count("task_search", "trigger"), 1);
        initialize(&conn, false).unwrap();
        assert_eq!(count("task_search", "legacy"), 1);
        assert_eq!(count("task_search", "trigger"), 1);
    }

    #[test]
    fn a_pending_search_rebuild_recovers_rowids_and_filters_inbox_only_on_initialize() {
        let conn = Connection::open_in_memory().unwrap();
        initialize(&conn, false).unwrap();
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
             status, created_at_ms, updated_at_ms) \
             VALUES ('ABCDEFGHJKMNPQRS', 'ABCDEFGHJKMNPQRS', 1, 'general', 'Recovery task', \
             '{}', 'queued', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, space_id, sender_kind, markdown, in_inbox, visibility, \
             created_at_ms) VALUES ('msg_00000000000000000000000000000001', 'general', 'admin', \
             'Recovery visible message', 0, 'space', 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO messages (id, space_id, sender_kind, markdown, in_inbox, visibility, \
             created_at_ms) VALUES ('msg_00000000000000000000000000000002', 'general', 'admin', \
             'Recovery inboxonly message', 1, 'inbox_only', 3)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO documents (id, space_id, markdown, revision, updated_by_kind, \
             updated_at_ms) VALUES ('hub:memory', NULL, 'Recovery document', 1, 'admin', 4)",
            [],
        )
        .unwrap();

        // Simulate a crash after VACUUM renumbered implicit rowids: move content rowids
        // without firing the search triggers, leak inbox_only tokens into message_search,
        // and persist the pending-rebuild marker.
        conn.execute_batch(
            "UPDATE tasks SET rowid = rowid + 10; \
             UPDATE messages SET rowid = rowid + 10; \
             UPDATE documents SET rowid = rowid + 10; \
             INSERT INTO message_search(rowid, markdown) \
                 SELECT rowid, markdown FROM messages WHERE visibility = 'inbox_only'; \
             UPDATE search_state SET rebuild_pending = 1;",
        )
        .unwrap();
        let leaked: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message_search WHERE message_search MATCH 'inboxonly'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(leaked, 1, "fixture must leak inbox_only into the FTS index");
        let misaligned: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM task_search JOIN tasks t ON t.rowid = task_search.rowid \
                 WHERE task_search MATCH 'Recovery'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(misaligned, 0, "fixture must start with rowid misalignment");

        // Hub initialization completes the pending rebuild before serving requests.
        initialize(&conn, false).unwrap();
        let pending: i64 = conn
            .query_row(
                "SELECT rebuild_pending FROM search_state WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending, 0);
        let leaked_after: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM message_search WHERE message_search MATCH 'inboxonly'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            leaked_after, 0,
            "recovery must remove inbox_only tokens from the underlying FTS index"
        );
        for (table, content_table, id) in [
            ("task_search", "tasks", "ABCDEFGHJKMNPQRS"),
            (
                "message_search",
                "messages",
                "msg_00000000000000000000000000000001",
            ),
            ("document_search", "documents", "hub:memory"),
        ] {
            let matched: i64 = conn
                .query_row(
                    &format!(
                        "SELECT COUNT(*) FROM {table} JOIN {content_table} c \
                         ON c.rowid = {table}.rowid \
                         WHERE {table} MATCH 'Recovery' AND c.id = ?1"
                    ),
                    params![id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(matched, 1, "{table} must be aligned after recovery");
        }
    }

    #[test]
    fn the_active_handle_index_is_rebuilt_for_failed_terminals() {
        let conn = Connection::open_in_memory().unwrap();
        initialize(&conn, false).unwrap();
        conn.execute_batch(
            "DROP INDEX idx_tasks_space_active_handle; \
             CREATE UNIQUE INDEX idx_tasks_space_active_handle ON tasks(space_id, handle) \
             WHERE handle IS NOT NULL AND status NOT IN ('finished', 'cancelled');",
        )
        .unwrap();
        initialize(&conn, false).unwrap();
        let sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = 'idx_tasks_space_active_handle'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(sql.contains("failed"), "{sql}");
    }

    #[test]
    fn the_preceding_hub_settings_shape_gains_nullable_runtime_columns() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE hub_settings ( \
                singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1), \
                require_worker_approval INTEGER NOT NULL, \
                web_admin_token_hash TEXT \
             ); \
             INSERT INTO hub_settings VALUES (1, 0, 'kept-verifier');",
        )
        .unwrap();
        initialize(&conn, false).unwrap();
        let columns = table_columns(&conn, "hub_settings").unwrap();
        for expected in [
            "archive_retention_days",
            "mcp_mode",
            "mcp_allow_admin_token",
            "mcp_oauth_allowed_subjects_json",
            "mcp_oauth_allowed_emails_json",
        ] {
            assert!(
                columns.iter().any(|column| column == expected),
                "{expected}"
            );
        }
        type HubSettingsRow = (
            i64,
            String,
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<String>,
            Option<String>,
        );
        let row: HubSettingsRow = conn
            .query_row(
                "SELECT require_worker_approval, web_admin_token_hash, archive_retention_days, \
                        mcp_mode, mcp_allow_admin_token, mcp_oauth_allowed_subjects_json, \
                        mcp_oauth_allowed_emails_json \
                 FROM hub_settings WHERE singleton = 1",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row.0, 0);
        assert_eq!(row.1, "kept-verifier");
        assert_eq!(row.2, None);
        assert_eq!(row.3, None);
        assert_eq!(row.4, None);
        assert_eq!(row.5, None);
        assert_eq!(row.6, None);
        // Reopening is idempotent.
        initialize(&conn, false).unwrap();
        assert_eq!(
            table_columns(&conn, "hub_settings").unwrap().len(),
            columns.len()
        );
    }
}
