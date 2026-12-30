//! Fresh initialization and database recognition.

mod cutovers;

use super::catalog::table_exists;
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
fn a_failed_prompt_seed_rolls_back_the_fresh_catalog() -> rusqlite::Result<()> {
    let conn = Connection::open_in_memory()?;
    // Shadow the seed target without populating the main database fingerprint.
    conn.execute_batch("CREATE TEMP TABLE prompts (wrong_column TEXT)")?;
    let error = initialize(&conn, true).unwrap_err();
    assert!(error.to_string().contains("prompts"), "{error}");
    assert!(conn.is_autocommit());
    assert!(table_names(&conn).is_empty());

    conn.execute_batch("DROP TABLE temp.prompts")?;
    initialize(&conn, true)?;
    assert!(is_myrlet_database(&conn)?);
    Ok(())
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
    let worker_token_index: String = conn
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type = 'index' \
             AND name = 'idx_workers_token_sha256'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        worker_token_index.contains("CREATE UNIQUE INDEX")
            && worker_token_index.contains("workers(token_sha256)"),
        "{worker_token_index}"
    );
    for (name, predicate) in [
        (
            "idx_task_archives_unpruned_confirmed",
            "WHERE pruned_at_ms IS NULL",
        ),
        (
            "idx_enrollment_codes_consumed_at",
            "WHERE consumed_at_ms IS NOT NULL",
        ),
        ("idx_messages_inbox_task", "WHERE in_inbox = 1"),
        (
            "idx_tasks_failed_terminal",
            "WHERE status = 'failed' AND terminal_at_ms IS NOT NULL",
        ),
        (
            "idx_tasks_unarchived_created",
            "WHERE archived_at_ms IS NULL",
        ),
        (
            "idx_tasks_archived_created",
            "WHERE archived_at_ms IS NOT NULL",
        ),
    ] {
        let sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = ?1",
                [name],
                |row| row.get(0),
            )
            .unwrap();
        assert!(sql.contains(predicate), "{name}: {sql}");
    }
    assert!(is_myrlet_database(&conn).unwrap());
}

#[test]
fn an_existing_database_is_opened_as_is_without_a_format_marker() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub.sqlite");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE evidence(value TEXT); INSERT INTO evidence VALUES ('keep')")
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
