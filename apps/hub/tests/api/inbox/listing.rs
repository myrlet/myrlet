use super::*;

#[tokio::test]
async fn summary_is_bounded_across_pages_and_routine_notices_never_pending() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "beyond-page-decision",
        json!([{"id": "yes", "label": "Yes"}]),
    )
    .await;
    let decision_id = decision["id"].as_str().unwrap().to_owned();
    tokio::time::sleep(Duration::from_millis(5)).await;
    for index in 0..25 {
        create_message(
            &hub,
            &credential,
            &format!("notice-{index}"),
            json!({"markdown":"routine FYI", "taskId": task_id}),
        )
        .await;
    }
    let page = hub
        .request("GET", "/v1/inbox?limit=20", Some(ADMIN), None, None)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    assert!(
        page.1["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|message| message["id"] != decision_id.as_str()),
        "the decision must be beyond the first ordinary Inbox page"
    );

    let summary = hub
        .request("GET", "/v1/inbox/summary", Some(ADMIN), None, None)
        .await;
    assert_eq!(summary.0, 200, "{}", summary.1);
    assert_eq!(summary.1["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(summary.1["tasks"][0]["taskId"], task_id);
    assert_eq!(summary.1["tasks"][0]["pendingDecisionCount"], 1);
    assert_eq!(summary.1["tasks"][0]["unreadNoticeCount"], 25);
    assert!(summary.1["tasks"][0].get("markdown").is_none());

    // Reading the decision itself leaves it pending; shared Inbox still locates it by ID.
    hub.request(
        "PATCH",
        &format!("/v1/inbox/{decision_id}"),
        Some(ADMIN),
        Some("mark-decision"),
        Some(r#"{"read":true}"#),
    )
    .await;
    let located = hub.get_admin(&format!("/v1/inbox/{decision_id}")).await;
    assert_eq!(located.0, 200, "{}", located.1);
    assert_eq!(located.1["id"], decision_id);
    let summary_after = hub
        .request("GET", "/v1/inbox/summary", Some(ADMIN), None, None)
        .await;
    assert_eq!(summary_after.0, 200, "{}", summary_after.1);
    assert_eq!(summary_after.1["tasks"][0]["pendingDecisionCount"], 1);

    for query in ["?limit=0", "?limit=101", "?cursor=nope", "?bogus=1"] {
        let bad = hub.get_admin(&format!("/v1/inbox/summary{query}")).await;
        assert_eq!(bad.0, 400, "{query}: {}", bad.1);
        assert_eq!(bad.1["error"], "InvalidInput", "{query}: {}", bad.1);
    }
}

#[tokio::test]
async fn owner_inbox_listing_sees_shared_messages() {
    let hub = start().await;
    let (_owner_id, owner_credential, _owner_socket, _owner_connection, owner_task_id) =
        owner_with_claimed_task(&hub).await;
    let (_worker_id, worker_credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;

    create_message(
        &hub,
        &worker_credential,
        "kw",
        json!({ "markdown": "from worker", "taskId": task_id }),
    )
    .await;
    create_message(
        &hub,
        &owner_credential,
        "ko",
        json!({ "markdown": "from owner", "taskId": owner_task_id }),
    )
    .await;

    // Owner-tier reads the shared Inbox, including messages from other Workers.
    let owner_page = hub
        .request("GET", "/v1/inbox", Some(&owner_credential), None, None)
        .await;
    assert_eq!(owner_page.0, 200, "{}", owner_page.1);
    let owner_messages = owner_page.1["messages"].as_array().unwrap();
    assert_eq!(owner_messages.len(), 2, "{}", owner_page.1);
    assert!(owner_messages
        .iter()
        .any(|message| message["markdown"] == "from worker"));
    assert!(owner_messages
        .iter()
        .any(|message| message["markdown"] == "from owner"));

    // Admin sees both Worker-originated messages and Owner messages.
    let admin_page = hub
        .request("GET", "/v1/inbox", Some(ADMIN), None, None)
        .await;
    assert_eq!(admin_page.0, 200, "{}", admin_page.1);
    assert_eq!(admin_page.1["messages"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn replay_returns_the_original_message_without_duplicating_it() {
    let hub = start().await;
    let (_worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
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
        .request("GET", "/v1/inbox", Some(ADMIN), None, None)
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
        create_message(
            &hub,
            &credential,
            &format!("k{index}"),
            json!({ "markdown": markdown, "taskId": task_id }),
        )
        .await;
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
        .get_as(&format!("/v1/inbox?limit=2&cursor={cursor}"), &credential)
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
            .request("GET", &format!("/v1/inbox{query}"), Some(ADMIN), None, None)
            .await;
        assert_eq!(bad.0, 400, "{query}: {}", bad.1);
    }
}

#[tokio::test]
async fn invalidations_reach_both_admin_and_owner_streams() {
    let hub = start().await;
    let (_owner_id, credential, _socket, _connection, task_id) =
        owner_with_claimed_task(&hub).await;
    let mut owner_stream = open_events(&hub, &credential).await;
    let mut admin_stream = open_events(&hub, ADMIN).await;

    create_message(
        &hub,
        &credential,
        "k",
        json!({ "markdown": "ping", "taskId": task_id }),
    )
    .await;

    for stream in [&mut admin_stream, &mut owner_stream] {
        let event = stream
            .next(Duration::from_secs(2))
            .await
            .expect("inbox invalidation")
            .expect("frame");
        assert_eq!(event["kind"], "inbox.changed");
        assert_eq!(event["payload"], json!({}));
    }
}

#[tokio::test]
async fn two_tasks_on_one_worker_list_and_detail_agree_on_both_ids() {
    let hub = start().await;
    let (worker_id, credential, _socket, _connection, first_task, second_task) =
        worker_with_two_claimed_tasks(&hub).await;

    let first = create_message(
        &hub,
        &credential,
        "two-a",
        json!({ "markdown": "from first", "taskId": first_task }),
    )
    .await;
    let second = create_message(
        &hub,
        &credential,
        "two-b",
        json!({ "markdown": "from second", "taskId": second_task }),
    )
    .await;
    assert_eq!(first["senderWorkerId"], worker_id);
    assert_eq!(second["senderWorkerId"], worker_id);
    assert_ne!(first["taskId"], second["taskId"]);

    let page = hub
        .request("GET", "/v1/inbox?limit=20", Some(ADMIN), None, None)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    let messages = page.1["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 2);
    for (created, expected_task) in [(&first, &first_task), (&second, &second_task)] {
        let id = created["id"].as_str().unwrap();
        let listed = messages
            .iter()
            .find(|message| message["id"] == id)
            .expect("message appears in the list");
        assert_eq!(listed["senderWorkerId"], worker_id);
        assert_eq!(listed["taskId"], expected_task.as_str());
        assert_eq!(listed["senderWorkerId"], created["senderWorkerId"]);
        assert_eq!(listed["taskId"], created["taskId"]);
        let detail = hub.get_admin(&format!("/v1/inbox/{id}")).await;
        assert_eq!(detail.0, 200, "{}", detail.1);
        assert_eq!(&detail.1, listed);
    }
}
