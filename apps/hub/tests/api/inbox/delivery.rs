use super::*;

#[tokio::test]
async fn demotion_during_inflight_append_still_commits_accepted_answer() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let (owner_id, owner_credential) = owner_credentials(&hub).await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "demotion-during-append",
        json!([]),
    )
    .await;
    let message_id = decision["id"].as_str().unwrap().to_owned();

    let request = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{message_id}/answer"),
        owner_credential.clone(),
        Some("demotion-answer".to_owned()),
        Some(r#"{"text":"accepted before demotion"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    let demoted = hub
        .patch_admin(
            &format!("/v1/workers/{owner_id}"),
            Some(&json!({"permissionTier": "worker"}).to_string()),
        )
        .await;
    assert_eq!(demoted.0, 200, "{}", demoted.1);
    assert_eq!(demoted.1["permissionTier"], "worker");
    accept_control(&mut socket, &worker_id, &frame).await;

    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{}", answered);
    assert_eq!(answered["answer"]["text"], "accepted before demotion");
    assert_eq!(answered["answer"]["answeredBy"]["kind"], "worker");
    assert_eq!(answered["answer"]["answeredBy"]["workerId"], owner_id);
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "accepted");
    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["text"], "accepted before demotion");
    let denied = hub
        .get_as(&format!("/v1/inbox/{message_id}"), &owner_credential)
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
}

#[tokio::test]
async fn revocation_during_inflight_append_still_commits_accepted_answer() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let (owner_id, owner_credential) = owner_credentials(&hub).await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "revocation-during-append",
        json!([]),
    )
    .await;
    let message_id = decision["id"].as_str().unwrap().to_owned();

    let request = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{message_id}/answer"),
        owner_credential.clone(),
        Some("revocation-answer".to_owned()),
        Some(r#"{"text":"accepted before revocation"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    let revoked = hub
        .request(
            "POST",
            &format!("/v1/workers/{owner_id}/revoke"),
            Some(ADMIN),
            None,
            None,
        )
        .await;
    assert!(revoked.0 == 200 || revoked.0 == 204, "{}", revoked.1);
    accept_control(&mut socket, &worker_id, &frame).await;

    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{}", answered);
    assert_eq!(answered["answer"]["text"], "accepted before revocation");
    assert_eq!(answered["answer"]["answeredBy"]["kind"], "worker");
    assert_eq!(answered["answer"]["answeredBy"]["workerId"], owner_id);
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "accepted");
    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["text"], "accepted before revocation");
    let denied = hub
        .get_as(&format!("/v1/inbox/{message_id}"), &owner_credential)
        .await;
    assert_eq!(denied.0, 401, "{}", denied.1);
}

#[tokio::test]
async fn slow_body_delivery_does_not_cancel_written_append_before_recording() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let decision =
        create_decision(&hub, &credential, &task_id, "slow-body-decision", json!([])).await;
    let message_id = decision["id"].as_str().unwrap().to_owned();

    // Consume most of the 30-second request budget before the body completes, then reply
    // after the old combined deadline would have expired while the Append frame is written.
    // Keep the Worker WSS lease fresh while the slow body is still arriving.
    let request = spawn_slow_body_answer(
        &hub,
        format!("/v1/inbox/{message_id}/answer"),
        ADMIN.to_owned(),
        "slow-body-answer",
        Duration::from_secs(26),
        r#"{"text":"accepted after slow body"}"#.to_owned(),
    );
    for _ in 0..13 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        send_json(
            &mut socket,
            json!({
                "kind": "worker.heartbeat",
                "messageId": format!("msg_hb_{}", rand_suffix()),
                "workerId": worker_id,
                "sentAtMs": 1,
                "payload": {},
            }),
        )
        .await;
    }
    let frame = next_control_within(&mut socket, Duration::from_secs(40)).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    accept_control(&mut socket, &worker_id, &frame).await;

    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{}", answered);
    assert_eq!(answered["answer"]["text"], "accepted after slow body");
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "accepted");
    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["text"], "accepted after slow body");

    // A same-key retry replays the committed answer and never sends another Append.
    let replay = hub
        .post_admin(
            &format!("/v1/inbox/{message_id}/answer"),
            Some("slow-body-answer"),
            Some(r#"{"text":"accepted after slow body"}"#),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_no_control_frame(&mut socket).await;
}

#[tokio::test]
async fn dropped_answer_http_future_still_records_uncertain_outcome_and_replays() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "dropped-future-decision",
        json!([]),
    )
    .await;
    let message_id = decision["id"].as_str().unwrap().to_owned();

    let request = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{message_id}/answer"),
        ADMIN.to_owned(),
        Some("dropped-future-answer".to_owned()),
        Some(r#"{"text":"answer after client cancellation"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "append");
    assert_eq!(frame["payload"]["requestId"], format!("inbox_{message_id}"));

    // The Append frame is written; drop the client HTTP future without replying.
    request.abort();
    let _ = request.await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    // Keep the Worker connection alive while the fixed control reply timeout expires.
    let mut detail = Value::Null;
    for attempt in 0..200 {
        if attempt > 0 && attempt % 30 == 0 {
            send_json(
                &mut socket,
                json!({
                    "kind": "worker.heartbeat",
                    "messageId": format!("msg_hb_{}", rand_suffix()),
                    "workerId": worker_id,
                    "sentAtMs": 1,
                    "payload": {},
                }),
            )
            .await;
        }
        let shown = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
        assert_eq!(shown.0, 200, "{}", shown.1);
        if shown.1.get("answer").is_some() {
            detail = shown.1;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        detail.get("answer").is_some(),
        "the detached answer task persisted its outcome after the HTTP future was dropped"
    );
    assert_eq!(detail["answer"]["text"], "answer after client cancellation");
    assert_eq!(detail["answer"]["appendResult"]["outcome"], "uncertain");
    assert_eq!(detail["answer"]["appendResult"]["reason"], "replyTimeout");

    // Same-key retry replays the committed uncertain outcome and sends no second Append.
    let replay = hub
        .post_admin(
            &format!("/v1/inbox/{message_id}/answer"),
            Some("dropped-future-answer"),
            Some(r#"{"text":"answer after client cancellation"}"#),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1, detail);
    assert_no_control_frame(&mut socket).await;
}

#[tokio::test]
async fn answer_connection_loss_after_written_append_records_uncertain_and_replays() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-task").await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "connection-loss-decision",
        json!([]),
    )
    .await;
    let message_id = decision["id"].as_str().unwrap().to_owned();

    let request = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{message_id}/answer"),
        ADMIN.to_owned(),
        Some("connection-loss-answer".to_owned()),
        Some(r#"{"text":"answer after connection loss"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "append");

    // The Append frame was written; replacing the Worker connection loses that session.
    let (mut newer, _new_connection) = hub.connect(&worker_id, &credential).await;
    let (status, answered) = request.await.unwrap();
    assert_eq!(status, 200, "{}", answered);
    assert_eq!(answered["answer"]["text"], "answer after connection loss");
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "uncertain");
    assert_eq!(
        answered["answer"]["appendResult"]["reason"],
        "connectionChanged"
    );

    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"], answered["answer"]);

    // Same-key retry replays the committed uncertain outcome and never sends another Append
    // on the replacement connection.
    let replay = hub
        .post_admin(
            &format!("/v1/inbox/{message_id}/answer"),
            Some("connection-loss-answer"),
            Some(r#"{"text":"answer after connection loss"}"#),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1, answered);
    assert_no_control_frame(&mut newer).await;
}

#[tokio::test]
async fn in_flight_answer_blocks_withdrawal_and_keeps_one_terminal_state() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-answer-withdraw-race").await;
    let decision = create_decision(
        &hub,
        &credential,
        &task_id,
        "race-decision",
        json!([{"id": "ship", "label": "Ship"}]),
    )
    .await;
    let message_id = decision["id"].as_str().unwrap().to_owned();

    let answer = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{message_id}/answer"),
        ADMIN.to_owned(),
        Some("race-answer".to_owned()),
        Some(r#"{"choiceId":"ship"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "append");
    assert_eq!(frame["payload"]["requestId"], format!("inbox_{message_id}"));

    // The answer holds the per-message gate across the Append relay, so a withdrawal cannot
    // interleave inside the preflight/record boundary; it waits for the committed answer.
    let withdraw = spawn_inbox_request(
        &hub,
        "PATCH",
        format!("/v1/inbox/{message_id}"),
        credential.clone(),
        Some("race-withdraw".to_owned()),
        Some(r#"{"withdraw":true}"#.to_owned()),
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !withdraw.is_finished(),
        "withdrawal must wait for the serialized in-flight answer"
    );

    accept_control(&mut socket, &worker_id, &frame).await;
    let (answer_status, answered) = answer.await.unwrap();
    assert_eq!(answer_status, 200, "{answered}");
    assert_eq!(answered["answer"]["choiceId"], "ship");
    let (withdraw_status, denied) = withdraw.await.unwrap();
    assert_eq!(withdraw_status, 409, "{denied}");
    assert_eq!(denied["error"], "InboxAlreadyAnswered");

    let detail = hub.get_admin(&format!("/v1/inbox/{message_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["answer"]["choiceId"], "ship");
    assert!(detail.1.get("withdrawnAtMs").is_none());

    // Replaying the winning answer still returns the committed message and sends no Append.
    let replay = hub
        .post_admin(
            &format!("/v1/inbox/{message_id}/answer"),
            Some("race-answer"),
            Some(r#"{"choiceId":"ship"}"#),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1, answered);
    assert_no_control_frame(&mut socket).await;
}

#[tokio::test]
async fn inbox_answer_relays_release_command_permits_and_use_the_inbox_relay_pool() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "inbox-relay-permits").await;
    let first = create_decision(
        &hub,
        &credential,
        &task_id,
        "inbox-relay-first-decision",
        json!([]),
    )
    .await;
    let second = create_decision(
        &hub,
        &credential,
        &task_id,
        "inbox-relay-second-decision",
        json!([]),
    )
    .await;
    let first_id = first["id"].as_str().unwrap().to_owned();
    let second_id = second["id"].as_str().unwrap().to_owned();
    let command_capacity = hub.state().command_permits.available_permits();
    let relay_capacity = hub.state().inbox_relay_permits.available_permits();

    let answer = spawn_inbox_request(
        &hub,
        "POST",
        format!("/v1/inbox/{first_id}/answer"),
        ADMIN.to_owned(),
        Some("inbox-relay-answer-first".to_owned()),
        Some(r#"{"text":"first answer"}"#.to_owned()),
    );
    let frame = next_control(&mut socket).await;
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity,
        "a detached Inbox answer relay must release the shared command permit"
    );
    assert_eq!(
        hub.state().inbox_relay_permits.available_permits(),
        relay_capacity - 1
    );

    let held = hub
        .state()
        .inbox_relay_permits
        .clone()
        .try_acquire_many_owned((relay_capacity - 1) as u32)
        .unwrap();
    let saturated = tokio::time::timeout(
        Duration::from_secs(2),
        hub.post_admin(
            &format!("/v1/inbox/{second_id}/answer"),
            Some("inbox-relay-answer-second"),
            Some(r#"{"text":"second answer"}"#),
        ),
    )
    .await
    .expect("a saturated Inbox relay pool must fail immediately");
    assert_eq!(saturated.0, 503, "{}", saturated.1);
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity
    );

    drop(held);
    accept_control(&mut socket, &worker_id, &frame).await;
    let (status, answered) = answer.await.unwrap();
    assert_eq!(status, 200, "{answered}");
    assert_eq!(answered["answer"]["text"], "first answer");
    assert_eq!(
        hub.state().inbox_relay_permits.available_permits(),
        relay_capacity
    );
}
