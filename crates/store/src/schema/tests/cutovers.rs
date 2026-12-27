//! Existing Hub data survives targeted schema cutovers and repeated opens.

use rusqlite::params;

use super::*;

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
    conn.execute_batch(MESSAGING).unwrap();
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
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE id = 'GROUP00000000002' OR id = 'EMPTY00000000004'",
            [],
            |row| row.get(0),
        )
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
    let old_webhooks = MESSAGING
        .replace("    headers_nonce      BLOB,\n", "")
        .replace("    headers_ciphertext BLOB,\n", "");
    assert_ne!(old_webhooks, MESSAGING);
    conn.execute_batch(&old_schema).unwrap();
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
