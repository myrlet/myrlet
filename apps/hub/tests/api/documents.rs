//! Coordinator-only Document routes over HTTP.

use crate::common::{self, *};

async fn put(hub: &Hub, id: &str, token: &str, body: &str) -> (u16, Value) {
    hub.request(
        "PUT",
        &format!("/v1/documents/{id}"),
        Some(token),
        None,
        Some(body),
    )
    .await
}

fn put_body(markdown: &str, expected_revision: u64) -> String {
    json!({ "markdown": markdown, "expectedRevision": expected_revision }).to_string()
}

#[tokio::test]
async fn documents_are_coordinator_only_without_existence_oracles() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;

    for (method, path, body) in [
        ("GET", "/v1/documents/hub:memory", None),
        ("GET", "/v1/documents/space:missing:board", None),
        ("GET", "/v1/documents/hub:memory/revisions", None),
        ("GET", "/v1/documents/space:missing:board/revisions", None),
        (
            "PUT",
            "/v1/documents/hub:memory",
            Some(r#"{"markdown":"x","expectedRevision":0}"#),
        ),
        (
            "PUT",
            "/v1/documents/space:missing:memory",
            Some(r#"{"markdown":"x","expectedRevision":0}"#),
        ),
    ] {
        let anonymous = hub.request(method, path, None, None, body).await;
        assert_eq!(anonymous.0, 401, "{method} {path}: {}", anonymous.1);

        let worker = hub
            .request(method, path, Some(&credential), None, body)
            .await;
        assert_eq!(worker.0, 403, "{method} {path}: {}", worker.1);
        assert_eq!(worker.1["requiredTier"], "owner");
        assert_eq!(worker.1["currentTier"], "worker");
    }

    // An approved Owner-tier Worker may read and write; ordinary Workers stay denied.
    hub.approve(&worker_id).await;
    hub.set_tier(&worker_id, "owner").await;
    let read = hub.get_as("/v1/documents/hub:memory", &credential).await;
    assert_eq!(read.0, 200, "{}", read.1);
    assert_eq!(read.1["revision"], 0);
    assert_eq!(read.1["markdown"], "");
    let written = put(
        &hub,
        "hub:memory",
        &credential,
        &put_body("# Owner memory\n", 0),
    )
    .await;
    assert_eq!(written.0, 200, "{}", written.1);
    assert_eq!(written.1["revision"], 1);
    assert_eq!(written.1["updatedBy"]["kind"], "worker");
    assert_eq!(written.1["updatedBy"]["workerId"], worker_id);
}

#[tokio::test]
async fn document_reads_and_writes_handle_initialized_missing_and_invalid_slots() {
    let hub = start().await;

    let hub_memory = hub.get_admin("/v1/documents/hub:memory").await;
    assert_eq!(hub_memory.0, 200, "{}", hub_memory.1);
    assert_eq!(
        hub_memory.1,
        json!({
            "id": "hub:memory",
            "spaceId": null,
            "markdown": "",
            "revision": 0,
            "updatedBy": null,
            "updatedAtMs": null,
        })
    );
    let missing = hub.get_admin("/v1/documents/space:missing:board").await;
    assert_eq!(missing.0, 404, "{}", missing.1);
    assert_eq!(missing.1["error"], "NotFound");
    let invalid = hub.get_admin("/v1/documents/space:bad%20id:board").await;
    assert_eq!(invalid.0, 400, "{}", invalid.1);
    assert_eq!(invalid.1["error"], "InvalidInput");
    let missing_write = put(
        &hub,
        "space:missing:board",
        common::ADMIN,
        &put_body("x", 0),
    )
    .await;
    assert_eq!(missing_write.0, 404, "{}", missing_write.1);
    assert_eq!(missing_write.1["error"], "NotFound");
    let invalid_write = put(
        &hub,
        "space:bad%20id:board",
        common::ADMIN,
        &put_body("x", 0),
    )
    .await;
    assert_eq!(invalid_write.0, 400, "{}", invalid_write.1);
    assert_eq!(invalid_write.1["error"], "InvalidInput");

    let board = hub.get_admin("/v1/documents/space:general:board").await;
    assert_eq!(board.0, 200, "{}", board.1);
    assert_eq!(board.1["spaceId"], "general");
    assert_eq!(board.1["revision"], 0);
    assert_eq!(board.1["markdown"], "");

    let created = put(
        &hub,
        "space:general:board",
        common::ADMIN,
        &put_body("Board v1", 0),
    )
    .await;
    assert_eq!(created.0, 200, "{}", created.1);
    assert_eq!(created.1["id"], "space:general:board");
    assert_eq!(created.1["spaceId"], "general");
    assert_eq!(created.1["revision"], 1);
    assert_eq!(created.1["updatedBy"]["kind"], "admin");
    assert!(created.1["updatedAtMs"].as_i64().unwrap() > 0);

    let metadata = hub
        .get_admin("/v1/documents/space:general:board?metadataOnly=true")
        .await;
    assert_eq!(metadata.0, 200, "{}", metadata.1);
    assert_eq!(metadata.1["id"], "space:general:board");
    assert_eq!(metadata.1["spaceId"], "general");
    assert_eq!(metadata.1["revision"], 1);
    assert_eq!(metadata.1["updatedBy"]["kind"], "admin");
    assert!(
        metadata.1.get("markdown").is_none(),
        "metadata projection must omit the body: {}",
        metadata.1
    );
    let full = hub
        .get_admin("/v1/documents/space:general:board?metadataOnly=false")
        .await;
    assert_eq!(full.1["markdown"], "Board v1");
    for query in [
        "?metadataOnly=yes",
        "?metadataOnly=true&metadataOnly=false",
        "?metadataOnly=true&other=1",
    ] {
        let bad = hub
            .get_admin(&format!("/v1/documents/space:general:board{query}"))
            .await;
        assert_eq!(bad.0, 400, "{query}: {}", bad.1);
        assert_eq!(bad.1["error"], "InvalidInput", "{query}: {}", bad.1);
    }

    let oversized = put(
        &hub,
        "space:general:board",
        common::ADMIN,
        &put_body(&"a".repeat(protocol::MAX_DOCUMENT_BYTES + 1), 1),
    )
    .await;
    assert_eq!(oversized.0, 400, "{}", oversized.1);
    assert_eq!(oversized.1["error"], "InvalidInput");
    assert_eq!(
        hub.get_admin("/v1/documents/space:general:board").await.1["markdown"],
        "Board v1"
    );

    let cleared = put(&hub, "space:general:board", common::ADMIN, &put_body("", 1)).await;
    assert_eq!(cleared.0, 200, "{}", cleared.1);
    assert_eq!(cleared.1["revision"], 2);
    assert_eq!(cleared.1["markdown"], "");
    let current = hub.get_admin("/v1/documents/space:general:board").await;
    assert_eq!(current.0, 200, "{}", current.1);
    assert_eq!(current.1["revision"], 2);
    assert_eq!(current.1["markdown"], "");
    let history = hub
        .get_admin("/v1/documents/space:general:board/revisions")
        .await;
    assert_eq!(history.0, 200, "{}", history.1);
    assert_eq!(history.1["revisions"].as_array().unwrap().len(), 1);
    assert_eq!(history.1["revisions"][0]["revision"], 1);
    assert_eq!(history.1["revisions"][0]["markdown"], "Board v1");
}

#[tokio::test]
async fn optimistic_lock_conflicts_attach_the_current_revision() {
    let hub = start().await;
    assert_eq!(
        put(&hub, "hub:memory", common::ADMIN, &put_body("v1", 0))
            .await
            .0,
        200
    );

    let stale = put(&hub, "hub:memory", common::ADMIN, &put_body("stale", 0)).await;
    assert_eq!(stale.0, 409, "{}", stale.1);
    assert_eq!(stale.1["error"], "Conflict");
    assert_eq!(stale.1["revision"], 1);
    assert!(stale.1["message"].as_str().unwrap().contains('1'));
    assert_eq!(
        hub.get_admin("/v1/documents/hub:memory").await.1["markdown"],
        "v1"
    );

    let next = put(&hub, "hub:memory", common::ADMIN, &put_body("v2", 1)).await;
    assert_eq!(next.0, 200, "{}", next.1);
    assert_eq!(next.1["revision"], 2);
}

#[tokio::test]
async fn concurrent_space_board_writes_keep_one_winner_and_archive_only_committed_revisions() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops","name":"Operations"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    let board = "space:ops:board";
    let body_a = put_body("# Coordinator A", 0);
    let body_b = put_body("# Coordinator B", 0);
    let (first, second) = tokio::join!(
        put(&hub, board, common::ADMIN, &body_a),
        put(&hub, board, common::ADMIN, &body_b),
    );
    let (winner, conflict, winning_markdown) = if first.0 == 200 {
        (first, second, "# Coordinator A")
    } else {
        (second, first, "# Coordinator B")
    };
    assert_eq!(winner.0, 200, "{}", winner.1);
    assert_eq!(winner.1["markdown"], winning_markdown);
    assert_eq!(winner.1["revision"], 1);
    assert_eq!(conflict.0, 409, "{}", conflict.1);
    assert_eq!(conflict.1["error"], "Conflict");
    assert_eq!(conflict.1["revision"], 1);

    let current = hub.get_admin(&format!("/v1/documents/{board}")).await;
    assert_eq!(current.0, 200, "{}", current.1);
    assert_eq!(current.1["revision"], 1);
    assert_eq!(current.1["markdown"], winning_markdown);
    let history = hub
        .get_admin(&format!("/v1/documents/{board}/revisions"))
        .await;
    assert_eq!(history.0, 200, "{}", history.1);
    assert_eq!(
        history.1["revisions"],
        json!([]),
        "a rejected write must not create a revision"
    );

    let reconciled = put(&hub, board, common::ADMIN, &put_body("# Reconciled", 1)).await;
    assert_eq!(reconciled.0, 200, "{}", reconciled.1);
    assert_eq!(reconciled.1["revision"], 2);
    let history = hub
        .get_admin(&format!("/v1/documents/{board}/revisions"))
        .await;
    assert_eq!(history.0, 200, "{}", history.1);
    let revisions = history.1["revisions"].as_array().unwrap();
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0]["revision"], 1);
    assert_eq!(revisions[0]["markdown"], winning_markdown);
    assert_eq!(revisions[0]["updatedBy"]["kind"], "admin");
    assert!(revisions[0]["savedAtMs"].as_i64().unwrap() > 0);

    let exact = hub
        .get_admin(&format!("/v1/documents/{board}/revisions?revision=1"))
        .await;
    assert_eq!(exact.0, 200, "{}", exact.1);
    assert_eq!(exact.1["revisions"].as_array().unwrap().len(), 1);
    assert_eq!(exact.1["revisions"][0]["markdown"], winning_markdown);
}

#[tokio::test]
async fn revisions_keep_five_prior_snapshots_and_support_exact_lookup() {
    let hub = start().await;
    for expected in 0..8 {
        let body = put_body(&format!("v{}", expected + 1), expected);
        let response = put(&hub, "hub:memory", common::ADMIN, &body).await;
        assert_eq!(response.0, 200, "{}", response.1);
    }

    let list = hub.get_admin("/v1/documents/hub:memory/revisions").await;
    assert_eq!(list.0, 200, "{}", list.1);
    let revisions = list.1["revisions"].as_array().unwrap();
    assert_eq!(revisions.len(), 5);
    let numbers: Vec<u64> = revisions
        .iter()
        .map(|revision| revision["revision"].as_u64().unwrap())
        .collect();
    assert_eq!(numbers, vec![7, 6, 5, 4, 3]);
    assert_eq!(revisions[0]["markdown"], "v7");
    assert_eq!(revisions[0]["updatedBy"]["kind"], "admin");
    assert!(revisions[0]["savedAtMs"].as_i64().unwrap() > 0);

    let exact = hub
        .get_admin("/v1/documents/hub:memory/revisions?revision=4")
        .await;
    assert_eq!(exact.0, 200, "{}", exact.1);
    assert_eq!(exact.1["revisions"].as_array().unwrap().len(), 1);
    assert_eq!(exact.1["revisions"][0]["revision"], 4);
    assert_eq!(exact.1["revisions"][0]["markdown"], "v4");
    for not_retained in [2, 8] {
        let response = hub
            .get_admin(&format!(
                "/v1/documents/hub:memory/revisions?revision={not_retained}"
            ))
            .await;
        assert_eq!(response.0, 404, "{not_retained}: {}", response.1);
        assert_eq!(response.1["error"], "NotFound");
    }
    for query in [
        "revision=0",
        "revision=abc",
        "revision=-1",
        "revision=1&revision=2",
        "extra=1",
    ] {
        let response = hub
            .get_admin(&format!("/v1/documents/hub:memory/revisions?{query}"))
            .await;
        assert_eq!(response.0, 400, "{query}: {}", response.1);
        assert_eq!(response.1["error"], "InvalidInput");
    }
}

#[tokio::test]
async fn revision_history_preserves_each_writers_attribution() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    hub.set_tier(&worker_id, "owner").await;

    assert_eq!(
        put(&hub, "hub:memory", common::ADMIN, &put_body("v1", 0))
            .await
            .0,
        200
    );
    let worker_write = put(&hub, "hub:memory", &credential, &put_body("v2", 1)).await;
    assert_eq!(worker_write.0, 200, "{}", worker_write.1);
    let worker_author = json!({ "kind": "worker", "workerId": worker_id });
    assert_eq!(worker_write.1["updatedBy"], worker_author);
    assert_eq!(
        put(&hub, "hub:memory", common::ADMIN, &put_body("v3", 2))
            .await
            .0,
        200
    );

    let history = hub.get_admin("/v1/documents/hub:memory/revisions").await;
    assert_eq!(history.0, 200, "{}", history.1);
    let revisions = history.1["revisions"].as_array().unwrap();
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[0]["revision"], 2);
    assert_eq!(revisions[0]["markdown"], "v2");
    assert_eq!(revisions[0]["updatedBy"], worker_author);
    assert!(revisions[0]["savedAtMs"].as_i64().unwrap() > 0);
    assert_eq!(revisions[1]["revision"], 1);
    assert_eq!(revisions[1]["markdown"], "v1");
    assert_eq!(revisions[1]["updatedBy"], json!({ "kind": "admin" }));
    assert!(revisions[1]["savedAtMs"].as_i64().unwrap() > 0);

    let exact = hub
        .get_admin("/v1/documents/hub:memory/revisions?revision=2")
        .await;
    assert_eq!(exact.0, 200, "{}", exact.1);
    assert_eq!(exact.1["revisions"].as_array().unwrap().len(), 1);
    assert_eq!(exact.1["revisions"][0], revisions[0]);

    let current = hub
        .get_admin("/v1/documents/hub:memory/revisions?revision=3")
        .await;
    assert_eq!(current.0, 404, "{}", current.1);
    assert_eq!(current.1["error"], "NotFound");
}

#[tokio::test]
async fn deleting_a_space_cascades_documents_and_revisions_and_never_injects_context() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops","name":"Operations"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let kept = hub
        .post_admin("/v1/spaces", None, Some(r#"{"id":"keep","name":"Keep"}"#))
        .await;
    assert_eq!(kept.0, 201, "{}", kept.1);
    assert_eq!(
        put(
            &hub,
            "space:ops:board",
            common::ADMIN,
            &put_body("ops board v1", 0)
        )
        .await
        .0,
        200
    );
    assert_eq!(
        put(
            &hub,
            "space:ops:board",
            common::ADMIN,
            &put_body("ops board v2", 1)
        )
        .await
        .0,
        200
    );
    assert_eq!(
        put(
            &hub,
            "space:ops:memory",
            common::ADMIN,
            &put_body("ops memory", 0)
        )
        .await
        .0,
        200
    );
    for revision in 0..2 {
        let body = put_body(&format!("keep board v{}", revision + 1), revision);
        assert_eq!(
            put(&hub, "space:keep:board", common::ADMIN, &body).await.0,
            200
        );
    }
    let deleted = hub.delete_admin("/v1/spaces/ops").await;
    assert_eq!(deleted.0, 200, "{}", deleted.1);

    for path in [
        "/v1/documents/space:ops:board",
        "/v1/documents/space:ops:board/revisions",
        "/v1/documents/space:ops:memory",
    ] {
        let missing = hub.get_admin(path).await;
        assert_eq!(missing.0, 404, "{path}: {}", missing.1);
        assert_eq!(missing.1["error"], "NotFound");
    }
    let kept_board = hub.get_admin("/v1/documents/space:keep:board").await;
    assert_eq!(kept_board.0, 200, "{}", kept_board.1);
    assert_eq!(kept_board.1["revision"], 2);
    assert_eq!(kept_board.1["markdown"], "keep board v2");
    let kept_history = hub
        .get_admin("/v1/documents/space:keep:board/revisions")
        .await;
    assert_eq!(kept_history.0, 200, "{}", kept_history.1);
    assert_eq!(kept_history.1["revisions"].as_array().unwrap().len(), 1);
    assert_eq!(kept_history.1["revisions"][0]["revision"], 1);
    assert_eq!(kept_history.1["revisions"][0]["markdown"], "keep board v1");

    assert_eq!(
        hub.post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops","name":"Operations again"}"#)
        )
        .await
        .0,
        201
    );
    let board = hub.get_admin("/v1/documents/space:ops:board").await;
    assert_eq!(board.0, 200, "{}", board.1);
    assert_eq!(board.1["revision"], 0);
    assert_eq!(board.1["markdown"], "");
    let history = hub
        .get_admin("/v1/documents/space:ops:board/revisions")
        .await;
    assert_eq!(history.1["revisions"], json!([]));
    let memory = hub.get_admin("/v1/documents/space:ops:memory").await;
    assert_eq!(memory.0, 200, "{}", memory.1);
    assert_eq!(memory.1["revision"], 0);
    assert_eq!(memory.1["markdown"], "");

    // Docs are never captured into claim Context, even for the same Space.
    for (id, marker) in [
        ("hub:memory", "HUB_MEMORY_MARKER"),
        ("space:general:board", "SPACE_BOARD_MARKER"),
        ("space:general:memory", "SPACE_MEMORY_MARKER"),
    ] {
        assert_eq!(
            put(&hub, id, common::ADMIN, &put_body(marker, 0)).await.0,
            200
        );
    }
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("doc-context"),
            Some(r#"{"title":"Doc context","prompt":"goal"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(read_frame(&mut socket).await["kind"], "hub.wakeup");
    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    let context = claimed.1["context"].to_string();
    for marker in [
        "HUB_MEMORY_MARKER",
        "SPACE_BOARD_MARKER",
        "SPACE_MEMORY_MARKER",
    ] {
        assert!(
            !context.contains(marker),
            "{marker} entered Context: {context}"
        );
    }
    assert_eq!(claimed.1["context"]["hubPrompt"], Value::Null);
    assert_eq!(claimed.1["context"]["spacePrompt"], Value::Null);
    assert_eq!(claimed.1["context"]["workerPrompt"], Value::Null);
    assert_eq!(claimed.1["context"]["workerId"], worker_id);
}
