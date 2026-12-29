use super::*;

#[tokio::test]
async fn owner_reads_shared_inbox_and_answers_through_existing_task_append() {
    let hub = start().await;
    let (sender_worker, sender_credential, mut sender_socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let (owner_id, owner_credential) = owner_credentials(&hub).await;

    let created = create_decision(
        &hub,
        &sender_credential,
        &task_id,
        "decision-1",
        json!([
            {"id": "publish", "label": "Publish now"},
            {"id": "wait", "label": "Wait until tomorrow"}
        ]),
    )
    .await;
    let message_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["decision"]["choices"].as_array().unwrap().len(), 2);

    // Owner-tier reads the shared Inbox from another Worker without resolving the decision.
    let page = hub
        .request("GET", "/v1/inbox", Some(&owner_credential), None, None)
        .await;
    assert_eq!(page.0, 200, "{}", page.1);
    assert_eq!(page.1["messages"].as_array().unwrap().len(), 1);
    let detail = hub
        .get_as(&format!("/v1/inbox/{message_id}"), &owner_credential)
        .await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert!(detail.1.get("answer").is_none());
    assert!(detail.1.get("withdrawnAtMs").is_none());

    let summary = hub.get_as("/v1/inbox/summary", &owner_credential).await;
    assert_eq!(summary.0, 200, "{}", summary.1);
    assert_eq!(summary.1["tasks"][0]["taskId"], task_id);
    assert_eq!(summary.1["tasks"][0]["pendingDecisionCount"], 1);
    assert_eq!(summary.1["tasks"][0]["unreadNoticeCount"], 0);

    // Submitting a supported choice forwards one attributed Append to the originating Task.
    let answer_path = format!("/v1/inbox/{message_id}/answer");
    let request = spawn_inbox_request(
        &hub,
        "POST",
        answer_path.clone(),
        owner_credential.clone(),
        Some("answer-1".to_owned()),
        Some(r#"{"choiceId":"publish"}"#.to_owned()),
    );
    let frame = next_control(&mut sender_socket).await;
    assert_eq!(frame["payload"]["taskId"], task_id);
    assert_eq!(frame["payload"]["requestId"], format!("inbox_{message_id}"));
    assert_eq!(frame["payload"]["operation"], "append");
    let appended = frame["payload"]["message"].as_str().unwrap();
    assert!(appended.contains(&message_id), "{appended}");
    assert!(appended.contains(&owner_id), "{appended}");
    assert!(appended.contains("publish"), "{appended}");
    assert!(appended.contains("Publish now"), "{appended}");
    accept_control(&mut sender_socket, &sender_worker, &frame).await;
    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{answered}");
    assert_eq!(answered["answer"]["choiceId"], "publish");
    assert_eq!(answered["answer"]["answeredBy"]["kind"], "worker");
    assert_eq!(answered["answer"]["answeredBy"]["workerId"], owner_id);
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "accepted");
    assert_eq!(
        answered["answer"]["appendResult"]["requestId"],
        format!("inbox_{message_id}")
    );
    assert!(answered["answer"]["appendResult"]["taskId"] == task_id);

    // Replay returns the original committed message and sends no second Append.
    let replay = hub
        .request(
            "POST",
            &answer_path,
            Some(&owner_credential),
            Some("answer-1"),
            Some(r#"{"choiceId":"publish"}"#),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1, answered);
    assert_no_control_frame(&mut sender_socket).await;

    // Conflicting duplicate answers and key reuse with a different body are rejected.
    let conflict = hub
        .request(
            "POST",
            &answer_path,
            Some(&owner_credential),
            Some("answer-2"),
            Some(r#"{"choiceId":"wait"}"#),
        )
        .await;
    assert_eq!(conflict.0, 409, "{}", conflict.1);
    assert_eq!(conflict.1["error"], "InboxAlreadyAnswered");
    let key_reuse = hub
        .request(
            "POST",
            &answer_path,
            Some(&owner_credential),
            Some("answer-1"),
            Some(r#"{"choiceId":"wait"}"#),
        )
        .await;
    assert_eq!(key_reuse.0, 409, "{}", key_reuse.1);
    assert_eq!(key_reuse.1["error"], "IdempotencyConflict");
    assert_no_control_frame(&mut sender_socket).await;

    // Marking the shared read marker never reopens or clears the recorded answer.
    let marked = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{message_id}"),
            Some(ADMIN),
            Some("mark-read"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(marked.0, 200, "{}", marked.1);
    assert!(marked.1["readAtMs"].is_i64());
    assert_eq!(marked.1["answer"]["choiceId"], "publish");
    let summary = hub.get_as("/v1/inbox/summary", &owner_credential).await;
    assert_eq!(summary.0, 200, "{}", summary.1);
    assert!(summary.1["tasks"].as_array().unwrap().is_empty());

    // A second independent open question can be answered with free text by Admin.
    let second = create_decision(&hub, &sender_credential, &task_id, "decision-2", json!([])).await;
    let second_id = second["id"].as_str().unwrap().to_owned();
    let second_path = format!("/v1/inbox/{second_id}/answer");
    let request = spawn_inbox_request(
        &hub,
        "POST",
        second_path,
        ADMIN.to_owned(),
        Some("admin-free-text".to_owned()),
        Some(r#"{"text":"Send it to staging first, then ask me again."}"#.to_owned()),
    );
    let frame = next_control(&mut sender_socket).await;
    assert_eq!(frame["payload"]["requestId"], format!("inbox_{second_id}"));
    let appended = frame["payload"]["message"].as_str().unwrap();
    assert!(appended.contains("Admin"), "{appended}");
    assert!(
        appended.contains("Send it to staging first, then ask me again."),
        "{appended}"
    );
    accept_control(&mut sender_socket, &sender_worker, &frame).await;
    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{answered}");
    assert_eq!(
        answered["answer"]["text"],
        "Send it to staging first, then ask me again."
    );
    assert_eq!(answered["answer"]["answeredBy"]["kind"], "admin");
    assert!(answered["answer"]["answeredBy"].get("workerId").is_none());
}

#[tokio::test]
async fn concurrent_conflicting_answers_send_one_append_and_keep_one_answer() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let created = create_decision(
        &hub,
        &credential,
        &task_id,
        "decision-concurrent",
        json!([
            {"id": "a", "label": "Choice A"},
            {"id": "b", "label": "Choice B"}
        ]),
    )
    .await;
    let message_id = created["id"].as_str().unwrap().to_owned();
    let path = format!("/v1/inbox/{message_id}/answer");
    let first = spawn_inbox_request(
        &hub,
        "POST",
        path.clone(),
        ADMIN.to_owned(),
        Some("answer-a".to_owned()),
        Some(r#"{"choiceId":"a"}"#.to_owned()),
    );
    let second = spawn_inbox_request(
        &hub,
        "POST",
        path.clone(),
        ADMIN.to_owned(),
        Some("answer-b".to_owned()),
        Some(r#"{"choiceId":"b"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    accept_control(&mut socket, &worker_id, &frame).await;
    let one = first.await.unwrap();
    let two = second.await.unwrap();
    let (winner_status, winner) = if one.0 == 200 { &one } else { &two };
    let (loser_status, loser) = if one.0 == 200 { &two } else { &one };
    assert_eq!(*winner_status, 200, "{winner}");
    assert_eq!(*loser_status, 409, "{loser}");
    assert_eq!(loser["error"], "InboxAlreadyAnswered");
    let recorded = winner["answer"]["choiceId"].as_str().unwrap();
    assert!(recorded == "a" || recorded == "b");
    assert_no_control_frame(&mut socket).await;

    // The recorded answer is durable and a retry cannot replace it.
    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["choiceId"], recorded);
}

#[tokio::test]
async fn independent_open_questions_on_one_task_answer_concurrently() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let first = create_decision(&hub, &credential, &task_id, "q1", json!([])).await;
    let second = create_decision(&hub, &credential, &task_id, "q2", json!([])).await;
    let first_id = first["id"].as_str().unwrap().to_owned();
    let second_id = second["id"].as_str().unwrap().to_owned();

    let request_one = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{first_id}/answer"),
        ADMIN.to_owned(),
        Some("q1-answer".to_owned()),
        Some(r#"{"text":"first answer"}"#.to_owned()),
    );
    let request_two = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{second_id}/answer"),
        ADMIN.to_owned(),
        Some("q2-answer".to_owned()),
        Some(r#"{"text":"second answer"}"#.to_owned()),
    );
    let frame_one = next_control(&mut socket).await;
    accept_control(&mut socket, &worker_id, &frame_one).await;
    let frame_two = next_control(&mut socket).await;
    accept_control(&mut socket, &worker_id, &frame_two).await;
    let one = request_one.await.unwrap();
    let two = request_two.await.unwrap();
    assert_eq!(one.0, 200, "{}", one.1);
    assert_eq!(two.0, 200, "{}", two.1);
    assert_eq!(one.1["answer"]["text"], "first answer");
    assert_eq!(two.1["answer"]["text"], "second answer");
    let mut request_ids = vec![
        frame_one["payload"]["requestId"]
            .as_str()
            .unwrap()
            .to_owned(),
        frame_two["payload"]["requestId"]
            .as_str()
            .unwrap()
            .to_owned(),
    ];
    request_ids.sort();
    let mut expected = vec![format!("inbox_{first_id}"), format!("inbox_{second_id}")];
    expected.sort();
    assert_eq!(request_ids, expected);
}

#[tokio::test]
async fn closed_task_answer_surfaces_existing_control_outcome_without_reopening() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let created = create_decision(&hub, &credential, &task_id, "q-closed", json!([])).await;
    let message_id = created["id"].as_str().unwrap().to_owned();
    hub.set_task_status(&task_id, "finished").await;
    let answered = hub
        .request(
            "POST",
            &format!("/v1/inbox/{message_id}/answer"),
            Some(ADMIN),
            Some("closed-answer"),
            Some(r#"{"text":"after finish"}"#),
        )
        .await;
    assert_eq!(answered.0, 200, "{}", answered.1);
    assert_eq!(answered.1["answer"]["appendResult"]["outcome"], "rejected");
    assert_eq!(
        answered.1["answer"]["appendResult"]["reason"],
        "taskNotLive"
    );
    assert_no_control_frame(&mut socket).await;
    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["text"], "after finish");
    let status = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(status.0, 200, "{}", status.1);
    assert_eq!(status.1["task"]["status"], "finished");
}

#[tokio::test]
async fn withdrawal_is_sender_only_and_blocks_late_answers() {
    let hub = start().await;
    let (_worker_id, credential, socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let (owner_id, owner_credential) = owner_credentials(&hub).await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "withdraw-me",
        json!([{"id": "yes", "label": "Yes"}]),
    )
    .await;
    let message_id = decision["id"].as_str().unwrap().to_owned();
    let notice = create_message(
        &hub,
        &credential,
        "notice-withdraw",
        json!({"markdown":"FYI", "taskId": task_id}),
    )
    .await;
    let notice_id = notice["id"].as_str().unwrap().to_owned();
    drop(socket);

    // Owner and Admin can read but cannot withdraw another Worker's request.
    for token in [owner_credential.as_str(), ADMIN] {
        let denied = hub
            .request(
                "PATCH",
                &format!("/v1/inbox/{message_id}"),
                Some(token),
                Some("owner-withdraw"),
                Some(r#"{"withdraw":true}"#),
            )
            .await;
        assert_eq!(denied.0, 403, "{}", denied.1);
        assert_eq!(denied.1["error"], "Forbidden");
    }
    // A notice is not a decision request and cannot be withdrawn.
    let notice_withdraw = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{notice_id}"),
            Some(&credential),
            Some("notice-withdraw-key"),
            Some(r#"{"withdraw":true}"#),
        )
        .await;
    assert_eq!(notice_withdraw.0, 400, "{}", notice_withdraw.1);

    // The original sender can withdraw after disconnect; no live connection is required.
    let withdrawn = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{message_id}"),
            Some(&credential),
            Some("withdraw-1"),
            Some(r#"{"withdraw":true}"#),
        )
        .await;
    assert_eq!(withdrawn.0, 200, "{}", withdrawn.1);
    let stamp = withdrawn.1["withdrawnAtMs"]
        .as_i64()
        .expect("withdrawnAtMs");
    assert!(withdrawn.1.get("answer").is_none());
    let repeated = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{message_id}"),
            Some(&credential),
            Some("withdraw-2"),
            Some(r#"{"withdraw":true}"#),
        )
        .await;
    assert_eq!(repeated.0, 200, "{}", repeated.1);
    assert_eq!(repeated.1["withdrawnAtMs"], stamp);

    // A late answer is rejected and nothing is sent to the Task.
    let late = hub
        .request(
            "POST",
            &format!("/v1/inbox/{message_id}/answer"),
            Some(&owner_credential),
            Some("late-answer"),
            Some(r#"{"choiceId":"yes"}"#),
        )
        .await;
    assert_eq!(late.0, 409, "{}", late.1);
    assert_eq!(late.1["error"], "InboxWithdrawn");
    let detail = hub
        .get_as(&format!("/v1/inbox/{message_id}"), &owner_credential)
        .await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["withdrawnAtMs"], stamp);
    assert!(detail.1.get("answer").is_none());
    let _ = owner_id;
}

#[tokio::test]
async fn invalid_answer_shapes_and_unsupported_choices_are_invalid_input() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "shape-decision",
        json!([{"id": "publish", "label": "Publish now"}]),
    )
    .await;
    let id = decision["id"].as_str().unwrap();
    let path = format!("/v1/inbox/{id}/answer");
    for (key, body) in [
        ("empty", r#"{}"#),
        ("both", r#"{"choiceId":"publish","text":"x"}"#),
        ("unsupported", r#"{"choiceId":"other"}"#),
        ("blank", r#"{"text":"   "}"#),
    ] {
        let (status, response) = hub.post_admin(&path, Some(key), Some(body)).await;
        assert_eq!(status, 400, "{body}: {response}");
        assert_eq!(response["error"], "InvalidInput");
    }
    // Free text is always accepted; the literal word "Other" is just text, never a choice ID.
    let request = spawn_inbox_request(
        &hub,
        "POST",
        path,
        ADMIN.to_owned(),
        Some("other-literally".to_owned()),
        Some(r#"{"text":"Other"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    accept_control(&mut socket, &worker_id, &frame).await;
    let (status, response) = request.await.unwrap();
    assert_eq!(status, 200, "{response}");
    assert_eq!(response["answer"]["text"], "Other");
    assert!(response["answer"].get("choiceId").is_none());
    // Bad request bodies on create reject unknown fields and invalid decision choice shapes.
    for body in [
        r#"{"markdown":"q","taskId":"ABCDEFGHJKMNPQRS","decision":{"choices":[{"id":"id with space","label":"x"}]}}"#,
        r#"{"markdown":"q","taskId":"ABCDEFGHJKMNPQRS","decision":{"choices":[{"id":"a","label":" "}]}}"#,
        r#"{"markdown":"q","taskId":"ABCDEFGHJKMNPQRS","decision":{"choices":[{"id":"a","label":"x"},{"id":"a","label":"y"}]}}"#,
    ] {
        let (status, response) = hub
            .request(
                "POST",
                "/v1/inbox",
                Some(&credential),
                Some("bad-decision"),
                Some(body),
            )
            .await;
        assert_eq!(status, 400, "{body}: {response}");
        assert_eq!(response["error"], "InvalidInput");
    }
}

#[tokio::test]
async fn same_idempotency_key_across_different_messages_rejects_before_second_append() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let first = create_decision(&hub, &credential, &task_id, "shared-key-q1", json!([])).await;
    let second = create_decision(&hub, &credential, &task_id, "shared-key-q2", json!([])).await;
    let first_id = first["id"].as_str().unwrap().to_owned();
    let second_id = second["id"].as_str().unwrap().to_owned();

    let request_one = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{first_id}/answer"),
        ADMIN.to_owned(),
        Some("shared-key".to_owned()),
        Some(r#"{"text":"answer one"}"#.to_owned()),
    );
    let request_two = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{second_id}/answer"),
        ADMIN.to_owned(),
        Some("shared-key".to_owned()),
        Some(r#"{"text":"answer two"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    accept_control(&mut socket, &worker_id, &frame).await;
    let one = request_one.await.unwrap();
    let two = request_two.await.unwrap();
    let (winner, conflict) = if one.0 == 200 {
        (&one, &two)
    } else {
        (&two, &one)
    };
    assert_eq!(winner.0, 200, "{}", winner.1);
    assert_eq!(conflict.0, 409, "{}", conflict.1);
    assert_eq!(conflict.1["error"], "IdempotencyConflict");
    assert_no_control_frame(&mut socket).await;

    let first_detail = hub.get_admin(&format!("/v1/inbox/{first_id}")).await;
    let second_detail = hub.get_admin(&format!("/v1/inbox/{second_id}")).await;
    assert_eq!(first_detail.0, 200, "{}", first_detail.1);
    assert_eq!(second_detail.0, 200, "{}", second_detail.1);
    let answered = [&first_detail.1, &second_detail.1]
        .iter()
        .filter(|message| message.get("answer").is_some())
        .count();
    assert_eq!(
        answered, 1,
        "a same-key conflict across messages must not record or send a second answer"
    );
}

#[tokio::test]
async fn concurrent_same_key_answers_replay_one_append_and_one_committed_answer() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-same-key-race").await;
    let decision = create_decision(&hub, &credential, &task_id, "same-key-race", json!([])).await;
    let message_id = decision["id"].as_str().unwrap().to_owned();
    let path = format!("/v1/inbox/{message_id}/answer");

    let first = spawn_inbox_request(
        &hub,
        "POST",
        path.clone(),
        ADMIN.to_owned(),
        Some("same-key".to_owned()),
        Some(r#"{"text":"go"}"#.to_owned()),
    );
    let second = spawn_inbox_request(
        &hub,
        "POST",
        path,
        ADMIN.to_owned(),
        Some("same-key".to_owned()),
        Some(r#"{"text":"go"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["requestId"], format!("inbox_{message_id}"));
    accept_control(&mut socket, &worker_id, &frame).await;

    let (one_status, one) = first.await.unwrap();
    let (two_status, two) = second.await.unwrap();
    assert_eq!(one_status, 200, "{one}");
    assert_eq!(two_status, 200, "{two}");
    assert_eq!(one, two, "same-key retries replay one committed response");
    assert_eq!(one["answer"]["text"], "go");
    assert_no_control_frame(&mut socket).await;
}
