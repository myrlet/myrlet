#![allow(unused_imports)]

//! Ordered lifecycle reporting, Round reads, and control fencing (`hub-api.md`,
//! `worker-protocol.md#lifecycle-reporting`).
//!
//! These cases assert the HTTP status and camelCase wire shape each route adds on top of the
//! Store's state semantics: ordered `seq` acceptance, exact-retry dedupe, `/rounds` reads,
//! claim authorization of the round list, and the `afterRound` control guard forwarded to the
//! Worker.

use crate::common::{self, *};

/// POST one lifecycle report and return its status and body.
async fn lifecycle(
    hub: &Hub,
    credential: &str,
    connection: &str,
    task_id: &str,
    report: Value,
) -> (u16, Value) {
    hub.post_worker(
        &format!("/v1/worker/tasks/{task_id}/lifecycle"),
        credential,
        connection,
        &report.to_string(),
    )
    .await
}

fn report(seq: u64, event: Value) -> Value {
    json!({ "seq": seq, "observedAtMs": 1_000 + seq as i64, "event": event })
}

async fn claim_with_dependent(
    hub: &Hub,
    socket: &mut Socket,
    credential: &str,
    connection: &str,
    key: &str,
    prereq_definition: &str,
    condition: &str,
) -> (String, String) {
    let prereq = hub
        .post_admin(
            "/v1/tasks",
            Some(&format!("{key}-prereq")),
            Some(prereq_definition),
        )
        .await;
    assert_eq!(prereq.0, 201, "{}", prereq.1);
    let prereq_id = prereq.1["task"]["id"].as_str().unwrap().to_string();
    let dependent_definition = json!({
        "title": "Dependent",
        "prompt": "p",
        "dependencies": [{ "taskId": prereq_id, "condition": condition }],
    })
    .to_string();
    let dependent = hub
        .post_admin(
            "/v1/tasks",
            Some(&format!("{key}-dependent")),
            Some(&dependent_definition),
        )
        .await;
    assert_eq!(dependent.0, 201, "{}", dependent.1);
    assert_eq!(dependent.1["task"]["status"], "held");
    let dependent_id = dependent.1["task"]["id"].as_str().unwrap().to_string();

    let wakeup = read_frame(socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    assert_eq!(wakeup["payload"]["taskId"], prereq_id);
    let claim = hub
        .post_worker(
            "/v1/worker/claim",
            credential,
            connection,
            &claim_body(&prereq_id),
        )
        .await;
    assert_eq!(claim.0, 200, "{}", claim.1);
    (prereq_id, dependent_id)
}

/// Enroll one Worker and claim a fresh Task, returning `(worker, credential, socket, task)`.
async fn claimed(hub: &Hub) -> (String, String, Socket, String) {
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_with_policy(&mut socket, &credential, &connection, "rounds", "manual")
        .await;
    (worker_id, credential, socket, task_id)
}

#[tokio::test]
async fn ordered_begin_settle_finish_opens_and_closes_rounds() {
    let hub = start().await;
    let (_worker_id, credential, _socket, task_id) = claimed(&hub).await;
    let connection = hub
        .state()
        .current_connection(&WorkerId::new(&_worker_id).unwrap())
        .expect("live connection");

    // A committed claim enters `starting` with no Round yet.
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["status"],
        "starting"
    );
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["seq"], 1);
    assert_eq!(body["duplicate"], false);

    // The open Round appears in the ascending Round page.
    let rounds = hub.get_admin(&format!("/v1/tasks/{task_id}/rounds")).await;
    assert_eq!(rounds.0, 200, "{}", rounds.1);
    assert_eq!(rounds.1["rounds"][0]["number"], 1);
    assert_eq!(rounds.1["rounds"][0]["taskId"], task_id);
    assert!(rounds.1["rounds"][0]["endedAtMs"].is_null());
    assert!(rounds.1["nextAfter"].is_null());
    let detail = hub
        .get_admin(&format!("/v1/tasks/{task_id}/rounds/1"))
        .await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["number"], 1);
    assert!(detail.1["progress"].is_null());
    assert!(detail.1["result"].is_null());

    // Settle Round 1 while the Task becomes `idle`.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(
            2,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "idle" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["seq"], 2);
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "idle");
    assert_eq!(
        shown.1["task"]["rounds"]["current"],
        serde_json::Value::Null
    );
    assert_eq!(shown.1["task"]["rounds"]["settled"], 1);
    let settled = hub
        .get_admin(&format!("/v1/tasks/{task_id}/rounds/1"))
        .await;
    assert_eq!(settled.1["reason"], "idle");
    assert!(!settled.1["endedAtMs"].is_null());
    assert!(
        settled.1["settledReceivedAtMs"].is_number(),
        "the Hub records its own receipt time for the accepted settlement: {}",
        settled.1
    );
    assert!(
        shown.1["task"]["rounds"]["settledReceivedAtMs"].is_number(),
        "the Task projection exposes the latest settlement receipt: {}",
        shown.1
    );

    // A later Round begins directly from idle. Accepting input is not a lifecycle event.
    let (status, _) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(
            3,
            json!({ "kind": "begin", "roundNumber": 2, "requestId": "req_1" }),
        ),
    )
    .await;
    assert_eq!(status, 200);
    let rounds = hub
        .get_admin(&format!("/v1/tasks/{task_id}/rounds?limit=1"))
        .await;
    assert_eq!(rounds.1["rounds"].as_array().unwrap().len(), 1);
    assert_eq!(rounds.1["rounds"][0]["number"], 1);
    assert_eq!(rounds.1["nextAfter"], 1);
    let next = hub
        .get_admin(&format!("/v1/tasks/{task_id}/rounds?after=1"))
        .await;
    assert_eq!(next.1["rounds"][0]["number"], 2);
    assert_eq!(next.1["rounds"][0]["requestId"], "req_1");
    assert!(next.1["nextAfter"].is_null());

    // Finish closes the second Round and releases the claim.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(
            4,
            json!({ "kind": "settle", "roundNumber": 2, "reason": "idle" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(5, json!({ "kind": "finish" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["seq"], 5);
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "finished");
    assert_eq!(shown.1["task"]["rounds"]["observed"], 2);
    assert_eq!(shown.1["task"]["rounds"]["settled"], 2);
}

#[tokio::test]
async fn round_pages_filter_started_at_ms_inclusively_for_global_and_worker_reads() {
    let hub = start().await;
    let (_worker_id, credential, _socket, task_id) = claimed(&hub).await;
    let connection = hub
        .state()
        .current_connection(&WorkerId::new(&_worker_id).unwrap())
        .expect("live connection");
    for observed in [
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
        report(
            2,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "idle" }),
        ),
        report(
            3,
            json!({ "kind": "begin", "roundNumber": 2, "requestId": "req_1" }),
        ),
    ] {
        let (status, body) = lifecycle(&hub, &credential, &connection, &task_id, observed).await;
        assert_eq!(status, 200, "{body}");
    }
    let all = hub.get_admin(&format!("/v1/tasks/{task_id}/rounds")).await;
    let first_start = all.1["rounds"][0]["startedAtMs"].as_i64().unwrap();
    let second_start = all.1["rounds"][1]["startedAtMs"].as_i64().unwrap();

    let inclusive = hub
        .get_admin(&format!("/v1/tasks/{task_id}/rounds?sinceMs={first_start}"))
        .await;
    assert_eq!(inclusive.0, 200, "{}", inclusive.1);
    assert_eq!(inclusive.1["rounds"].as_array().unwrap().len(), 2);

    let recent = hub
        .get_admin(&format!(
            "/v1/tasks/{task_id}/rounds?sinceMs={second_start}"
        ))
        .await;
    assert_eq!(recent.0, 200, "{}", recent.1);
    assert_eq!(recent.1["rounds"].as_array().unwrap().len(), 1);
    assert_eq!(recent.1["rounds"][0]["number"], 2);

    let worker = hub
        .get_as(
            &format!("/v1/tasks/{task_id}/rounds?sinceMs={second_start}"),
            &credential,
        )
        .await;
    assert_eq!(worker.0, 200, "{}", worker.1);
    assert_eq!(worker.1["rounds"].as_array().unwrap().len(), 1);
    assert_eq!(worker.1["rounds"][0]["number"], 2);

    for query in ["?sinceMs=-1", "?sinceMs=abc", "?sinceMs=1&sinceMs=2"] {
        let bad = hub
            .get_admin(&format!("/v1/tasks/{task_id}/rounds{query}"))
            .await;
        assert_eq!(bad.0, 400, "{query}: {}", bad.1);
        assert_eq!(bad.1["error"], "InvalidInput", "{query}: {}", bad.1);
    }
}

#[tokio::test]
async fn cancellation_drains_the_open_round_without_authorizing_another() {
    let hub = start().await;
    let (worker_id, credential, _socket, task_id) = claimed(&hub).await;
    let connection = hub
        .state()
        .current_connection(&WorkerId::new(&worker_id).unwrap())
        .expect("live connection");
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let cancelled = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/cancel"),
            Some("cancel-drain-key"),
            Some(&json!({ "reason": "operator" }).to_string()),
        )
        .await;
    assert_eq!(cancelled.0, 200, "{}", cancelled.1);

    // Cancellation never fabricates an accepted idle input: a further Round cannot begin
    // without one, and the rejected report does not advance the sequence.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(2, json!({ "kind": "begin", "roundNumber": 2 })),
    )
    .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "InvalidTransition");

    // The Round that was accepted before cancellation still settles, and Finish then
    // releases the claim without reopening the terminal status.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(
            2,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "terminated" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(3, json!({ "kind": "finish" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let detail = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(detail.1["task"]["status"], "cancelled");
    assert!(detail.1["task"]["claimReleasedAtMs"].is_number());
    let rounds = hub.get_admin(&format!("/v1/tasks/{task_id}/rounds")).await;
    assert_eq!(rounds.1["rounds"][0]["reason"], "terminated");
    assert!(rounds.1["rounds"][0]["endedAtMs"].is_number());
}

#[tokio::test]
async fn a_stale_gap_or_conflicting_lifecycle_report_is_rejected() {
    let hub = start().await;
    let (_worker_id, credential, _socket, task_id) = claimed(&hub).await;
    let connection = hub
        .state()
        .current_connection(&WorkerId::new(&_worker_id).unwrap())
        .expect("live connection");

    // A gap (starting at 2) is refused and commits nothing.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(2, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "InvalidTransition");

    // Seq 1 begins Round 1.
    let (status, _) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200);

    // An exact retry (same seq, same digest) is an idempotent duplicate.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["duplicate"], true);

    // Reusing seq 1 with a different event is a conflict.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "finish" })),
    )
    .await;
    assert_eq!(status, 409, "{body}");

    // Finish before an open Round settles is refused: settlement must precede Finish.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(2, json!({ "kind": "finish" })),
    )
    .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "InvalidTransition");
}

/// A non-Harness Worker (the `process` Executor) reports Rounds without any Turn, Session or
/// usage telemetry: the common Round contract never requires finer native structure.
#[tokio::test]
async fn a_non_harness_worker_reports_rounds_without_native_turns() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let inventory = json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{ "kind": "process", "models": [] }],
    });
    let (mut socket, connection) = hub
        .connect_with_inventory(&worker_id, &credential, inventory)
        .await;
    hub.approve(&worker_id).await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "process-rounds")
        .await;

    // Actual execution evidence opens Round 1 before any Round-local Activity exists.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    // A plain output Activity and Round settlement, no Turn/Session/Usage.
    let activity = json!({
        "items": [
            { "seq": 0, "kind": "output", "data": { "text": "done" } }
        ]
    });
    assert_eq!(
        hub.post_worker(
            &format!("/v1/worker/tasks/{task_id}/activity"),
            &credential,
            &connection,
            &activity.to_string(),
        )
        .await
        .0,
        200
    );
    let settle = json!({
        "seq": 2,
        "observedAtMs": 2_000,
        "event": { "kind": "settle", "roundNumber": 1, "reason": "closed" }
    });
    let (status, body) = lifecycle(&hub, &credential, &connection, &task_id, settle).await;
    assert_eq!(status, 200, "{body}");
    let result = json!({ "observedAtMs": 2_000, "text": "done" });
    assert_eq!(
        hub.post_worker(
            &format!("/v1/worker/tasks/{task_id}/rounds/1/result"),
            &credential,
            &connection,
            &result.to_string(),
        )
        .await
        .0,
        200
    );

    let detail = hub
        .get_admin(&format!("/v1/tasks/{task_id}/rounds/1"))
        .await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(
        detail.1["result"], "done",
        "the Round Result is Round-owned"
    );
    assert!(detail.1["usage"].is_null(), "unknown usage is not zero");
    assert!(detail.1.get("toolDurationMs").is_none());

    let tools = json!({
        "observedAtMs": 2_000,
        "toolDurationMs": 1,
        "toolCallCount": 2,
        "toolErrorCount": 1
    });
    let (status, body) = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/rounds/1/result"),
            &credential,
            &connection,
            &tools.to_string(),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let detail = hub
        .get_admin(&format!("/v1/tasks/{task_id}/rounds/1"))
        .await;
    assert_eq!(detail.1["toolDurationMs"], 1);
    assert_eq!(detail.1["toolCallCount"], 2);
    assert_eq!(detail.1["toolErrorCount"], 1);
    assert_eq!(detail.1["result"], "done", "absent text leaves Result");

    let invalid = json!({
        "observedAtMs": 2_001,
        "toolDurationMs": 1_000,
        "toolCallCount": 1,
        "toolErrorCount": 0
    });
    let (status, _) = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/rounds/1/result"),
            &credential,
            &connection,
            &invalid.to_string(),
        )
        .await;
    assert_eq!(status, 400, "tool duration cannot exceed the settled Round");

    let scoped = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity"))
        .await;
    assert_eq!(scoped.0, 200, "{}", scoped.1);
    assert_eq!(scoped.1["items"][0]["kind"], "output");
    assert!(scoped.1["items"][0].get("roundNumber").is_none());
    let rejected = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity?round=1"))
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
}

#[tokio::test]
async fn tool_metrics_require_a_settled_round() {
    let hub = start().await;
    let (worker_id, credential, _socket, task_id) = claimed(&hub).await;
    let connection = hub
        .state()
        .current_connection(&WorkerId::new(&worker_id).unwrap())
        .expect("live connection");
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let open_tools = json!({
        "observedAtMs": 1_500,
        "toolDurationMs": 1,
        "toolCallCount": 1,
        "toolErrorCount": 0
    });
    let (status, body) = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/rounds/1/result"),
            &credential,
            &connection,
            &open_tools.to_string(),
        )
        .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "InvalidTransition");

    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(
            2,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "idle" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/rounds/1/result"),
            &credential,
            &connection,
            &open_tools.to_string(),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let detail = hub
        .get_admin(&format!("/v1/tasks/{task_id}/rounds/1"))
        .await;
    assert_eq!(detail.1["toolDurationMs"], 1);
    assert_eq!(detail.1["toolCallCount"], 1);
    assert_eq!(detail.1["toolErrorCount"], 0);

    let out_of_range = json!({
        "observedAtMs": 2_000,
        "toolDurationMs": 1,
        "toolCallCount": u64::MAX,
        "toolErrorCount": 0
    });
    let (status, body) = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/rounds/1/result"),
            &credential,
            &connection,
            &out_of_range.to_string(),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"], "InvalidInput");
}

/// Rounds follow the Space read boundary: the claiming Worker reads its own Task's Rounds,
/// while a related Task in a restricted Space stays concealed.
#[tokio::test]
async fn rounds_are_claim_authorized_and_restricted_space_tasks_never_see_them() {
    let hub = start().await;
    let (status, _) = hub
        .post_admin("/v1/spaces", None, Some(r#"{"id":"audit","name":"Audit"}"#))
        .await;
    assert_eq!(status, 201);
    let root = hub
        .post_admin(
            "/v1/tasks",
            Some("auth-root"),
            Some(&json!({ "title": "Root", "prompt": "p", "spaceId": "audit" }).to_string()),
        )
        .await
        .1["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let sibling = hub
        .post_admin(
            "/v1/tasks",
            Some("auth-sibling"),
            Some(
                &json!({ "title": "Sibling", "prompt": "p", "parentTaskId": root, "spaceId": "audit" })
                    .to_string(),
            ),
        )
        .await
        .1["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let claimed_task = hub
        .post_admin(
            "/v1/tasks",
            Some("auth-claimed"),
            Some(&json!({ "title": "Claimed", "prompt": "p", "parentTaskId": root }).to_string()),
        )
        .await
        .1["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (worker_id, credential) = hub.pair().await;
    let (_socket, connection) = hub.connect(&worker_id, &credential).await;
    hub.approve(&worker_id).await;
    // Drain wakeup hints until the claimed Task's.
    let claim = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&claimed_task),
        )
        .await;
    assert_eq!(claim.0, 200, "{}", claim.1);

    // The claiming Worker may read its own Task's Round list.
    let own = hub
        .get_as(&format!("/v1/tasks/{claimed_task}/rounds"), &credential)
        .await;
    assert_eq!(own.0, 200, "{}", own.1);
    assert_eq!(own.1["rounds"], json!([]));

    // A related Task in a restricted Space is outside the Worker's boundary: its Round
    // list and individual Rounds are concealed.
    for path in [
        format!("/v1/tasks/{sibling}/rounds"),
        format!("/v1/tasks/{root}/rounds"),
        format!("/v1/tasks/{sibling}/rounds/1"),
    ] {
        let hidden = hub.get_as(&path, &credential).await;
        assert_eq!(hidden.0, 404, "{path}: {}", hidden.1);
        assert_eq!(hidden.1["error"], "NotFound", "{path}: {}", hidden.1);
    }

    // A global reader may read any Task's Round list.
    let global = hub.get_admin(&format!("/v1/tasks/{sibling}/rounds")).await;
    assert_eq!(global.0, 200, "{}", global.1);
}

#[tokio::test]
async fn an_append_after_round_guard_is_forwarded_to_the_worker() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, task_id) = claimed(&hub).await;
    let connection = hub
        .state()
        .current_connection(&WorkerId::new(&worker_id).unwrap())
        .expect("live connection");
    lifecycle(
        &hub,
        &_credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;

    let append = json!({
        "requestId": "req_after",
        "operation": "append",
        "message": "Fix findings",
        "afterRound": 1,
    });
    let path = format!("/v1/tasks/{task_id}/control");
    let request = spawn_control(&hub, &path, &append.to_string());
    let frame = next_control(&mut socket).await;
    assert_eq!(frame["payload"]["operation"], "append");
    assert_eq!(frame["payload"]["afterRound"], 1);
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    let reply = json!({
        "taskId": task_id, "requestId": "req_after", "operation": "append",
        "outcome": "accepted", "roundNumber": 2, "startsRound": true,
    });
    send_json(
        &mut socket,
        json!({
            "kind": "task.control_result",
            "messageId": "msg_reply", "workerId": worker_id, "sentAtMs": 1,
            "replyTo": message_id, "payload": reply,
        }),
    )
    .await;
    let (status, body, _) = request.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["outcome"], "accepted");
    assert_eq!(body["roundNumber"], 2);
    assert_eq!(body["startsRound"], true);

    // A close carrying `afterRound` is malformed.
    let (status, body) = hub
        .post_admin(
            "/v1/tasks/x-noop/control",
            None,
            Some(r#"{"requestId":"r","operation":"close","afterRound":1}"#),
        )
        .await;
    assert_eq!(status, 400, "{body}");
}

/// An oversized Round Result is rejected before commit and does not settle the Round.
#[tokio::test]
async fn an_oversized_round_result_is_rejected_before_commit() {
    let hub = start().await;
    let (_worker_id, credential, _socket, task_id) = claimed(&hub).await;
    let connection = hub
        .state()
        .current_connection(&WorkerId::new(&_worker_id).unwrap())
        .expect("live connection");
    lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;

    let huge = "x".repeat(protocol::MAX_REQUEST_BODY_BYTES);
    let result = json!({ "observedAtMs": 2_000, "text": huge });
    let (status, body) = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/rounds/1/result"),
            &credential,
            &connection,
            &result.to_string(),
        )
        .await;
    assert_eq!(status, 413, "{body}");
    assert_eq!(body["error"], "PayloadTooLarge");
    // The rejected oversized report committed nothing: Round 1 is still open.
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "running");
    assert_eq!(shown.1["task"]["rounds"]["current"], 1);
}

/// An oversized `Progress` body is rejected before commit and leaves the Task unchanged.
#[tokio::test]
async fn an_oversized_progress_report_is_rejected() {
    let hub = start().await;
    let (_worker_id, credential, _socket, task_id) = claimed(&hub).await;
    let connection = hub
        .state()
        .current_connection(&WorkerId::new(&_worker_id).unwrap())
        .expect("live connection");
    lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    let huge = json!({
        "roundNumber": 1,
        "observedAtMs": 1_000,
        "progress": [{ "index": 1, "title": "x".repeat(protocol::MAX_REQUEST_BODY_BYTES), "status": "running", "estimateMin": 1 }],
    });
    let (status, body) = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/progress"),
            &credential,
            &connection,
            &huge.to_string(),
        )
        .await;
    assert_eq!(status, 413, "{body}");
    assert_eq!(body["error"], "PayloadTooLarge");
}

/// A superseded connection cannot report lifecycle, and a foreign Worker can never report for
/// a Task it does not claim: neither can drive an old Idle or mutate the claim.
#[tokio::test]
async fn lifecycle_is_fenced_to_the_current_claiming_connection() {
    let hub = start().await;
    let (worker_id, credential, _socket, task_id) = claimed(&hub).await;
    let stale_connection = hub
        .state()
        .current_connection(&WorkerId::new(&worker_id).unwrap())
        .expect("live connection");

    // Reconnect: the original token is superseded.
    let (_new, new_connection) = hub.connect(&worker_id, &credential).await;
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &stale_connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "StaleWrite");
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["status"],
        "starting"
    );

    // A foreign Worker, even with a valid credential and its own connection, cannot report
    // for a Task it does not claim.
    let (other_worker, other_credential) = hub.pair().await;
    let (_other_socket, other_connection) = hub.connect(&other_worker, &other_credential).await;
    hub.approve(&other_worker).await;
    let (status, body) = lifecycle(
        &hub,
        &other_credential,
        &other_connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert!(
        status == 401 || status == 403,
        "a foreign Worker is refused: {status} {body}"
    );

    // The current connection still commits.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &new_connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["status"],
        "running"
    );
}

fn spawn_control(
    hub: &Hub,
    path: &str,
    body: &str,
) -> tokio::task::JoinHandle<(u16, Value, std::time::Instant)> {
    let url = format!("{}{path}", hub.base);
    let body = body.to_owned();
    tokio::spawn(async move {
        let response = reqwest::Client::new()
            .post(url)
            .bearer_auth(common::ADMIN)
            .body(body)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let value = response.json().await.unwrap_or(Value::Null);
        (status, value, std::time::Instant::now())
    })
}

/// A genuine Round settled with reason `idle` promotes an `idle`-condition dependent and
/// requests normal Worker wakeup; a held dependent is not promoted by a status-only idle.
#[tokio::test]
async fn idle_round_settlement_promotes_and_wakes_an_idle_dependent() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let prereq_definition = json!({
        "title": "Prereq",
        "prompt": "p",
        "execution": { "completionPolicy": "manual" },
    })
    .to_string();
    let (prereq_id, dependent_id) = claim_with_dependent(
        &hub,
        &mut socket,
        &credential,
        &connection,
        "idle",
        &prereq_definition,
        "idle",
    )
    .await;
    let held = hub.get_admin(&format!("/v1/tasks/{dependent_id}")).await;
    assert_eq!(held.1["task"]["status"], "held");
    assert_eq!(
        held.1["task"]["blockedBy"],
        json!([{ "taskId": prereq_id, "status": "starting", "condition": "idle" }])
    );

    // Begin and settle Round 1 with reason idle.
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &prereq_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &prereq_id,
        report(
            2,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "idle" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let promoted = hub.get_admin(&format!("/v1/tasks/{dependent_id}")).await;
    assert_eq!(promoted.1["task"]["status"], "queued");
    assert_eq!(promoted.1["task"]["blockedBy"], json!([]));
    let mut woke = false;
    for _ in 0..4 {
        let frame = read_frame(&mut socket).await;
        if frame["kind"] == "hub.wakeup" && frame["payload"]["taskId"] == dependent_id {
            woke = true;
            break;
        }
    }
    assert!(
        woke,
        "settling idle requests a wakeup for the promoted dependent"
    );
}

/// An abnormal `terminated` settlement makes the Task terminal `failed`, never `finished`,
/// and keeps `depends_on: finished` dependents held with an explicit failed blocker.
#[tokio::test]
async fn terminated_settlement_is_failed_and_blocks_dependents() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let prereq_definition = json!({ "title": "Crashed", "prompt": "p" }).to_string();
    let (prereq_id, dependent_id) = claim_with_dependent(
        &hub,
        &mut socket,
        &credential,
        &connection,
        "failed",
        &prereq_definition,
        "finished",
    )
    .await;

    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &prereq_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &prereq_id,
        report(
            2,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "terminated" }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let failed = hub.get_admin(&format!("/v1/tasks/{prereq_id}")).await;
    assert_eq!(failed.0, 200, "{}", failed.1);
    assert_eq!(failed.1["task"]["status"], "failed");
    assert!(failed.1["task"]["finishedAtMs"].is_null());
    assert!(failed.1["task"]["terminalAtMs"].is_number());
    assert!(failed.1["task"]["claimReleasedAtMs"].is_null());

    let held = hub.get_admin(&format!("/v1/tasks/{dependent_id}")).await;
    assert_eq!(held.1["task"]["status"], "held");
    assert_eq!(
        held.1["task"]["blockedBy"],
        json!([{ "taskId": prereq_id, "status": "failed", "condition": "finished" }])
    );
    let eligibility = hub
        .get_admin(&format!("/v1/tasks/{dependent_id}/eligibility"))
        .await;
    assert_eq!(eligibility.0, 200, "{}", eligibility.1);
    assert_eq!(eligibility.1["claimable"], false);
    assert_eq!(eligibility.1["blockedBy"][0]["status"], "failed");

    let listed = hub.get_admin("/v1/tasks?status=failed").await;
    assert_eq!(listed.0, 200, "{}", listed.1);
    assert_eq!(listed.1["totalTasks"], 1);
    assert_eq!(listed.1["tasks"][0]["id"], prereq_id);
    let stats = hub.get_admin("/v1/stats").await;
    assert_eq!(stats.1["tasks"]["failed"], 1);
    assert_eq!(stats.1["tasks"]["finished"], 0);

    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &prereq_id,
        report(3, json!({ "kind": "finish" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let after_finish = hub.get_admin(&format!("/v1/tasks/{prereq_id}")).await;
    assert_eq!(after_finish.1["task"]["status"], "failed");
    assert!(after_finish.1["task"]["finishedAtMs"].is_null());
    assert!(after_finish.1["task"]["claimReleasedAtMs"].is_number());
}

/// A zero-round abnormal launch reports `terminated` with a bounded diagnostic; the Task
/// enters terminal `failed`, never writes `finishedAtMs`, and keeps dependents held.
#[tokio::test]
async fn zero_round_terminated_is_failed_with_diagnostic_and_blocks_dependents() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let prereq_definition = json!({ "title": "Missing binary", "prompt": "p" }).to_string();
    let (prereq_id, dependent_id) = claim_with_dependent(
        &hub,
        &mut socket,
        &credential,
        &connection,
        "zero",
        &prereq_definition,
        "finished",
    )
    .await;

    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &prereq_id,
        report(
            1,
            json!({
                "kind": "terminated",
                "diagnostic": "fatal: node: command not found",
            }),
        ),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let failed = hub.get_admin(&format!("/v1/tasks/{prereq_id}")).await;
    assert_eq!(failed.0, 200, "{}", failed.1);
    assert_eq!(failed.1["task"]["status"], "failed");
    assert!(failed.1["task"]["finishedAtMs"].is_null());
    assert!(failed.1["task"]["terminalAtMs"].is_number());
    assert_eq!(
        failed.1["task"]["failureDiagnostic"],
        "fatal: node: command not found"
    );
    assert_eq!(failed.1["task"]["rounds"]["observed"], 0);
    assert!(failed.1["task"]["claimReleasedAtMs"].is_null());

    let held = hub.get_admin(&format!("/v1/tasks/{dependent_id}")).await;
    assert_eq!(held.1["task"]["status"], "held");
    assert_eq!(
        held.1["task"]["blockedBy"],
        json!([{ "taskId": prereq_id, "status": "failed", "condition": "finished" }])
    );

    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &prereq_id,
        report(2, json!({ "kind": "finish" })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let after = hub.get_admin(&format!("/v1/tasks/{prereq_id}")).await;
    assert_eq!(after.1["task"]["status"], "failed");
    assert!(after.1["task"]["finishedAtMs"].is_null());
    assert!(after.1["task"]["claimReleasedAtMs"].is_number());
}

#[tokio::test]
async fn cancellation_keeps_dependents_held_and_preserves_durable_idle_satisfaction() {
    let hub = start().await;
    let (_worker_id, credential, _socket, connection) = hub.enrolled().await;

    // A manual prerequisite settles a durable idle Round, then is cancelled.
    let manual_definition = json!({
        "title": "Prereq",
        "prompt": "p",
        "execution": { "completionPolicy": "manual" },
    })
    .to_string();
    let prereq = hub
        .post_admin(
            "/v1/tasks",
            Some("cancel-after-idle"),
            Some(&manual_definition),
        )
        .await;
    assert_eq!(prereq.0, 201, "{}", prereq.1);
    let prereq_id = prereq.1["task"]["id"].as_str().unwrap().to_string();
    let idle_dependent = submit_dependent(&hub, "idle-dependent", &prereq_id, "idle", "held").await;
    let finished_dependent =
        submit_dependent(&hub, "finished-dependent", &prereq_id, "finished", "held").await;

    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&prereq_id),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    for (seq, event) in [
        (1u64, json!({ "kind": "begin", "roundNumber": 1 })),
        (
            2u64,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "idle" }),
        ),
    ] {
        let reported = hub
            .post_worker(
                &format!("/v1/worker/tasks/{prereq_id}/lifecycle"),
                &credential,
                &connection,
                &json!({ "seq": seq, "observedAtMs": seq as i64, "event": event }).to_string(),
            )
            .await;
        assert_eq!(reported.0, 200, "{}", reported.1);
    }
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{idle_dependent}"))
            .await
            .1["task"]["status"],
        "queued"
    );
    let held = hub
        .get_admin(&format!("/v1/tasks/{finished_dependent}"))
        .await;
    assert_eq!(held.1["task"]["status"], "held");
    assert_eq!(
        held.1["task"]["blockedBy"],
        json!([{ "taskId": prereq_id, "status": "idle", "condition": "finished" }])
    );

    let cancelled = hub
        .post_admin(
            &format!("/v1/tasks/{prereq_id}/cancel"),
            Some("cancel-idle-prereq"),
            Some("{}"),
        )
        .await;
    assert_eq!(cancelled.0, 200, "{}", cancelled.1);
    assert_eq!(cancelled.1["status"], "cancelled");

    // The durable idle Round still satisfies `idle`; the `finished` dependent stays held.
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{idle_dependent}"))
            .await
            .1["task"]["status"],
        "queued"
    );
    let held = hub
        .get_admin(&format!("/v1/tasks/{finished_dependent}"))
        .await;
    assert_eq!(held.1["task"]["status"], "held");
    assert_eq!(
        held.1["task"]["blockedBy"],
        json!([{ "taskId": prereq_id, "status": "cancelled", "condition": "finished" }])
    );
    let eligibility = hub
        .get_admin(&format!("/v1/tasks/{finished_dependent}/eligibility"))
        .await;
    assert_eq!(eligibility.1["claimable"], false);
    assert_eq!(eligibility.1["blockedBy"][0]["status"], "cancelled");
    let late_idle =
        submit_dependent(&hub, "late-idle-dependent", &prereq_id, "idle", "queued").await;
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{late_idle}")).await.1["task"]["status"],
        "queued"
    );

    // Finish releases the cancelled claim without changing any dependent.
    let finished = hub
        .post_worker(
            &format!("/v1/worker/tasks/{prereq_id}/lifecycle"),
            &credential,
            &connection,
            &report(3, json!({ "kind": "finish" })).to_string(),
        )
        .await;
    assert_eq!(finished.0, 200, "{}", finished.1);
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{prereq_id}")).await.1["task"]["status"],
        "cancelled"
    );

    // Cancelling while the first Round is open makes a late idle settlement drain as
    // `cancelled`, so it never satisfies an idle dependency.
    let running_prereq = hub
        .post_admin(
            "/v1/tasks",
            Some("cancel-while-running"),
            Some(&manual_definition),
        )
        .await;
    assert_eq!(running_prereq.0, 201, "{}", running_prereq.1);
    let running_prereq_id = running_prereq.1["task"]["id"].as_str().unwrap().to_string();
    let running_dependent = submit_dependent(
        &hub,
        "running-idle-dependent",
        &running_prereq_id,
        "idle",
        "held",
    )
    .await;
    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&running_prereq_id),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    let begun = hub
        .post_worker(
            &format!("/v1/worker/tasks/{running_prereq_id}/lifecycle"),
            &credential,
            &connection,
            &report(1, json!({ "kind": "begin", "roundNumber": 1 })).to_string(),
        )
        .await;
    assert_eq!(begun.0, 200, "{}", begun.1);
    let cancelled = hub
        .post_admin(
            &format!("/v1/tasks/{running_prereq_id}/cancel"),
            Some("cancel-running-prereq"),
            Some("{}"),
        )
        .await;
    assert_eq!(cancelled.0, 200, "{}", cancelled.1);
    let late = hub
        .post_worker(
            &format!("/v1/worker/tasks/{running_prereq_id}/lifecycle"),
            &credential,
            &connection,
            &report(
                2,
                json!({ "kind": "settle", "roundNumber": 1, "reason": "idle" }),
            )
            .to_string(),
        )
        .await;
    assert_eq!(late.0, 200, "{}", late.1);
    let round = hub
        .get_admin(&format!("/v1/tasks/{running_prereq_id}/rounds/1"))
        .await;
    assert_eq!(round.1["reason"], "cancelled");
    let held = hub
        .get_admin(&format!("/v1/tasks/{running_dependent}"))
        .await;
    assert_eq!(held.1["task"]["status"], "held");
    assert_eq!(
        held.1["task"]["blockedBy"],
        json!([{ "taskId": running_prereq_id, "status": "cancelled", "condition": "idle" }])
    );
    let finished = hub
        .post_worker(
            &format!("/v1/worker/tasks/{running_prereq_id}/lifecycle"),
            &credential,
            &connection,
            &report(3, json!({ "kind": "finish" })).to_string(),
        )
        .await;
    assert_eq!(finished.0, 200, "{}", finished.1);
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{running_dependent}"))
            .await
            .1["task"]["status"],
        "held"
    );
}

/// Submit one Task that depends on `prerequisite` with the given condition.
async fn submit_dependent(
    hub: &Hub,
    key: &str,
    prerequisite: &str,
    condition: &str,
    expected_status: &str,
) -> String {
    let definition = json!({
        "title": key,
        "prompt": "p",
        "dependencies": [{ "taskId": prerequisite, "condition": condition }],
    })
    .to_string();
    let created = hub
        .post_admin("/v1/tasks", Some(key), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{key}: {}", created.1);
    assert_eq!(created.1["task"]["status"], expected_status);
    created.1["task"]["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn an_oversized_or_misplaced_terminated_diagnostic_is_rejected() {
    let hub = start().await;
    let (_worker_id, credential, _socket, task_id) = claimed(&hub).await;
    let connection = hub
        .state()
        .current_connection(&WorkerId::new(&_worker_id).unwrap())
        .expect("live connection");

    let oversized = "x".repeat(protocol::MAX_FAILURE_DIAGNOSTIC_BYTES + 1);
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "terminated", "diagnostic": oversized })),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["error"], "InvalidInput");
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["status"],
        "starting"
    );

    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(1, json!({ "kind": "begin", "roundNumber": 1 })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = lifecycle(
        &hub,
        &credential,
        &connection,
        &task_id,
        report(2, json!({ "kind": "terminated", "diagnostic": "exit 1" })),
    )
    .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "InvalidTransition");
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["status"],
        "running"
    );
}
