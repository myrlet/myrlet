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
async fn summary_space_filter_selects_only_that_spaces_tasks() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(&json!({"id": "ops", "name": "Operations"}).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let (worker_id, credential) = hub.pair().await;
    let (mut socket, connection) = hub
        .connect_with_inventory(
            &worker_id,
            &credential,
            json!({
                "slots": 2,
                "capabilities": [],
                "executors": [{"kind": "claude", "models": []}]
            }),
        )
        .await;
    hub.approve(&worker_id).await;
    let grant = hub
        .request(
            "PUT",
            &format!("/v1/spaces/ops/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(&json!({"level": "collaborate"}).to_string()),
        )
        .await;
    assert_eq!(grant.0, 200, "{}", grant.1);

    let mut task_ids = Vec::new();
    for (key, space, slot) in [
        ("summary-general", "general", "slot-1"),
        ("summary-ops", "ops", "slot-2"),
    ] {
        let created = hub
            .post_admin(
                "/v1/tasks",
                Some(key),
                Some(
                    &json!({
                        "title": key,
                        "prompt": "p",
                        "spaceId": space,
                    })
                    .to_string(),
                ),
            )
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
        let task_id = created.1["task"]["id"].as_str().unwrap().to_owned();
        let wakeup = read_frame(&mut socket).await;
        assert_eq!(wakeup["kind"], "hub.wakeup");
        assert_eq!(wakeup["payload"]["taskId"], task_id);
        let claimed = hub
            .post_worker(
                "/v1/worker/claim",
                &credential,
                &connection,
                &json!({"taskId": task_id, "slotId": slot}).to_string(),
            )
            .await;
        assert_eq!(claimed.0, 200, "{}", claimed.1);
        create_message(
            &hub,
            &credential,
            &format!("{key}-message"),
            json!({"markdown": format!("notice for {space}"), "taskId": task_id}),
        )
        .await;
        task_ids.push(task_id);
    }

    let all = hub.get_admin("/v1/inbox/summary").await;
    assert_eq!(all.0, 200, "{}", all.1);
    assert_eq!(all.1["tasks"].as_array().unwrap().len(), 2);
    let ops = hub.get_admin("/v1/inbox/summary?spaceId=ops").await;
    assert_eq!(ops.0, 200, "{}", ops.1);
    assert_eq!(ops.1["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(ops.1["tasks"][0]["taskId"], task_ids[1]);
    let general = hub.get_admin("/v1/inbox/summary?spaceId=general").await;
    assert_eq!(general.0, 200, "{}", general.1);
    assert_eq!(general.1["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(general.1["tasks"][0]["taskId"], task_ids[0]);

    for query in ["?spaceId=bad%20id", "?spaceId=ops&spaceId=general"] {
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

#[tokio::test]
async fn inbox_cursor_walks_mixed_decisions_notices_and_chat_projection() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, first_task, second_task) =
        worker_with_two_claimed_tasks(&hub).await;

    let mut inbox_rows = Vec::new();
    inbox_rows.push(
        create_message(
            &hub,
            &credential,
            "mixed-notice-unread",
            json!({"markdown": "unread notice", "taskId": first_task}),
        )
        .await,
    );
    let pending = create_decision(
        &hub,
        &credential,
        &first_task,
        "mixed-decision-pending",
        json!([{"id": "ship", "label": "Ship"}]),
    )
    .await;
    inbox_rows.push(pending.clone());
    let answered = create_decision(
        &hub,
        &credential,
        &first_task,
        "mixed-decision-answered",
        json!([{"id": "yes", "label": "Yes"}]),
    )
    .await;
    inbox_rows.push(answered.clone());
    let withdrawn = create_decision(
        &hub,
        &credential,
        &first_task,
        "mixed-decision-withdrawn",
        json!([]),
    )
    .await;
    inbox_rows.push(withdrawn.clone());
    let read_notice = create_message(
        &hub,
        &credential,
        "mixed-notice-read",
        json!({"markdown": "read notice", "taskId": first_task}),
    )
    .await;
    inbox_rows.push(read_notice.clone());

    // Chat rows: a passive message stays out; an @owner notice and a decision enter the Inbox.
    let (status, passive) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("mixed-chat-passive"),
            Some(&json!({"markdown": "routine chat", "fromTaskId": first_task}).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{passive}");
    assert_eq!(passive["inInbox"], false);
    let (status, chat_notice) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("mixed-chat-owner"),
            Some(
                &json!({"markdown": "operator attention @owner", "fromTaskId": first_task})
                    .to_string(),
            ),
        )
        .await;
    assert_eq!(status, 201, "{chat_notice}");
    assert_eq!(chat_notice["inInbox"], true);
    inbox_rows.push(chat_notice.clone());
    let (status, chat_decision) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&credential),
            Some("mixed-chat-decision"),
            Some(
                &json!({
                    "markdown": "chat decision @owner",
                    "fromTaskId": first_task,
                    "decision": {"choices": [{"id": "go", "label": "Go"}]},
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(status, 201, "{chat_decision}");
    assert_eq!(chat_decision["inInbox"], true);
    inbox_rows.push(chat_decision.clone());

    inbox_rows.push(
        create_decision(
            &hub,
            &credential,
            &second_task,
            "mixed-second-pending",
            json!([]),
        )
        .await,
    );
    inbox_rows.push(
        create_message(
            &hub,
            &credential,
            "mixed-second-notice",
            json!({"markdown": "second task notice", "taskId": second_task}),
        )
        .await,
    );

    // State transitions: answer one decision, withdraw another, mark one notice read.
    let answered_id = answered["id"].as_str().unwrap().to_owned();
    let answer_request = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{answered_id}/answer"),
        ADMIN.to_owned(),
        Some("mixed-answer".to_owned()),
        Some(r#"{"choiceId":"yes"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["taskId"], first_task);
    accept_control(&mut socket, &worker_id, &frame).await;
    let (answer_status, answered_body) = answer_request.await.unwrap();
    assert_eq!(answer_status, 200, "{answered_body}");
    assert_eq!(answered_body["answer"]["choiceId"], "yes");

    let withdrawn_id = withdrawn["id"].as_str().unwrap().to_owned();
    let (status, withdrawn_body) = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{withdrawn_id}"),
            Some(&credential),
            Some("mixed-withdraw"),
            Some(r#"{"withdraw":true}"#),
        )
        .await;
    assert_eq!(status, 200, "{withdrawn_body}");
    assert!(withdrawn_body["withdrawnAtMs"].is_i64());

    let read_id = read_notice["id"].as_str().unwrap().to_owned();
    let (status, marked) = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{read_id}"),
            Some(ADMIN),
            Some("mixed-mark"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(status, 200, "{marked}");
    assert!(marked["readAtMs"].is_i64());

    // Walk the mixed list two at a time; every page is full until the final tail.
    let mut expected: Vec<(i64, String)> = inbox_rows
        .iter()
        .map(|row| {
            (
                row["createdAtMs"].as_i64().expect("createdAtMs"),
                row["id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    expected.sort_by(|left, right| right.cmp(left));
    let mut collected = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            Some(raw) => format!("/v1/inbox?limit=2&cursor={raw}"),
            None => "/v1/inbox?limit=2".to_owned(),
        };
        let (status, page) = hub.get_as(&path, ADMIN).await;
        assert_eq!(status, 200, "{page}");
        let messages = page["messages"].as_array().unwrap();
        assert!(messages.len() <= 2);
        if page["nextCursor"].is_null() {
            assert!(!messages.is_empty(), "the final page must carry the tail");
        } else {
            assert_eq!(messages.len(), 2, "non-final pages must be full");
        }
        collected.extend(messages.iter().cloned());
        match page["nextCursor"].as_str() {
            Some(next) => cursor = Some(next.to_owned()),
            None => break,
        }
    }
    let actual: Vec<(i64, String)> = collected
        .iter()
        .map(|message| {
            (
                message["createdAtMs"].as_i64().unwrap(),
                message["id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(actual, expected);
    assert_eq!(collected.len(), 9);
    assert!(collected
        .iter()
        .all(|message| message["id"] != passive["id"]));

    let by_id = |id: &str| {
        collected
            .iter()
            .find(|message| message["id"] == id)
            .expect("message in paginated list")
    };
    let pending_row = by_id(pending["id"].as_str().unwrap());
    assert_eq!(pending_row["decision"]["choices"][0]["id"], "ship");
    assert!(pending_row.get("answer").is_none());
    assert!(pending_row.get("withdrawnAtMs").is_none());
    let answered_row = by_id(&answered_id);
    assert_eq!(answered_row["answer"]["choiceId"], "yes");
    assert_eq!(answered_row["answer"]["answeredBy"]["kind"], "admin");
    let withdrawn_row = by_id(&withdrawn_id);
    assert!(withdrawn_row.get("answer").is_none());
    assert!(withdrawn_row["withdrawnAtMs"].is_i64());
    assert!(by_id(&read_id)["readAtMs"].is_i64());
    let chat_notice_row = by_id(chat_notice["id"].as_str().unwrap());
    assert_eq!(chat_notice_row["taskId"], first_task);
    assert!(chat_notice_row.get("decision").is_none());
    let chat_decision_row = by_id(chat_decision["id"].as_str().unwrap());
    assert_eq!(chat_decision_row["decision"]["choices"][0]["id"], "go");
    assert!(chat_decision_row.get("answer").is_none());

    // Summary counts exclude answered/withdrawn/read rows and page across both Tasks.
    let mut summaries = Vec::new();
    cursor = None;
    loop {
        let path = match &cursor {
            Some(raw) => format!("/v1/inbox/summary?limit=1&cursor={raw}"),
            None => "/v1/inbox/summary?limit=1".to_owned(),
        };
        let (status, page) = hub.get_as(&path, ADMIN).await;
        assert_eq!(status, 200, "{page}");
        let tasks = page["tasks"].as_array().unwrap();
        assert!(tasks.len() <= 1);
        summaries.extend(tasks.iter().cloned());
        match page["nextCursor"].as_str() {
            Some(next) => cursor = Some(next.to_owned()),
            None => break,
        }
    }
    let mut expected_tasks = vec![first_task.clone(), second_task.clone()];
    expected_tasks.sort();
    let actual_tasks: Vec<String> = summaries
        .iter()
        .map(|entry| entry["taskId"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(actual_tasks, expected_tasks);
    let first_summary = summaries
        .iter()
        .find(|entry| entry["taskId"] == first_task.as_str())
        .unwrap();
    assert_eq!(first_summary["pendingDecisionCount"], 2);
    assert_eq!(first_summary["unreadNoticeCount"], 2);
    let second_summary = summaries
        .iter()
        .find(|entry| entry["taskId"] == second_task.as_str())
        .unwrap();
    assert_eq!(second_summary["pendingDecisionCount"], 1);
    assert_eq!(second_summary["unreadNoticeCount"], 1);
}
