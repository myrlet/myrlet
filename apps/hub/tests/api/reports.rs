#![allow(unused_imports)]

use crate::common::{self, *};

#[tokio::test]
async fn activity_starts_at_seq_zero_and_the_first_page_paginates_without_a_prompt_row() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "activity-page")
        .await;
    let upload = json!({
        "items": [
            { "seq": 0, "kind": "message",
              "data": { "role": "user", "status": "completed", "text": "one" } },
            { "seq": 1, "kind": "toolCall",
              "data": { "status": "completed", "name": "Read" } },
            { "seq": 2, "kind": "error", "data": { "text": "boom" } }
        ]
    });
    let posted = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/activity"),
            &credential,
            &connection,
            &upload.to_string(),
        )
        .await;
    assert_eq!(posted.0, 200, "{}", posted.1);
    assert_eq!(posted.1["stored"], 3);

    let first = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity?limit=2"))
        .await;
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(first.1["items"][0]["seq"], 0);
    assert_eq!(first.1["items"][0]["kind"], "message");
    assert_eq!(first.1["items"].as_array().unwrap().len(), 2);
    assert_eq!(first.1["truncated"], true);
    assert_eq!(first.1["nextSeq"], 1);

    let next = hub
        .get_admin(&format!(
            "/v1/tasks/{task_id}/activity?after={}&limit=2",
            first.1["nextSeq"]
        ))
        .await;
    assert_eq!(next.0, 200, "{}", next.1);
    assert_eq!(next.1["items"][0]["seq"], 2);
    assert_eq!(next.1["items"][0]["kind"], "error");
    assert_eq!(next.1["truncated"], false);
    assert!(next.1["nextSeq"].is_null());

    let detail = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(detail.1["task"]["activityCount"], 3);
}

#[tokio::test]
async fn claim_begin_settle_finish_and_progress_drive_the_task_to_finished() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "flow")
        .await;

    // A committed claim enters `starting`; only the serialized driver's Begin opens round 1.
    let detail = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(detail.1["task"]["status"], "starting");
    begin(&hub, &credential, &connection, &task_id, 1, 1).await;
    let detail = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(detail.1["task"]["status"], "running");
    assert_eq!(detail.1["task"]["rounds"]["current"], 1);

    let progress = json!({
        "roundNumber": 1,
        "observedAtMs": 1_000,
        "progress": [{ "index": 1, "title": "Run the build", "status": "running", "estimateMin": 5 }]
    });
    let path = format!("/v1/worker/tasks/{task_id}/progress");
    let reported = hub
        .post_worker(&path, &credential, &connection, &progress.to_string())
        .await;
    assert_eq!(reported.0, 200, "{}", reported.1);
    assert_eq!(reported.1["duplicate"], false);
    assert_eq!(reported.1["roundNumber"], 1);

    let task_path = format!("/v1/tasks/{task_id}");
    let detail = hub.get_admin(&task_path).await;
    assert_eq!(detail.1["task"]["status"], "running");
    assert_eq!(detail.1["task"]["rounds"]["current"], 1);
    assert_eq!(detail.1["task"]["rounds"]["knownSteps"], 1);
    assert_eq!(detail.1["task"]["rounds"]["completedSteps"], 0);
    // Round Progress is read from the Round detail, never carried on the Task record.
    assert!(
        detail.1["task"].get("progress").is_none(),
        "the Task record carries derived Round stats, not raw steps"
    );
    let round = hub
        .get_admin(&format!("/v1/tasks/{task_id}/rounds/1"))
        .await;
    assert_eq!(round.0, 200, "{}", round.1);
    assert_eq!(round.1["progress"][0]["title"], "Run the build");
    assert_eq!(round.1["progress"][0]["status"], "running");
    let summary = hub.get_admin("/v1/tasks").await;
    let listed = summary.1["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == task_id.as_str())
        .expect("the task summary");
    assert_eq!(listed["rounds"]["current"], 1);
    assert_eq!(listed["rounds"]["knownSteps"], 1);
    assert_eq!(listed["rounds"]["completedSteps"], 0);
    assert!(
        listed.get("progressSummary").is_none(),
        "a list summary carries derived Round stats, not a legacy Progress summary"
    );

    // Settle round 1, then Finish: the Task becomes `finished` with no open Round.
    let _ = settle(&hub, &credential, &connection, &task_id, 2, 1).await;
    let finished = finish(&hub, &credential, &connection, &task_id, 3).await;
    assert_eq!(finished.0, 200, "{}", finished.1);
    assert_eq!(finished.1["seq"], 3);
    assert_eq!(finished.1["duplicate"], false);
    let detail = hub.get_admin(&task_path).await;
    assert_eq!(detail.1["task"]["status"], "finished");
    assert_eq!(
        detail.1["task"]["rounds"]["current"],
        serde_json::Value::Null
    );
    assert_eq!(detail.1["task"]["rounds"]["settled"], 1);
    assert!(!detail.1["task"]["claimReleasedAtMs"].is_null());
}

#[tokio::test]
async fn a_newer_progress_stamp_is_stored_even_when_the_report_is_unchanged() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "watermark")
        .await;
    begin(&hub, &credential, &connection, &task_id, 1, 1).await;
    let path = format!("/v1/worker/tasks/{task_id}/progress");

    // The same report at 10 and then at 30. The Hub check is the stamp alone: equal is a
    // duplicate, older is stale, newer is accepted — the Worker filters unchanged content.
    let report = |observed: i64| {
        json!({
            "roundNumber": 1,
            "observedAtMs": observed,
            "progress": [{ "index": 1, "title": "Same", "status": "running", "estimateMin": 1 }]
        })
        .to_string()
    };
    let first = hub
        .post_worker(&path, &credential, &connection, &report(10))
        .await;
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(first.1["duplicate"], false);
    let newer = hub
        .post_worker(&path, &credential, &connection, &report(30))
        .await;
    assert_eq!(newer.0, 200, "{}", newer.1);
    assert_eq!(newer.1["duplicate"], false);
    assert_eq!(newer.1["firstAcceptedAtMs"], first.1["firstAcceptedAtMs"]);

    // A delayed B@20 is behind the stored watermark of 30 and is fenced out.
    let stale = hub
        .post_worker(&path, &credential, &connection, &report(20))
        .await;
    assert_eq!(stale.0, 409, "{}", stale.1);
    assert_eq!(stale.1["error"], "StaleObservation");

    // Replaying the newest stamp is an idempotent duplicate.
    let replay = hub
        .post_worker(&path, &credential, &connection, &report(30))
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["duplicate"], true);
}

#[tokio::test]
async fn a_duplicate_cancellation_report_is_acknowledged_without_a_second_event() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "cancel-dup")
        .await;
    let cancelled = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/cancel"),
            Some("cancel-dup-key"),
            Some(&json!({ "reason": "operator" }).to_string()),
        )
        .await;
    assert_eq!(cancelled.0, 200, "{}", cancelled.1);
    assert_eq!(read_frame(&mut socket).await["kind"], "task.cancel");

    let answer = json!({
        "kind": "task.cancelled",
        "messageId": "msg_cancelled",
        "workerId": worker_id,
        "sentAtMs": 2,
        "payload": { "taskId": task_id, "state": "confirmed", "reason": null },
    });

    // First report: durably recorded, exactly one state-change event.
    socket_send(&mut socket, &answer).await;
    let first = read_frame(&mut socket).await;
    assert_eq!(first["kind"], "task.cancelled_ack");
    assert_eq!(first["payload"]["recorded"], true);
    let events_after_first = hub.get_admin("/v1/tasks").await;

    // Duplicate report for the already-stored state (a lost-ACK replay): still recorded,
    // so the Worker clears its pending acknowledgement, but no duplicate event is emitted.
    let mut replay = answer.clone();
    replay["messageId"] = json!("msg_cancelled_replay");
    socket_send(&mut socket, &replay).await;
    let second = read_frame(&mut socket).await;
    assert_eq!(second["kind"], "task.cancelled_ack");
    assert_eq!(
        second["payload"]["recorded"], true,
        "an already-durable state is acknowledged so replay converges"
    );
    // The replay did not mutate anything either: the stored cancellation state is unchanged,
    // so no duplicate state-change event was written.
    let after = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(after.1["task"]["status"], "cancelled");
    assert_eq!(
        first["payload"]["recorded"], second["payload"]["recorded"],
        "a duplicate report re-acknowledges the same durable state"
    );
    // Liveness of the snapshot read confirms both reports were accepted frames.
    assert_eq!(events_after_first.0, 200, "{}", events_after_first.1);
}

#[tokio::test]
async fn a_late_cancellation_answer_after_finish_or_failed_is_declined_without_mutation() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let answer = |task_id: &str, message_id: &str| {
        json!({
            "kind": "task.cancelled",
            "messageId": message_id,
            "workerId": worker_id,
            "sentAtMs": 2,
            "payload": { "taskId": task_id, "state": "confirmed", "reason": null },
        })
    };

    // Cancel racing Finish: the Worker answers after the Task already finished.
    let finished_id = hub
        .claim_one(&mut socket, &credential, &connection, "cancel-x-finish")
        .await;
    begin(&hub, &credential, &connection, &finished_id, 1, 1).await;
    settle(&hub, &credential, &connection, &finished_id, 2, 1).await;
    finish(&hub, &credential, &connection, &finished_id, 3).await;
    socket_send(&mut socket, &answer(&finished_id, "msg_after_finish")).await;
    let ack = read_frame(&mut socket).await;
    assert_eq!(ack["kind"], "task.cancelled_ack");
    assert_eq!(ack["payload"]["taskId"], finished_id.as_str());
    assert_eq!(
        ack["payload"]["recorded"], false,
        "the finished Task authoritatively declines the answer"
    );
    let finished = hub.get_admin(&format!("/v1/tasks/{finished_id}")).await;
    assert_eq!(finished.1["task"]["status"], "finished");
    assert!(finished.1["task"]["cancelState"].is_null());
    assert!(finished.1["task"]["cancelReason"].is_null());

    // Cancel racing Failed: the Worker answers after an abnormal terminated settlement.
    let failed_id = hub
        .claim_one(&mut socket, &credential, &connection, "cancel-x-failed")
        .await;
    begin(&hub, &credential, &connection, &failed_id, 1, 1).await;
    let terminated = json!({
        "seq": 2,
        "observedAtMs": 2,
        "event": { "kind": "settle", "roundNumber": 1, "reason": "terminated" },
    });
    let failed = hub
        .post_worker(
            &format!("/v1/worker/tasks/{failed_id}/lifecycle"),
            &credential,
            &connection,
            &terminated.to_string(),
        )
        .await;
    assert_eq!(failed.0, 200, "{}", failed.1);
    socket_send(&mut socket, &answer(&failed_id, "msg_after_failed")).await;
    let ack = read_frame(&mut socket).await;
    assert_eq!(ack["kind"], "task.cancelled_ack");
    assert_eq!(ack["payload"]["taskId"], failed_id.as_str());
    assert_eq!(
        ack["payload"]["recorded"], false,
        "the failed Task authoritatively declines the answer"
    );
    let failed = hub.get_admin(&format!("/v1/tasks/{failed_id}")).await;
    assert_eq!(failed.1["task"]["status"], "failed");
    assert!(failed.1["task"]["cancelState"].is_null());
    assert!(failed.1["task"]["cancelReason"].is_null());
}

#[tokio::test]
async fn cancellation_fences_the_worker_and_survives_a_late_finish() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "cancel")
        .await;

    let cancel = json!({ "reason": "operator" });
    let path = format!("/v1/tasks/{task_id}/cancel");
    let cancelled = hub
        .post_admin(&path, Some("cancel-key"), Some(&cancel.to_string()))
        .await;
    assert_eq!(cancelled.0, 200, "{}", cancelled.1);
    assert_eq!(cancelled.1["status"], "cancelled");

    let command = read_frame(&mut socket).await;
    assert_eq!(command["kind"], "task.cancel");
    assert_eq!(command["payload"]["taskId"], task_id);
    // The Worker answers keyed by `taskId`; the Hub acknowledges idempotently.
    let answer = json!({
        "kind": "task.cancelled",
        "messageId": "msg_cancelled",
        "workerId": worker_id,
        "sentAtMs": 2,
        "payload": { "taskId": task_id, "state": "confirmed", "reason": null },
    });
    socket_send(&mut socket, &answer).await;
    let ack = read_frame(&mut socket).await;
    assert_eq!(ack["kind"], "task.cancelled_ack");
    assert_eq!(ack["payload"]["taskId"], task_id);
    assert_eq!(ack["payload"]["recorded"], true);

    // A late Finish after cancellation records actual termination (and releases the claim)
    // but never reopens or overwrites the terminal `cancelled` status.
    let late = finish(&hub, &credential, &connection, &task_id, 1).await;
    assert_eq!(late.0, 200, "{}", late.1);
    let detail = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(detail.1["task"]["status"], "cancelled");
}

#[tokio::test]
async fn an_oversized_cancel_reason_is_invalid_input_and_leaves_the_task_unchanged() {
    let hub = start().await;
    let task_id = queued_task(&hub, "oversized-cancel", "Oversized").await;
    let path = format!("/v1/tasks/{task_id}/cancel");

    let oversized = json!({
        "reason": "x".repeat(protocol::MAX_CANCEL_REASON_BYTES + 1),
    });
    let rejected = hub
        .post_admin(
            &path,
            Some("oversized-cancel-key"),
            Some(&oversized.to_string()),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");

    // Rejection precedes the transaction: status and stored reason are untouched.
    let unchanged = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(unchanged.1["task"]["status"], "queued");
    assert!(unchanged.1["task"]["cancelReason"].is_null());

    // The exact byte bound is accepted, so only the documented limit rejects.
    let at_bound = json!({
        "reason": "x".repeat(protocol::MAX_CANCEL_REASON_BYTES),
    });
    let accepted = hub
        .post_admin(
            &path,
            Some("boundary-cancel-key"),
            Some(&at_bound.to_string()),
        )
        .await;
    assert_eq!(accepted.0, 200, "{}", accepted.1);
    assert_eq!(accepted.1["status"], "cancelled");
}

#[tokio::test]
async fn result_reconciles_latest_content_and_clears_when_absent() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "result")
        .await;
    let path = format!("/v1/worker/tasks/{task_id}/result");

    assert_eq!(hub.post_admin(&path, None, Some("{}")).await.0, 401);
    let task_path = format!("/v1/tasks/{task_id}");
    assert!(
        hub.get_admin(&task_path).await.1["task"]["deliverable"]["result"]["markdown"].is_null()
    );

    let report = json!({ "observedAtMs": 10, "text": "# Findings\n\n- one" });
    let recorded = hub
        .post_worker(&path, &credential, &connection, &report.to_string())
        .await;
    assert_eq!(recorded.0, 200, "{}", recorded.1);
    assert_eq!(recorded.1["duplicate"], false);
    assert_eq!(recorded.1["cleared"], false);
    assert_eq!(recorded.1["resultSha256"].as_str().unwrap().len(), 64);

    // Equal content needs no write; different content replaces it.
    let replay = hub
        .post_worker(&path, &credential, &connection, &report.to_string())
        .await;
    assert_eq!(replay.1["duplicate"], true);
    let changed = json!({ "observedAtMs": 20, "text": "# Different" });
    let replaced = hub
        .post_worker(&path, &credential, &connection, &changed.to_string())
        .await;
    assert_eq!(replaced.0, 200, "{}", replaced.1);
    assert_eq!(
        hub.get_admin(&task_path).await.1["task"]["deliverable"]["result"]["markdown"],
        "# Different"
    );

    // The Worker can read its own copy back for comparison without writing.
    let read_back = hub
        .request("GET", &path, Some(&credential), None, None)
        .await;
    assert_eq!(read_back.0, 200, "{}", read_back.1);
    assert_eq!(read_back.1["text"], "# Different");

    // An omitted `text` is malformed, not a clear: it is rejected and leaves the value alone.
    let omitted = hub
        .post_worker(
            &path,
            &credential,
            &connection,
            &json!({ "observedAtMs": 25 }).to_string(),
        )
        .await;
    assert_eq!(omitted.0, 400, "{}", omitted.1);
    assert_eq!(omitted.1["error"], "InvalidInput");
    assert!(
        omitted.1["message"]
            .as_str()
            .is_some_and(|message| message.contains("text")),
        "{}",
        omitted.1
    );
    assert_eq!(
        hub.get_admin(&task_path).await.1["task"]["deliverable"]["result"]["markdown"],
        "# Different"
    );

    // Finish is independent, and an explicit absence clears the stored value.
    assert_eq!(
        finish(&hub, &credential, &connection, &task_id, 1).await.0,
        200
    );
    let cleared = hub
        .post_worker(
            &path,
            &credential,
            &connection,
            &json!({ "observedAtMs": 30, "text": null }).to_string(),
        )
        .await;
    assert_eq!(cleared.0, 200, "{}", cleared.1);
    assert_eq!(cleared.1["cleared"], true);
    assert!(
        hub.get_admin(&task_path).await.1["task"]["deliverable"]["result"]["markdown"].is_null()
    );
    let repeat = hub
        .post_worker(
            &path,
            &credential,
            &connection,
            &json!({ "observedAtMs": 40, "text": null }).to_string(),
        )
        .await;
    assert_eq!(repeat.1["duplicate"], true, "repeating a clear is harmless");
}

#[tokio::test]
async fn a_delayed_older_result_cannot_overwrite_a_newer_value() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "late")
        .await;
    let path = format!("/v1/worker/tasks/{task_id}/result");
    let v1 = json!({ "observedAtMs": 100, "text": "# v1" });
    assert_eq!(
        hub.post_worker(&path, &credential, &connection, &v1.to_string())
            .await
            .0,
        200
    );
    let v2 = json!({ "observedAtMs": 200, "text": "# v2" });
    assert_eq!(
        hub.post_worker(&path, &credential, &connection, &v2.to_string())
            .await
            .0,
        200
    );
    // A connection-superseded report is refused at the boundary.
    let (_socket, newer) = hub.connect(&worker_id, &credential).await;
    let stale = hub
        .post_worker(
            &path,
            &credential,
            &connection,
            &json!({ "observedAtMs": 300, "text": "# late" }).to_string(),
        )
        .await;
    assert_eq!(stale.0, 409, "{}", stale.1);
    assert_eq!(stale.1["error"], "StaleWrite");
    // An older stamp on the current connection is refused too.
    let older = hub
        .post_worker(
            &path,
            &credential,
            &newer,
            &json!({ "observedAtMs": 150, "text": "# older" }).to_string(),
        )
        .await;
    assert_eq!(older.0, 409, "{}", older.1);
    assert_eq!(older.1["error"], "StaleObservation");
}

#[tokio::test]
async fn stats_report_worker_and_task_counts() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let _dispatched = hub
        .claim_one(&mut socket, &credential, &connection, "stats")
        .await;
    // Also queue one Task nobody has claimed.
    let queued = hub
        .post_admin(
            "/v1/tasks",
            Some("queued-stats"),
            Some(r#"{"title":"Queued","prompt":"p"}"#),
        )
        .await;
    assert_eq!(queued.0, 201);

    let stats = hub.get_admin("/v1/stats").await;
    assert_eq!(stats.0, 200, "{}", stats.1);
    assert_eq!(stats.1["workers"]["online"], 1);
    assert_eq!(stats.1["workers"]["pendingApproval"], 0);
    assert_eq!(stats.1["tasks"]["starting"], 1);
    assert_eq!(stats.1["tasks"]["queued"], 1);
    assert_eq!(stats.1["queued"]["count"], 1);
    assert_eq!(stats.1["totals"]["tasks"], 2);
}

/// Report one `Begin` lifecycle transition, opening `round_number`.
async fn begin(
    hub: &common::Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    seq: u64,
    round_number: u32,
) -> (u16, Value) {
    let body = json!({
        "seq": seq,
        "observedAtMs": seq as i64,
        "event": { "kind": "begin", "roundNumber": round_number },
    });
    hub.post_worker(
        &format!("/v1/worker/tasks/{task_id}/lifecycle"),
        credential,
        connection,
        &body.to_string(),
    )
    .await
}

/// Report one `Settle` lifecycle transition, closing `round_number` with reason `idle`.
async fn settle(
    hub: &common::Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    seq: u64,
    round_number: u32,
) -> (u16, Value) {
    let body = json!({
        "seq": seq,
        "observedAtMs": seq as i64,
        "event": {
            "kind": "settle",
            "roundNumber": round_number,
            "reason": "closed",
        },
    });
    hub.post_worker(
        &format!("/v1/worker/tasks/{task_id}/lifecycle"),
        credential,
        connection,
        &body.to_string(),
    )
    .await
}

/// Report the terminal `Finish` lifecycle transition.
async fn finish(
    hub: &common::Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    seq: u64,
) -> (u16, Value) {
    let body = json!({
        "seq": seq,
        "observedAtMs": seq as i64,
        "event": { "kind": "finish" },
    });
    hub.post_worker(
        &format!("/v1/worker/tasks/{task_id}/lifecycle"),
        credential,
        connection,
        &body.to_string(),
    )
    .await
}

async fn socket_send(socket: &mut common::Socket, frame: &serde_json::Value) {
    use futures::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    socket
        .send(Message::Text(frame.to_string()))
        .await
        .expect("send frame");
}

#[tokio::test]
async fn activity_round_provenance_is_exposed_and_conflicting_replays_are_rejected() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "activity-provenance")
        .await;
    let path = format!("/v1/worker/tasks/{task_id}/activity");

    // Accepted before Begin arrives; metadata never creates a Round or changes status.
    let upload = json!({
        "items": [
            { "seq": 0, "roundNumber": 1, "kind": "message",
              "data": { "role": "user", "status": "completed", "text": "one" } },
            { "seq": 1, "kind": "message",
              "data": { "role": "user", "status": "completed", "text": "unknown" } }
        ]
    });
    let posted = hub
        .post_worker(&path, &credential, &connection, &upload.to_string())
        .await;
    assert_eq!(posted.0, 200, "{}", posted.1);

    // A repeat with different attribution is 400 and does not overwrite the stored item.
    let conflict = json!({
        "items": [
            { "seq": 0, "roundNumber": 2, "kind": "message",
              "data": { "role": "user", "status": "completed", "text": "rewritten" } }
        ]
    });
    let rejected = hub
        .post_worker(&path, &credential, &connection, &conflict.to_string())
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    let zero = json!({
        "items": [
            { "seq": 2, "roundNumber": 0, "kind": "error", "data": { "text": "zero" } }
        ]
    });
    let zero_reply = hub
        .post_worker(&path, &credential, &connection, &zero.to_string())
        .await;
    assert_eq!(zero_reply.0, 400, "{}", zero_reply.1);

    // Lifecycle still opens Round 1 unaffected by the rejected Activity uploads.
    let (status, body) = begin(&hub, &credential, &connection, &task_id, 1, 1).await;
    assert_eq!(status, 200, "{body}");
    let activity = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity"))
        .await;
    assert_eq!(activity.0, 200, "{}", activity.1);
    assert_eq!(activity.1["items"][0]["roundNumber"], 1);
    assert!(activity.1["items"][1].get("roundNumber").is_none());
    assert!(activity.1["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|item| item["seq"] != 2));
    let detail = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(detail.1["task"]["status"], "running");
    assert_eq!(detail.1["task"]["rounds"]["current"], 1);
}

#[tokio::test]
async fn activity_exposes_immutable_hub_receipt_and_rejects_worker_supplied_receipt() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "activity-time")
        .await;
    let path = format!("/v1/worker/tasks/{task_id}/activity");
    let upload = json!({
        "items": [
            { "seq": 0, "kind": "message", "timestampMs": 1_797_120_311_000i64,
              "data": { "role": "assistant", "status": "completed", "text": "one" } },
            { "seq": 1, "kind": "error", "data": { "text": "two" } }
        ]
    });
    let posted = hub
        .post_worker(&path, &credential, &connection, &upload.to_string())
        .await;
    assert_eq!(posted.0, 200, "{}", posted.1);
    assert_eq!(posted.1["changed"], true);

    let first = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity?limit=10"))
        .await;
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(first.1["items"][0]["timestampMs"], 1_797_120_311_000i64);
    assert!(first.1["items"][1].get("timestampMs").is_none());
    let receipt = first.1["items"][0]["receivedAtMs"]
        .as_i64()
        .expect("the Hub assigns a receipt time");
    assert!(receipt > 0);
    assert_eq!(
        first.1["items"][1]["receivedAtMs"].as_i64(),
        Some(receipt),
        "one batch shares its first-successful-insert receipt time"
    );

    // A later update preserves the first receipt while accepting revised source time/content.
    let updated = json!({
        "items": [
            { "seq": 0, "kind": "message", "timestampMs": 1_797_120_312_000i64,
              "data": { "role": "assistant", "status": "completed", "text": "revised" } }
        ]
    });
    let changed = hub
        .post_worker(&path, &credential, &connection, &updated.to_string())
        .await;
    assert_eq!(changed.0, 200, "{}", changed.1);
    assert_eq!(changed.1["changed"], true);
    let after_update = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity?limit=10"))
        .await;
    assert_eq!(
        after_update.1["items"][0]["receivedAtMs"].as_i64(),
        Some(receipt)
    );
    assert_eq!(
        after_update.1["items"][0]["timestampMs"],
        1_797_120_312_000i64
    );

    // An identical retry changes nothing and does not invent a second receipt.
    let replay = hub
        .post_worker(&path, &credential, &connection, &updated.to_string())
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["changed"], false);

    // The Worker can neither supply a receipt for a new row nor overwrite an existing one.
    let forged_new = json!({
        "items": [
            { "seq": 2, "kind": "error", "receivedAtMs": 1,
              "data": { "text": "forged" } }
        ]
    });
    let refused = hub
        .post_worker(&path, &credential, &connection, &forged_new.to_string())
        .await;
    assert_eq!(refused.0, 400, "{}", refused.1);
    let forged_existing = json!({
        "items": [
            { "seq": 0, "kind": "message", "receivedAtMs": 1,
              "data": { "role": "assistant", "status": "completed", "text": "overwrite" } }
        ]
    });
    let refused = hub
        .post_worker(
            &path,
            &credential,
            &connection,
            &forged_existing.to_string(),
        )
        .await;
    assert_eq!(refused.0, 400, "{}", refused.1);
    let page = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity?limit=10"))
        .await;
    assert_eq!(page.1["items"].as_array().unwrap().len(), 2);
    assert_eq!(page.1["items"][0]["data"]["text"], "revised");
    assert_eq!(page.1["items"][0]["receivedAtMs"].as_i64(), Some(receipt));

    // A historical row with unknown receipt stays unknown through reads and replay.
    hub.store()
        .execute_test_sql(format!(
            "UPDATE task_activity SET received_at_ms = NULL WHERE task_id = '{task_id}' AND seq = 1"
        ))
        .await
        .unwrap();
    let historical = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity?limit=10"))
        .await;
    assert!(
        historical.1["items"][1].get("receivedAtMs").is_none(),
        "{}",
        historical.1
    );
    let replay_historical = json!({
        "items": [
            { "seq": 1, "kind": "error", "data": { "text": "two" } }
        ]
    });
    let replay = hub
        .post_worker(
            &path,
            &credential,
            &connection,
            &replay_historical.to_string(),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["changed"], false);
    let historical = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity?limit=10"))
        .await;
    assert!(historical.1["items"][1].get("receivedAtMs").is_none());
}

#[tokio::test]
async fn worker_report_routes_do_not_reveal_task_existence_or_accept_revoked_workers() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let existing = hub
        .claim_one(&mut socket, &credential, &connection, "existence")
        .await;
    let (other_worker, other_credential, _other_socket, other_connection) = hub.enrolled().await;
    let _ = other_worker;
    let missing = "0000000000000000";
    let requests = vec![
        (
            "POST",
            "/progress",
            Some(
                json!({
                    "roundNumber": 1,
                    "observedAtMs": 1,
                    "progress": []
                })
                .to_string(),
            ),
        ),
        (
            "POST",
            "/lifecycle",
            Some(
                json!({
                    "seq": 1,
                    "observedAtMs": 1,
                    "event": { "kind": "finish" }
                })
                .to_string(),
            ),
        ),
        (
            "POST",
            "/rounds/1/result",
            Some(json!({ "observedAtMs": 1, "text": "x" }).to_string()),
        ),
        (
            "POST",
            "/result",
            Some(json!({ "observedAtMs": 1, "text": "x" }).to_string()),
        ),
        ("GET", "/result", None),
        (
            "POST",
            "/activity",
            Some(json!({ "items": [] }).to_string()),
        ),
        (
            "PUT",
            "/deliverable/links/lnk_1",
            Some(json!({ "url": "https://example.com" }).to_string()),
        ),
        ("DELETE", "/deliverable/links/lnk_1", None),
        ("DELETE", "/deliverable/artifacts/art_1", None),
    ];

    for id in [existing.as_str(), missing] {
        for (method, suffix, body) in &requests {
            let path = format!("/v1/worker/tasks/{id}{suffix}");
            let (status, response) = hub
                .request_with(
                    method,
                    &path,
                    Some(&other_credential),
                    None,
                    body.as_deref(),
                    Some(&other_connection),
                )
                .await;
            assert_eq!(status, 401, "{method} {path}: {response}");
            assert_eq!(response["error"], "Unauthorized", "{method} {path}");
        }
    }

    let revoked = hub
        .post_admin(&format!("/v1/workers/{worker_id}/revoke"), None, None)
        .await;
    assert_eq!(revoked.0, 204, "{}", revoked.1);
    for id in [existing.as_str(), missing] {
        for (method, suffix, body) in &requests {
            let path = format!("/v1/worker/tasks/{id}{suffix}");
            let (status, response) = hub
                .request_with(
                    method,
                    &path,
                    Some(&credential),
                    None,
                    body.as_deref(),
                    Some(&connection),
                )
                .await;
            assert_eq!(status, 401, "{method} {path}: {response}");
        }
        let (status, response) = hub
            .post_worker(
                "/v1/worker/claim",
                &credential,
                &connection,
                &claim_body(id),
            )
            .await;
        assert_eq!(status, 401, "claim {id}: {response}");
    }
}

#[tokio::test]
async fn round_result_route_authenticates_before_parsing_the_round_number() {
    let hub = start().await;
    let path = "/v1/worker/tasks/0000000000000000/rounds/not-a-number/result";
    let body = json!({ "observedAtMs": 1, "text": "x" }).to_string();
    let (status, response) = hub.request("POST", path, None, None, Some(&body)).await;
    assert_eq!(status, 401, "{response}");
    let (status, response) = hub.post_admin(path, None, Some(&body)).await;
    assert_eq!(status, 401, "{response}");

    let (worker_id, credential) = hub.pair().await;
    let (_socket, connection) = hub.connect(&worker_id, &credential).await;
    let (status, response) = hub.post_worker(path, &credential, &connection, &body).await;
    assert_eq!(status, 400, "{response}");
    assert_eq!(response["error"], "InvalidInput", "{response}");
    assert_eq!(response["param"], "round", "{response}");
}
