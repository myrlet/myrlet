//! Shared operator Inbox routes: sender authority, Admin-only reads/marker, replay,
//! validation, and Admin-only invalidations.

use crate::common::{self, *};

/// A worker-tier caller and the Task it claimed.
async fn worker_with_claimed_task(hub: &Hub) -> (String, String, Socket, String, String) {
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "inbox-task")
        .await;
    (worker_id, credential, socket, connection, task_id)
}

/// An Owner-tier caller and the Task it claimed.
async fn owner_with_claimed_task(hub: &Hub) -> (String, String, Socket, String, String) {
    let (worker_id, credential) = hub.pair().await;
    hub.set_tier(&worker_id, "owner").await;
    let (mut socket, connection) = hub.connect(&worker_id, &credential).await;
    hub.approve(&worker_id).await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "owner-inbox-task")
        .await;
    (worker_id, credential, socket, connection, task_id)
}

/// One Worker with two Slots and two Tasks it claimed, one per Slot.
async fn worker_with_two_claimed_tasks(
    hub: &Hub,
) -> (String, String, Socket, String, String, String) {
    let (worker_id, credential) = hub.pair().await;
    let inventory = json!({
        "slots": 2,
        "capabilities": ["shell"],
        "executors": [{"kind": "claude", "models": []}],
    });
    let (mut socket, connection) = hub
        .connect_with_inventory(&worker_id, &credential, inventory)
        .await;
    hub.approve(&worker_id).await;
    let first = hub
        .claim_one(&mut socket, &credential, &connection, "two-task-a")
        .await;
    let definition = json!({"title": "Second", "prompt": "p"}).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("two-task-b"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let second = created.1["task"]["id"].as_str().unwrap().to_owned();
    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    assert_eq!(wakeup["payload"]["taskId"], second);
    let claim = json!({"taskId": second, "slotId": "slot-2"}).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    (worker_id, credential, socket, connection, first, second)
}

#[tokio::test]
async fn authentication_runs_before_any_body_is_parsed() {
    let hub = start().await;
    let malformed = hub
        .request("POST", "/v1/inbox", None, Some("k"), Some("{"))
        .await;
    assert_eq!(malformed.0, 401, "{}", malformed.1);
    assert_eq!(malformed.1["error"], "Unauthorized");

    let unknown_query = hub
        .request(
            "GET",
            "/v1/inbox?bogus=1",
            Some("not-a-credential"),
            None,
            None,
        )
        .await;
    assert_eq!(unknown_query.0, 401);
}

#[tokio::test]
async fn worker_sender_needs_its_own_claimed_task_and_reads_only_its_own() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;

    let created = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k1"),
            Some(&json!({ "markdown": "hello", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["markdown"], "hello");
    assert_eq!(created.1["taskId"], task_id);
    assert_eq!(created.1["senderWorkerId"], _worker_id);
    assert!(created.1["readAtMs"].is_null());
    let message_id = created.1["id"].as_str().unwrap().to_owned();
    assert!(message_id.starts_with("msg_"), "{message_id}");

    // Without a Task reference a worker-tier sender is refused.
    let unreferenced = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k2"),
            Some(r#"{"markdown":"no task"}"#),
        )
        .await;
    assert_eq!(unreferenced.0, 400, "{}", unreferenced.1);

    // The caller cannot supply or override the authenticated Worker identity.
    let forged = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("forged"),
            Some(
                &json!({
                    "markdown": "forged",
                    "taskId": task_id,
                    "senderWorkerId": "0000000000000000",
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(forged.0, 400, "{}", forged.1);

    // A Task it did not claim is concealed, not revealed.
    let unclaimed = queued_task(&hub, "other-task", "Other").await;
    let foreign = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k3"),
            Some(&json!({ "markdown": "x", "taskId": unclaimed }).to_string()),
        )
        .await;
    assert_eq!(foreign.0, 404, "{}", foreign.1);
    assert_eq!(foreign.1["error"], "NotFound");

    // Another Worker sees the message as missing.
    let (_other_id, other_credential) = hub.pair().await;
    let hidden = hub
        .request(
            "GET",
            &format!("/v1/inbox/{}", created.1["id"].as_str().unwrap()),
            Some(&other_credential),
            None,
            None,
        )
        .await;
    assert_eq!(hidden.0, 404, "{}", hidden.1);

    // Admin reads everything; reads never mark the message.
    let admin_read = hub
        .get_admin(&format!("/v1/inbox/{}", created.1["id"].as_str().unwrap()))
        .await;
    assert_eq!(admin_read.0, 200, "{}", admin_read.1);
    assert!(admin_read.1["readAtMs"].is_null());
}

#[tokio::test]
async fn owner_inbox_listing_and_wait_visibility_stay_sender_scoped() {
    let hub = start().await;
    let (_owner_id, owner_credential, _owner_socket, _owner_connection, owner_task_id) =
        owner_with_claimed_task(&hub).await;
    let (_worker_id, worker_credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;

    let worker_message = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&worker_credential),
            Some("kw"),
            Some(&json!({ "markdown": "from worker", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(worker_message.0, 201, "{}", worker_message.1);
    let owner_message = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&owner_credential),
            Some("ko"),
            Some(&json!({ "markdown": "from owner", "taskId": owner_task_id }).to_string()),
        )
        .await;
    assert_eq!(owner_message.0, 201, "{}", owner_message.1);

    // Owner-tier reads remain sender-scoped, so only a self-sent message can wake it.
    let owner_page = hub
        .request("GET", "/v1/inbox", Some(&owner_credential), None, None)
        .await;
    assert_eq!(owner_page.0, 200, "{}", owner_page.1);
    let owner_messages = owner_page.1["messages"].as_array().unwrap();
    assert_eq!(owner_messages.len(), 1, "{}", owner_page.1);
    assert_eq!(owner_messages[0]["markdown"], "from owner");

    // Admin sees both Worker-originated messages and Owner messages.
    let admin_page = hub
        .request("GET", "/v1/inbox", Some(common::ADMIN), None, None)
        .await;
    assert_eq!(admin_page.0, 200, "{}", admin_page.1);
    assert_eq!(admin_page.1["messages"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn only_admin_marks_and_only_the_sender_edits() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let created = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("c1"),
            Some(&json!({ "markdown": "note", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let id = created.1["id"].as_str().unwrap().to_owned();

    let worker_mark = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{id}"),
            Some(&credential),
            Some("m1"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(worker_mark.0, 403, "{}", worker_mark.1);
    assert_eq!(worker_mark.1["error"], "Forbidden");

    let admin_write = hub
        .post_admin(
            "/v1/inbox",
            Some("admin-send"),
            Some(&json!({ "markdown": "admin cannot send", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(admin_write.0, 403, "{}", admin_write.1);

    let admin_mark = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{id}"),
            Some(common::ADMIN),
            Some("mark"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(admin_mark.0, 200, "{}", admin_mark.1);
    assert!(admin_mark.1["readAtMs"].is_i64(), "{}", admin_mark.1);

    // Inbox content is immutable after creation: replace and append are rejected.
    for body in [r#"{"markdown":"note v2"}"#, r#"{"append":"more"}"#] {
        let edited = hub
            .request(
                "PATCH",
                &format!("/v1/inbox/{id}"),
                Some(&credential),
                Some("edit"),
                Some(body),
            )
            .await;
        assert_eq!(edited.0, 400, "{body}: {}", edited.1);
    }
    let unchanged = hub.get_admin(&format!("/v1/inbox/{id}")).await;
    assert_eq!(unchanged.1["markdown"], "note");
    assert!(unchanged.1["readAtMs"].is_i64());
    assert!(unchanged.1.get("updatedAtMs").is_none());

    // Exactly one member is required and unknown fields are rejected.
    let both = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{id}"),
            Some(&credential),
            Some("bad"),
            Some(r#"{"read":false,"markdown":"a"}"#),
        )
        .await;
    assert_eq!(both.0, 400, "{}", both.1);
    let unknown = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{id}"),
            Some(&credential),
            Some("bad2"),
            Some(r#"{"sender":"x"}"#),
        )
        .await;
    assert_eq!(unknown.0, 400, "{}", unknown.1);
}

#[tokio::test]
async fn replay_returns_the_original_message_without_duplicating_it() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let body = json!({ "markdown": "once", "taskId": task_id }).to_string();
    let first = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("same"),
            Some(&body),
        )
        .await;
    assert_eq!(first.0, 201, "{}", first.1);
    let second = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("same"),
            Some(&body),
        )
        .await;
    assert_eq!(second.0, 201, "{}", second.1);
    assert_eq!(first.1["id"], second.1["id"]);
    assert_eq!(first.1["senderWorkerId"], second.1["senderWorkerId"]);
    assert_eq!(first.1["taskId"], second.1["taskId"]);
    assert_eq!(first.1["markdown"], second.1["markdown"]);

    let list = hub
        .request("GET", "/v1/inbox", Some(common::ADMIN), None, None)
        .await;
    assert_eq!(list.0, 200, "{}", list.1);
    assert_eq!(list.1["messages"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn listing_is_bounded_newest_first_and_rejects_bad_queries() {
    let hub = start().await;
    let (_owner_id, credential, _socket, _connection, task_id) =
        owner_with_claimed_task(&hub).await;
    for (index, markdown) in ["one", "two", "three"].iter().enumerate() {
        let created = hub
            .request(
                "POST",
                "/v1/inbox",
                Some(&credential),
                Some(&format!("k{index}")),
                Some(&json!({ "markdown": markdown, "taskId": task_id }).to_string()),
            )
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
    }

    let page = hub
        .request("GET", "/v1/inbox?limit=2", Some(&credential), None, None)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    let messages = page.1["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    // Submissions can share the same clock tick. The opaque ID breaks ties.
    let key = |message: &Value| {
        (
            message["createdAtMs"].as_i64().unwrap(),
            message["id"].as_str().unwrap().to_owned(),
        )
    };
    assert!(key(&messages[0]) > key(&messages[1]));
    let cursor = page.1["nextCursor"].as_str().unwrap().to_owned();
    let second = hub
        .request(
            "GET",
            &format!("/v1/inbox?limit=2&cursor={cursor}"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(second.0, 200, "{}", second.1);
    assert_eq!(second.1["messages"].as_array().unwrap().len(), 1);
    assert!(second.1["nextCursor"].is_null());
    assert!(key(&messages[1]) > key(&second.1["messages"][0]));

    for query in [
        "?limit=0",
        "?limit=51",
        "?cursor=nope",
        "?bogus=1",
        "?limit=1&limit=2",
    ] {
        let bad = hub
            .request(
                "GET",
                &format!("/v1/inbox{query}"),
                Some(common::ADMIN),
                None,
                None,
            )
            .await;
        assert_eq!(bad.0, 400, "{query}: {}", bad.1);
    }
}

#[tokio::test]
async fn invalidations_reach_admin_streams_only() {
    let hub = start().await;
    let (_owner_id, credential, _socket, _connection, task_id) =
        owner_with_claimed_task(&hub).await;
    let mut owner_stream = open_events(&hub, &credential).await;
    let mut admin_stream = open_events(&hub, common::ADMIN).await;

    let created = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k"),
            Some(&json!({ "markdown": "ping", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    // Admin sees the empty-payload invalidation after commit.
    let event = admin_stream
        .next(Duration::from_secs(2))
        .await
        .expect("admin invalidation")
        .expect("frame");
    assert_eq!(event["kind"], "inbox.changed");
    assert_eq!(event["payload"], json!({}));

    // The Owner stream never receives Inbox content signals.
    let owner_next = owner_stream.next(Duration::from_secs(1)).await;
    assert!(
        matches!(owner_next, Err(SseOutcome::TimedOut)),
        "owner stream leaked an inbox invalidation: {owner_next:?}"
    );
}

#[tokio::test]
async fn owner_senders_must_claim_the_task_too() {
    let hub = start().await;
    let (owner_id, credential) = hub.pair().await;
    hub.set_tier(&owner_id, "owner").await;
    let (mut socket, connection) = hub.connect(&owner_id, &credential).await;
    hub.approve(&owner_id).await;

    let readable = queued_task(&hub, "owner-readable", "Readable").await;
    let unrelated = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("owner-unrelated"),
            Some(&json!({ "markdown": "standalone", "taskId": readable }).to_string()),
        )
        .await;
    assert_eq!(unrelated.0, 404, "{}", unrelated.1);
    assert_eq!(unrelated.1["error"], "NotFound");

    let missing = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("owner-missing"),
            Some(r#"{"markdown":"no task"}"#),
        )
        .await;
    assert_eq!(missing.0, 400, "{}", missing.1);

    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    assert_eq!(wakeup["payload"]["taskId"], readable);
    let claim = json!({"taskId": readable, "slotId": "slot-1"}).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);

    let created = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("owner-claimed"),
            Some(&json!({ "markdown": "claimed", "taskId": readable }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["senderWorkerId"], owner_id);
    assert_eq!(created.1["taskId"], readable);
}

#[tokio::test]
async fn two_tasks_on_one_worker_list_and_detail_agree_on_both_ids() {
    let hub = start().await;
    let (worker_id, credential, _socket, _connection, first_task, second_task) =
        worker_with_two_claimed_tasks(&hub).await;

    let first = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("two-a"),
            Some(&json!({ "markdown": "from first", "taskId": first_task }).to_string()),
        )
        .await;
    assert_eq!(first.0, 201, "{}", first.1);
    let second = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("two-b"),
            Some(&json!({ "markdown": "from second", "taskId": second_task }).to_string()),
        )
        .await;
    assert_eq!(second.0, 201, "{}", second.1);
    assert_eq!(first.1["senderWorkerId"], worker_id);
    assert_eq!(second.1["senderWorkerId"], worker_id);
    assert_ne!(first.1["taskId"], second.1["taskId"]);

    let page = hub
        .request("GET", "/v1/inbox?limit=20", Some(common::ADMIN), None, None)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    let messages = page.1["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    for (created, expected_task) in [(&first, &first_task), (&second, &second_task)] {
        let id = created.1["id"].as_str().unwrap();
        let listed = messages
            .iter()
            .find(|message| message["id"] == id)
            .expect("message appears in the list");
        assert_eq!(listed["senderWorkerId"], worker_id);
        assert_eq!(listed["taskId"], expected_task.as_str());
        assert_eq!(listed["senderWorkerId"], created.1["senderWorkerId"]);
        assert_eq!(listed["taskId"], created.1["taskId"]);
        let detail = hub.get_admin(&format!("/v1/inbox/{id}")).await;
        assert_eq!(detail.0, 200, "{}", detail.1);
        assert_eq!(&detail.1, listed);
    }
}

#[tokio::test]
async fn malformed_message_ids_and_blank_content_are_invalid_input() {
    let hub = start().await;
    assert_eq!(hub.get_admin("/v1/inbox/not-an-id").await.0, 400);
    let blank = hub
        .post_admin("/v1/inbox", Some("k"), Some(r#"{"markdown":"  "}"#))
        .await;
    assert_eq!(blank.0, 400, "{}", blank.1);

    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub).await;
    let blank = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&credential),
            Some("k"),
            Some(&json!({ "markdown": "  ", "taskId": task_id }).to_string()),
        )
        .await;
    assert_eq!(blank.0, 400, "{}", blank.1);
    assert_eq!(blank.1["error"], "InvalidInput");
}
