//! Upgrade compatibility for pre-release stored definitions and file-backed schema cutovers.

use protocol::{PendingTaskUpdate, PutPromptRequest};
use rusqlite::Connection;
use store::access::Coordinator;
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::task::{claim, definition, submit};
use common::worker::{enrolled, worker};
use common::T0;

fn table_columns(conn: &Connection, table: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .unwrap();
    stmt.query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn row_snapshot(conn: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = conn.prepare(sql).unwrap();
    stmt.query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn database_snapshot(conn: &Connection) -> Vec<String> {
    let mut snapshot = row_snapshot(
        conn,
        "SELECT type || ':' || name || ':' || tbl_name || ':' || COALESCE(sql, '') \
         FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
    );
    for (name, sql) in [
        (
            "spaces",
            "SELECT quote(id) || '|' || quote(name) || '|' || quote(created_at_ms) || '|' \
             || quote(updated_at_ms) FROM spaces ORDER BY id",
        ),
        (
            "prompts",
            "SELECT quote(id) || '|' || quote(text) || '|' || quote(created_at_ms) || '|' \
             || quote(updated_at_ms) FROM prompts ORDER BY id",
        ),
        (
            "tasks",
            "SELECT quote(id) || '|' || quote(parent_task_id) || '|' || quote(root_task_id) \
             || '|' || quote(depth) || '|' || quote(status) FROM tasks ORDER BY id",
        ),
        (
            "admin_credentials",
            "SELECT quote(credential_id) || '|' || quote(token_sha256) || '|' || quote(tier) \
             || '|' || quote(label) || '|' || quote(created_at_ms) \
             FROM admin_credentials ORDER BY credential_id",
        ),
        (
            "enrollment_codes",
            "SELECT quote(code_sha256) || '|' || quote(auto_approve) || '|' \
             || quote(expires_at_ms) FROM enrollment_codes ORDER BY code_sha256",
        ),
        (
            "webhooks",
            "SELECT quote(id) || '|' || quote(url) || '|' || quote(headers_nonce) || '|' \
             || quote(headers_ciphertext) FROM webhooks ORDER BY id",
        ),
    ] {
        snapshot.extend(
            row_snapshot(conn, sql)
                .into_iter()
                .map(|row| format!("{name}:{row}")),
        );
    }
    snapshot
}

#[tokio::test]
async fn legacy_stored_task_definition_kind_is_ignored_on_read_edit_and_claim() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let id = submit(&store, "legacy-task", definition("legacy")).await;
    store
        .execute_test_sql(format!(
            "UPDATE tasks SET definition_json = json_set(definition_json, '$.kind', 'execution') \
             WHERE id = '{}'",
            id.as_str()
        ))
        .await
        .unwrap();

    // Full detail read strips the legacy key from stored JSON.
    let record = store.get_task(id.clone()).await.unwrap();
    assert_eq!(record.task.title, "legacy");

    // Pending edit rebuilds the definition and writes the canonical JSON without `kind`.
    let update: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "title": "edited" })).unwrap();
    store
        .update_task(
            "legacy-edit".into(),
            id.clone(),
            update,
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(id.clone()).await.unwrap().task.title,
        "edited"
    );

    // Claim re-reads the queued definition through the same stored-definition path.
    store
        .execute_test_sql(format!(
            "UPDATE tasks SET definition_json = json_set(definition_json, '$.kind', 'execution') \
             WHERE id = '{}'",
            id.as_str()
        ))
        .await
        .unwrap();
    let (claimed, _) = store
        .claim_task(worker(), claim(&id), T0 + 2)
        .await
        .unwrap();
    assert_eq!(claimed.task.title, "edited");
}

#[tokio::test]
async fn legacy_stored_schedule_definition_kind_is_ignored_on_read_and_fire() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let request: protocol::CreateScheduleRequest = serde_json::from_value(serde_json::json!({
        "name": "legacy schedule",
        "definition": { "title": "scheduled", "prompt": "run" },
        "nextTriggerAtMs": T0 + 60_000,
    }))
    .unwrap();
    let (schedule, _) = store
        .create_schedule("legacy-schedule".into(), request, Coordinator::admin(), T0)
        .await
        .unwrap();
    store
        .execute_test_sql(format!(
            "UPDATE schedules SET definition_json = json_set(definition_json, '$.kind', 'execution') \
             WHERE id = '{}'",
            schedule.id.as_str()
        ))
        .await
        .unwrap();

    let listed = store.list_schedules(Coordinator::admin()).await.unwrap();
    assert_eq!(listed.schedules[0].definition.title, "scheduled");
    let loaded = store
        .get_schedule(schedule.id.clone(), Coordinator::admin())
        .await
        .unwrap();
    assert_eq!(loaded.definition.prompt, "run");
    let due = store.due_schedule_ids(T0 + 60_000, None).await.unwrap();
    assert!(due.ids.contains(&schedule.id));
    let events = store
        .fire_schedule(schedule.id.clone(), T0 + 60_000)
        .await
        .unwrap();
    assert!(!events.is_empty());
}

/// A file-backed pre-cutover catalog must receive every additive, index, search, and journal
/// migration once. Closing and reopening it preserves the migrated schema and rows without
/// reseeding prompts, rewriting the legacy marker, or duplicating any data.
#[tokio::test]
async fn file_backed_migration_and_reopen_are_idempotent() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    protocol::ensure_private_dir(&hub_dir).unwrap();
    let path = hub_dir.join("hub.sqlite");

    {
        let store = HubStore::open(&path).unwrap();
        store
            .put_prompt(
                "hub".into(),
                PutPromptRequest {
                    text: "kept across reopen".into(),
                },
                T0,
            )
            .await
            .unwrap();
    }

    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE admin_credentials DROP COLUMN tier;
             ALTER TABLE admin_credentials DROP COLUMN label;
             ALTER TABLE enrollment_codes DROP COLUMN auto_approve;
             ALTER TABLE webhooks DROP COLUMN headers_nonce;
             ALTER TABLE webhooks DROP COLUMN headers_ciphertext;
             CREATE TABLE search_state (value INTEGER);
             INSERT INTO admin_credentials (credential_id, token_sha256, created_at_ms)
                 VALUES ('legacy-admin', 'hash', 7);
             INSERT INTO enrollment_codes
                 (code_sha256, suggested_worker_id, expires_at_ms, consumed_at_ms, created_at_ms)
                 VALUES ('legacy-code', NULL, 10, NULL, 1);
             INSERT INTO webhooks
                 (id, url, events_json, space_id, task_id, worker_id, enabled,
                  secret_nonce, secret_ciphertext, bearer_nonce, bearer_ciphertext,
                  created_at_ms, updated_at_ms)
                 VALUES ('legacy-hook', 'https://example.com/h', '[\"task.failed\"]',
                         NULL, NULL, NULL, 1, NULL, NULL, NULL, NULL, 1, 1);
             PRAGMA user_version = 17;",
        )
        .unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "delete");
    }

    {
        let store = HubStore::open(&path).unwrap();
        let prompt = store.get_prompt("hub".into()).await.unwrap();
        assert_eq!(prompt.text, "kept across reopen");
        assert_eq!(store.list_prompts().await.unwrap().prompts.len(), 1);
    }

    let first_snapshot = {
        let conn = Connection::open(&path).unwrap();
        for (table, expected) in [
            ("admin_credentials", "tier"),
            ("admin_credentials", "label"),
            ("enrollment_codes", "auto_approve"),
            ("webhooks", "headers_nonce"),
            ("webhooks", "headers_ciphertext"),
        ] {
            assert!(
                table_columns(&conn, table).contains(&expected.to_string()),
                "{table}.{expected} was not added"
            );
        }
        let search_tables: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_schema WHERE name = 'search_state'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(search_tables, 0);
        let (tier, label): (String, Option<String>) = conn
            .query_row(
                "SELECT tier, label FROM admin_credentials \
                 WHERE credential_id = 'legacy-admin'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!((tier.as_str(), label), ("admin", None));
        let auto_approve: i64 = conn
            .query_row(
                "SELECT auto_approve FROM enrollment_codes \
                 WHERE code_sha256 = 'legacy-code'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(auto_approve, 0);
        let headers: (Option<Vec<u8>>, Option<Vec<u8>>) = conn
            .query_row(
                "SELECT headers_nonce, headers_ciphertext FROM webhooks \
                 WHERE id = 'legacy-hook'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(headers, (None, None));
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, 17, "the ignored legacy marker stays untouched");
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
        database_snapshot(&conn)
    };

    {
        let store = HubStore::open(&path).unwrap();
        assert_eq!(
            store.get_prompt("hub".into()).await.unwrap().text,
            "kept across reopen"
        );
    }

    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        database_snapshot(&conn),
        first_snapshot,
        "a second reopen must not rewrite schema or data"
    );
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 17);
}
