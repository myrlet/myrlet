//! File-backed reopen idempotency and foreign-key cascade guards for the Hub schema.

use rusqlite::{params, Connection};
use store::test_support::in_memory_connection;
use store::HubStore;

fn count_where(conn: &Connection, table: &str, column: &str, value: &str) -> i64 {
    conn.query_row(
        &format!("SELECT COUNT(*) FROM {table} WHERE {column} = ?1"),
        [value],
        |row| row.get(0),
    )
    .unwrap()
}

fn assert_foreign_keys_clean(conn: &Connection) {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check").unwrap();
    let mut rows = stmt.query([]).unwrap();
    assert!(
        rows.next().unwrap().is_none(),
        "PRAGMA foreign_key_check found a broken reference"
    );
}

fn seed_task(conn: &Connection, id: &str) {
    conn.execute(
        "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
         status, created_at_ms, updated_at_ms, terminal_at_ms, archived_at_ms) \
         VALUES (?1, ?1, 1, 'general', ?1, '{}', 'finished', 1, 1, 1, 1)",
        [id],
    )
    .unwrap();
}

fn schema_snapshot(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT type || ':' || name || ':' || tbl_name || ':' || COALESCE(sql, '') \
             FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .unwrap();
    stmt.query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn seed_snapshot(conn: &Connection) -> Vec<String> {
    let mut rows = Vec::new();
    for sql in [
        "SELECT 'space:' || id || ':' || name || ':' || created_at_ms || ':' || updated_at_ms \
         FROM spaces ORDER BY id",
        "SELECT 'prompt:' || id || ':' || text || ':' || created_at_ms || ':' || updated_at_ms \
         FROM prompts ORDER BY id",
    ] {
        let mut stmt = conn.prepare(sql).unwrap();
        rows.extend(
            stmt.query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap),
        );
    }
    rows
}

#[test]
fn reopening_a_current_catalog_is_idempotent_and_preserves_seed_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hub/hub.sqlite");
    drop(HubStore::open(&path).unwrap());

    let (schema_before, seed_before, schema_version_before) = {
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) \
             VALUES ('kept', 'Kept', 7, 8)",
            [],
        )
        .unwrap();
        (
            schema_snapshot(&conn),
            seed_snapshot(&conn),
            conn.query_row("PRAGMA schema_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
        )
    };

    for _ in 0..2 {
        drop(HubStore::open(&path).unwrap());
    }

    let conn = Connection::open(&path).unwrap();
    assert_eq!(schema_snapshot(&conn), schema_before);
    assert_eq!(seed_snapshot(&conn), seed_before);
    assert_eq!(
        conn.query_row("PRAGMA schema_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        schema_version_before
    );
    assert_eq!(
        conn.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
            .unwrap()
            .to_ascii_lowercase(),
        "wal"
    );
    assert_foreign_keys_clean(&conn);
}

#[test]
fn deleting_a_task_cascades_every_task_owned_row_and_preserves_peers() {
    let conn = in_memory_connection().unwrap();
    assert_eq!(
        conn.query_row("PRAGMA foreign_keys", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        1
    );
    conn.execute(
        "INSERT INTO workers \
         (worker_id, token_sha256, revoked, approval, permission_tier, created_at_ms) \
         VALUES ('worker_delete', 'hash', 0, 'approved', 'worker', 1)",
        [],
    )
    .unwrap();
    seed_task(&conn, "task_delete");
    seed_task(&conn, "task_keep");
    for (task_id, slot_id) in [("task_delete", "slot-1"), ("task_keep", "slot-2")] {
        conn.execute(
            "INSERT INTO task_claims \
             (task_id, worker_id, slot_id, executor_kind, claimed_at_ms, claimed_context_json) \
             VALUES (?1, 'worker_delete', ?2, 'process', 1, '{}')",
            params![task_id, slot_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_rounds (task_id, number, started_at_ms) VALUES (?1, 1, 1)",
            [task_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_activity (task_id, seq, payload_json) VALUES (?1, 1, '{}')",
            [task_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_artifacts \
             (task_id, artifact_id, name, size_bytes, sha256, created_at_ms) \
             VALUES (?1, 'artifact', 'file', 1, 'hash', 1)",
            [task_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_links (task_id, link_id, url) \
             VALUES (?1, 'link', 'https://example.com')",
            [task_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_archives \
             (task_id, storage_path, compressed_length, raw_length, raw_sha256, \
              confirmed_at_ms, updated_at_ms) \
             VALUES (?1, 'archive.gz', 1, 1, 'hash', 1, 1)",
            [task_id],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO task_dependencies (task_id, depends_on_task_id, condition) \
         VALUES ('task_keep', 'task_delete', 'finished')",
        [],
    )
    .unwrap();

    conn.execute("DELETE FROM tasks WHERE id = 'task_delete'", [])
        .unwrap();

    for table in [
        "task_claims",
        "task_rounds",
        "task_activity",
        "task_artifacts",
        "task_links",
        "task_archives",
    ] {
        assert_eq!(
            count_where(&conn, table, "task_id", "task_delete"),
            0,
            "{table}"
        );
        assert_eq!(
            count_where(&conn, table, "task_id", "task_keep"),
            1,
            "{table}"
        );
    }
    assert_eq!(
        count_where(&conn, "task_dependencies", "task_id", "task_keep"),
        0
    );
    assert_eq!(count_where(&conn, "tasks", "id", "task_delete"), 0);
    assert_eq!(count_where(&conn, "tasks", "id", "task_keep"), 1);
    assert_foreign_keys_clean(&conn);
}

#[test]
fn deleting_a_space_cascades_owned_rows_without_touching_peer_rows() {
    let conn = in_memory_connection().unwrap();
    conn.execute(
        "INSERT INTO workers \
         (worker_id, token_sha256, revoked, approval, permission_tier, created_at_ms) \
         VALUES ('worker_space', 'hash', 0, 'approved', 'worker', 1)",
        [],
    )
    .unwrap();
    conn.execute_batch(
        "INSERT INTO spaces VALUES ('delete', 'Delete', 1, 1), ('keep', 'Keep', 1, 1);
         INSERT INTO space_worker_grants
             (space_id, worker_id, access_level, created_at_ms, updated_at_ms)
         VALUES ('delete', 'worker_space', 'read', 1, 1),
                ('keep', 'worker_space', 'read', 1, 1);
         INSERT INTO documents
             (id, space_id, markdown, revision, updated_by_kind, updated_at_ms)
         VALUES ('space:delete:board', 'delete', 'delete board', 1, 'admin', 1),
                ('space:delete:memory', 'delete', 'delete memory', 1, 'admin', 1),
                ('space:keep:board', 'keep', 'keep board', 1, 'admin', 1);
         INSERT INTO document_revisions
             (doc_id, revision, markdown, updated_by_kind, saved_at_ms)
         VALUES ('space:delete:board', 1, 'old delete board', 'admin', 1),
                ('space:delete:memory', 1, 'old delete memory', 'admin', 1),
                ('space:keep:board', 1, 'old keep board', 'admin', 1);
         INSERT INTO messages (id, space_id, sender_kind, markdown, created_at_ms)
         VALUES ('msg_delete', 'delete', 'admin', 'delete message', 1),
                ('msg_keep', 'keep', 'admin', 'keep message', 1);",
    )
    .unwrap();

    conn.execute("DELETE FROM spaces WHERE id = 'delete'", [])
        .unwrap();

    assert_eq!(count_where(&conn, "documents", "space_id", "delete"), 0);
    assert_eq!(count_where(&conn, "documents", "space_id", "keep"), 1);
    assert_eq!(
        count_where(&conn, "document_revisions", "doc_id", "space:delete:board"),
        0
    );
    assert_eq!(
        count_where(&conn, "document_revisions", "doc_id", "space:delete:memory"),
        0
    );
    assert_eq!(
        count_where(&conn, "document_revisions", "doc_id", "space:keep:board"),
        1
    );
    assert_eq!(
        count_where(&conn, "space_worker_grants", "space_id", "delete"),
        0
    );
    assert_eq!(
        count_where(&conn, "space_worker_grants", "space_id", "keep"),
        1
    );
    assert_eq!(count_where(&conn, "messages", "space_id", "delete"), 0);
    assert_eq!(count_where(&conn, "messages", "space_id", "keep"), 1);

    conn.execute(
        "INSERT INTO inbox_answers \
         (message_id, choice_id, responder_kind, answered_at_ms, append_json) \
         VALUES ('msg_keep', 'ok', 'admin', 1, '{}')",
        [],
    )
    .unwrap();
    conn.execute("DELETE FROM messages WHERE id = 'msg_keep'", [])
        .unwrap();
    assert_eq!(
        count_where(&conn, "inbox_answers", "message_id", "msg_keep"),
        0
    );

    conn.execute("DELETE FROM workers WHERE worker_id = 'worker_space'", [])
        .unwrap();
    assert_eq!(
        count_where(&conn, "space_worker_grants", "space_id", "keep"),
        0
    );
    assert_foreign_keys_clean(&conn);
}

#[test]
fn deleting_a_schedule_cascades_occurrences_without_deleting_the_task() {
    let conn = in_memory_connection().unwrap();
    seed_task(&conn, "task_occurrence");
    conn.execute_batch(
        "INSERT INTO schedules
             (id, name, definition_json, enabled, created_at_ms, updated_at_ms)
         VALUES ('sched_delete', 'Delete', '{}', 1, 1, 1),
                ('sched_keep', 'Keep', '{}', 1, 1, 1);
         INSERT INTO schedule_occurrences
             (schedule_id, occurrence_at_ms, task_id, created_at_ms)
         VALUES ('sched_delete', 10, 'task_occurrence', 1),
                ('sched_keep', 20, 'task_occurrence', 1);",
    )
    .unwrap();
    conn.execute("DELETE FROM schedules WHERE id = 'sched_delete'", [])
        .unwrap();
    assert_eq!(
        count_where(&conn, "schedule_occurrences", "schedule_id", "sched_delete"),
        0
    );
    assert_eq!(
        count_where(&conn, "schedule_occurrences", "schedule_id", "sched_keep"),
        1
    );
    assert_eq!(count_where(&conn, "tasks", "id", "task_occurrence"), 1);
    assert_foreign_keys_clean(&conn);
}
