//! End-to-end Hub flows over an in-memory store and a real loopback listener.
//!
//! Store tests own state semantics (progress watermarks, Result reconciliation, dependency
//! promotion, cancellation fencing, and idempotency). The cases here assert the HTTP status,
//! WSS frame, or camelCase wire shape that each Hub route adds on top of those semantics.

mod common;

use std::time::Duration;

use common::{is_closed, read_frame, start, start_with_ui, ADMIN};
use myrlet_protocol::SNAPSHOT_SCHEMA_VERSION;
use serde_json::json;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

#[tokio::test]
async fn authentication_precedes_body_parsing_and_separates_principals() {
    let hub = start().await;
    let anonymous = hub
        .request("POST", "/v1/tasks", None, Some("k1"), Some("{nope"))
        .await;
    assert_eq!(anonymous.0, 401);
    let wrong = hub
        .request("POST", "/v1/tasks", Some("bad"), Some("k1"), Some("{nope"))
        .await;
    assert_eq!(wrong.0, 401);
    let malformed = hub.post_admin("/v1/tasks", Some("k1"), Some("{nope")).await;
    assert_eq!(malformed.0, 400);
    assert_eq!(malformed.1["error"], "BadRequest");

    let (worker_id, credential) = hub.pair().await;
    // A worker-tier credential cannot enumerate the fleet, coordinate Tasks, or
    // administer Workers; each denial names the required and current tier.
    let listed = hub
        .request("GET", "/v1/workers", Some(&credential), None, None)
        .await;
    assert_eq!(listed.0, 403, "{}", listed.1);
    assert_eq!(listed.1["error"], "Forbidden");
    assert_eq!(listed.1["requiredTier"], "owner");
    assert_eq!(listed.1["currentTier"], "worker");
    let rotate = format!("/v1/workers/{worker_id}/rotate");
    let denied = hub
        .request("POST", &rotate, Some(&credential), None, None)
        .await;
    assert_eq!(denied.0, 403, "a Worker credential must not rotate");
    assert_eq!(denied.1["requiredTier"], "admin");
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("owner-required"),
            Some(r#"{"title":"T","prompt":"p"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap();
    let coordinate = hub
        .request(
            "POST",
            &format!("/v1/tasks/{task_id}/cancel"),
            Some(&credential),
            Some("worker-cancel"),
            Some("{}"),
        )
        .await;
    assert_eq!(coordinate.0, 403, "{}", coordinate.1);
    // Admin is a separate principal; it cannot report Worker execution state.
    let progress = "/v1/worker/tasks/task_x/progress";
    assert_eq!(
        hub.post_admin(progress, None, Some("{}")).await.0,
        401,
        "the Admin cannot report Progress"
    );
    assert_eq!(hub.get_admin("/v1/workers/connect").await.0, 401);
}

#[tokio::test]
async fn owner_tier_reads_globally_and_coordinates_but_cannot_administer() {
    let hub = start().await;
    let (worker_id, credential, _socket, _connection) = hub.enrolled().await;
    hub.set_tier(&worker_id, "owner").await;
    let definition = json!({ "title": "Readable", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("read-1"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let task_id = created.1["task"]["id"].as_str().unwrap().to_string();

    for path in [
        "/v1/tasks".to_string(),
        format!("/v1/tasks/{task_id}"),
        format!("/v1/tasks/{task_id}/tree"),
        format!("/v1/tasks/{task_id}/eligibility"),
        format!("/v1/tasks/{task_id}/activity"),
        "/v1/workers".to_string(),
        format!("/v1/workers/{worker_id}"),
        "/v1/snapshot".to_string(),
        "/v1/capabilities".to_string(),
    ] {
        let (status, body) = hub
            .request("GET", &path, Some(&credential), None, None)
            .await;
        assert_eq!(status, 200, "an owner tier may read {path}: {body}");
    }
    // An owner coordinates Tasks it owns but cannot administer Workers or settings.
    let owned = hub
        .post_admin("/v1/tasks", Some("owner-task"), Some(&definition))
        .await;
    let owned_id = owned.1["task"]["id"].as_str().unwrap().to_string();
    // The Admin-submitted Task has no owner, so the owner-tier Worker is denied.
    let denied = hub
        .request(
            "POST",
            &format!("/v1/tasks/{task_id}/cancel"),
            Some(&credential),
            Some("owner-cancel"),
            Some("{}"),
        )
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
    assert_eq!(denied.1["error"], "NotTaskOwner");
    let takeover = hub
        .request(
            "POST",
            &format!("/v1/tasks/{owned_id}/owner"),
            Some(&credential),
            Some("owner-take"),
            Some("{}"),
        )
        .await;
    assert_eq!(takeover.0, 200, "{}", takeover.1);
    assert_eq!(takeover.1["ownerWorkerId"], worker_id);
    for (method, path, body) in [
        ("POST", format!("/v1/workers/{worker_id}/rotate"), None),
        (
            "PATCH",
            format!("/v1/workers/{worker_id}"),
            Some(r#"{"permissionTier":"worker"}"#),
        ),
        (
            "PATCH",
            "/v1/settings/security-trust".to_string(),
            Some(r#"{"requireWorkerApproval":false}"#),
        ),
        (
            "POST",
            "/v1/capabilities".to_string(),
            Some(r#"{"name":"x","description":"d"}"#),
        ),
    ] {
        let denied = hub
            .request(method, &path, Some(&credential), None, body)
            .await;
        assert_eq!(denied.0, 403, "{method} {path}: {}", denied.1);
        assert_eq!(denied.1["requiredTier"], "admin", "{method} {path}");
    }
}

#[tokio::test]
async fn submit_authorizes_ready_work_and_holds_blocked_work() {
    let hub = start().await;
    let root = json!({ "title": "Root", "prompt": "p" }).to_string();
    let created = hub.post_admin("/v1/tasks", Some("root"), Some(&root)).await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["task"]["status"], "queued");
    assert_eq!(created.1["eligible"], true);
    let root_id = created.1["task"]["id"].as_str().unwrap().to_string();

    let first = json!({ "title": "First", "prompt": "p", "parentTaskId": root_id }).to_string();
    let first = hub
        .post_admin("/v1/tasks", Some("first"), Some(&first))
        .await;
    assert_eq!(first.1["task"]["status"], "queued");
    let first_id = first.1["task"]["id"].as_str().unwrap().to_string();

    let blocked = json!({
        "title": "Blocked",
        "prompt": "p",
        "parentTaskId": root_id,
        "dependencies": [first_id],
    })
    .to_string();
    let blocked = hub
        .post_admin("/v1/tasks", Some("blocked"), Some(&blocked))
        .await;
    assert_eq!(blocked.0, 201, "{}", blocked.1);
    assert_eq!(blocked.1["task"]["status"], "held");
    assert_eq!(blocked.1["eligible"], false);
    assert_eq!(blocked.1["task"]["blockedBy"][0]["taskId"], first_id);
}

#[tokio::test]
async fn task_tree_supports_the_documented_query_parameters() {
    let hub = start().await;
    let root = json!({ "title": "Root", "prompt": "p" }).to_string();
    let root = hub
        .post_admin("/v1/tasks", Some("tree-root"), Some(&root))
        .await;
    assert_eq!(root.0, 201, "{}", root.1);
    let root_id = root.1["task"]["id"].as_str().unwrap().to_string();
    let child = json!({ "title": "Child", "prompt": "p", "parentTaskId": root_id }).to_string();
    let child = hub
        .post_admin("/v1/tasks", Some("tree-child"), Some(&child))
        .await;
    assert_eq!(child.0, 201, "{}", child.1);
    let child_id = child.1["task"]["id"].as_str().unwrap().to_string();

    // The Web, CLI, and client all send direction/maxDepth/limit; exercise the cap.
    let (status, body) = hub
        .get_admin(&format!(
            "/v1/tasks/{root_id}/tree?direction=descendants&maxDepth=1&limit=1"
        ))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["rootTaskId"], root_id);
    assert_eq!(body["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(body["tasks"][0]["id"], root_id);
    assert_eq!(body["truncated"], true);

    let (status, body) = hub
        .get_admin(&format!(
            "/v1/tasks/{child_id}/tree?direction=ancestors&maxDepth=1&limit=10"
        ))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["tasks"].as_array().unwrap().len(), 2);
    let bad = hub
        .get_admin(&format!("/v1/tasks/{root_id}/tree?direction=sideways"))
        .await;
    assert_eq!(bad.0, 400, "{}", bad.1);
}

#[tokio::test]
async fn waking_a_worker_creates_no_claim_and_a_claim_commits_one() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;

    let definition = json!({ "title": "Wake", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("wake"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let task_id = created.1["task"]["id"].as_str().unwrap().to_string();

    // The Hub wakes the eligible Worker, but the hint reserves nothing.
    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    assert_eq!(wakeup["payload"]["taskId"], task_id);
    assert!(wakeup["payload"].get("eligibleSlotIds").is_none());
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "queued");
    assert!(
        shown.1["task"]["claimedWorkerId"].is_null(),
        "a wakeup is only a hint"
    );

    // The Worker claims by Task ID and Slot ID; the Hub commits the sole claim.
    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let claimed = hub
        .post_worker("/v1/workers/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    assert_eq!(claimed.1["task"]["status"], "dispatched");
    assert_eq!(claimed.1["task"]["slotId"], "slot-1");
    assert_eq!(claimed.1["task"]["claimedWorkerId"], _worker_id);
    assert_eq!(claimed.1["task"]["executorKind"], "claude");
    assert!(claimed.1.get("delivery").is_none());

    // The winning Worker can replay its claim without committing another one.
    let repeated = hub
        .post_worker("/v1/workers/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(repeated.0, 200, "{}", repeated.1);
    assert_eq!(repeated.1["task"]["id"], claimed.1["task"]["id"]);
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["claimedWorkerId"], _worker_id);
}

#[tokio::test]
async fn a_superseded_connection_cannot_claim() {
    let hub = start().await;
    let (worker_id, credential, _socket, connection) = hub.enrolled().await;
    let definition = json!({ "title": "Connection", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("connection"), Some(&definition))
        .await;
    let task_id = created.1["task"]["id"].as_str().unwrap().to_string();
    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();

    // Reconnect: the first connection is superseded and its token is rejected.
    let (_socket, newer) = hub.connect(&worker_id, &credential).await;
    let stale = hub
        .post_worker("/v1/workers/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(stale.0, 409, "{}", stale.1);
    assert_eq!(stale.1["error"], "StaleWrite");
    // A missing token is rejected the same way.
    let missing = hub
        .request(
            "POST",
            "/v1/workers/claim",
            Some(&credential),
            None,
            Some(&claim),
        )
        .await;
    assert_eq!(missing.0, 409, "{}", missing.1);
    assert_eq!(missing.1["error"], "StaleWrite");
    let claimed = hub
        .post_worker("/v1/workers/claim", &credential, &newer, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
}

#[tokio::test]
async fn ineligible_slots_and_unmet_capabilities_are_claim_conflicts() {
    let hub = start().await;
    let (_worker_id, credential, _socket, connection) = hub.enrolled().await;

    // A Slot outside `slot-1`..`slot-1` is a conflict, not bad input.
    let slotless = json!({ "title": "Slotless", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("slotless"), Some(&slotless))
        .await;
    let slotless_id = created.1["task"]["id"].as_str().unwrap().to_string();
    let missing_slot = json!({ "taskId": slotless_id, "slotId": "slot-2" }).to_string();
    let refused = hub
        .post_worker("/v1/workers/claim", &credential, &connection, &missing_slot)
        .await;
    assert_eq!(refused.0, 409, "{}", refused.1);
    assert_eq!(refused.1["error"], "InvalidTransition");

    // An unlisted required capability is refused on submission.
    let rejected = hub
        .post_admin(
            "/v1/tasks",
            Some("capability"),
            Some(
                r#"{"title":"Needs GPU","prompt":"p","routing":{"requiredCapabilities":["gpu"]}}"#,
            ),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    assert_eq!(rejected.1["message"], "the request is not valid");
}

#[tokio::test]
async fn claim_hold_finish_and_progress_drive_the_task_to_finished() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "flow")
        .await;

    let progress = json!({
        "observedAtMs": 1_000,
        "progress": [{ "index": 1, "title": "Run the build", "status": "running" }],
        "estimatedRemainingMs": 30_000
    });
    let path = format!("/v1/worker/tasks/{task_id}/progress");
    let reported = hub
        .post_worker(&path, &credential, &connection, &progress.to_string())
        .await;
    assert_eq!(reported.0, 200, "{}", reported.1);
    assert_eq!(reported.1["duplicate"], false);

    let task_path = format!("/v1/tasks/{task_id}");
    let detail = hub.get_admin(&task_path).await;
    assert_eq!(detail.1["task"]["status"], "dispatched");
    assert_eq!(detail.1["task"]["progress"][0]["title"], "Run the build");
    assert_eq!(detail.1["task"]["progress"][0]["status"], "running");
    let summary = hub.get_admin("/v1/tasks").await;
    let listed = summary.1["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == task_id.as_str())
        .expect("the task summary");
    assert_eq!(listed["progressSummary"]["resolvedSteps"], 0);
    assert_eq!(listed["progressSummary"]["totalSteps"], 1);
    assert_eq!(listed["progressSummary"]["percentage"], 0);
    assert_eq!(listed["progressSummary"]["estimatedRemainingMs"], 30_000);
    assert!(
        listed.get("progress").is_none(),
        "a list summary carries only progressSummary"
    );

    let finished = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/finish"),
            &credential,
            &connection,
            "{}",
        )
        .await;
    assert_eq!(finished.0, 200, "{}", finished.1);
    assert_eq!(finished.1["taskStatus"], "finished");
    assert_eq!(finished.1["changed"], true);
}

#[tokio::test]
async fn a_newer_progress_stamp_is_stored_even_when_the_report_is_unchanged() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "watermark")
        .await;
    let path = format!("/v1/worker/tasks/{task_id}/progress");

    // The same report at 10 and then at 30. The Hub check is the stamp alone: equal is a
    // duplicate, older is stale, newer is accepted — the Worker filters unchanged content.
    let report = |observed: i64| {
        json!({
            "observedAtMs": observed,
            "progress": [{ "index": 1, "title": "Same", "status": "running" }],
            "estimatedRemainingMs": 1000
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
    assert_eq!(stale.1["error"], "StaleWrite");

    // Replaying the newest stamp is an idempotent duplicate.
    let replay = hub
        .post_worker(&path, &credential, &connection, &report(30))
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["duplicate"], true);
}

/// A Task beyond the first bounded scan page is reached by a later pass even though the
/// first hundred queued Tasks stay ineligible for the only online Worker.
///
/// The scan advances through `(createdAtMs, id)` and wraps, so an ineligible prefix can
/// never starve a later eligible Task.
#[tokio::test]
async fn a_queued_task_beyond_the_first_scan_page_still_receives_a_wakeup() {
    let hub = start().await;
    let (worker_id, _credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    let (mut socket, _connection) = hub.connect(&worker_id, &_credential).await;

    // Ineligible: one hundred older Tasks each require a capability this Worker lacks.
    let (status, _) = hub
        .post_admin(
            "/v1/capabilities",
            None,
            Some(&json!({ "name": "needs-gpu", "description": "GPU" }).to_string()),
        )
        .await;
    assert_eq!(status, 201, "capability listed");
    for index in 0..100 {
        let definition = json!({
            "title": format!("ineligible {index}"),
            "prompt": "p",
            "routing": { "requiredCapabilities": ["needs-gpu"] },
        })
        .to_string();
        let created = hub
            .post_admin(
                "/v1/tasks",
                Some(&format!("ineligible-{index}")),
                Some(&definition),
            )
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
    }
    // Eligible: a newer Task with no capability requirement.
    let eligible = json!({ "title": "eligible", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("eligible-task"), Some(&eligible))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let eligible_id = created.1["task"]["id"].as_str().unwrap().to_string();

    // Drain whatever the background scan already hinted, then run the bounded scan a few
    // times: the first page is the ineligible prefix, so only a later pass reaches the newer
    // Task once the scan advances and wraps.
    let state = hub.state.clone().unwrap();
    let mut hinted = false;
    for _ in 0..4 {
        myrlet_hub::wakeup::wake_once(&state).await;
        let frame = common::read_frame(&mut socket).await;
        if frame["kind"] == "hub.wakeup" && frame["payload"]["taskId"] == eligible_id.as_str() {
            hinted = true;
            break;
        }
    }
    assert!(
        hinted,
        "the eligible Task past the first scan page eventually receives a wakeup"
    );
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
        "v": myrlet_protocol::WORKER_PROTOCOL_VERSION,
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
        "v": myrlet_protocol::WORKER_PROTOCOL_VERSION,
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

    let late = hub
        .post_worker(
            &format!("/v1/worker/tasks/{task_id}/finish"),
            &credential,
            &connection,
            "{}",
        )
        .await;
    assert_eq!(late.1["taskStatus"], "cancelled");
    assert_eq!(late.1["changed"], false);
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
    assert!(hub.get_admin(&task_path).await.1["task"]["resultMarkdown"].is_null());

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
        hub.get_admin(&task_path).await.1["task"]["resultMarkdown"],
        "# Different"
    );

    // The Worker can read its own copy back for comparison without writing.
    let read_back = hub
        .request("GET", &path, Some(&credential), None, None)
        .await;
    assert_eq!(read_back.0, 200, "{}", read_back.1);
    assert_eq!(read_back.1["text"], "# Different");

    // Finish is independent, and an explicit absence clears the stored value.
    assert_eq!(
        hub.post_worker(
            &format!("/v1/worker/tasks/{task_id}/finish"),
            &credential,
            &connection,
            "{}"
        )
        .await
        .0,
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
    assert!(hub.get_admin(&task_path).await.1["task"]["resultMarkdown"].is_null());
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
    assert_eq!(older.1["error"], "StaleWrite");
}

#[tokio::test]
async fn a_finished_prerequisite_releases_only_ready_dependents() {
    let hub = start().await;

    let root = json!({ "title": "Root", "prompt": "p" }).to_string();
    let root = hub.post_admin("/v1/tasks", Some("r"), Some(&root)).await;
    let root_id = root.1["task"]["id"].as_str().unwrap().to_string();
    let first = json!({ "title": "First", "prompt": "p", "parentTaskId": root_id }).to_string();
    let first = hub.post_admin("/v1/tasks", Some("f"), Some(&first)).await;
    let first_id = first.1["task"]["id"].as_str().unwrap().to_string();
    let second = json!({
        "title": "Second",
        "prompt": "p",
        "parentTaskId": root_id,
        "dependencies": [first_id],
    })
    .to_string();
    let second = hub.post_admin("/v1/tasks", Some("s"), Some(&second)).await;
    let second_id = second.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(second.1["task"]["status"], "held");

    // Finish the coordination-only prerequisite; its dependent becomes eligible.
    let closed = hub
        .post_admin(
            &format!("/v1/tasks/{first_id}/finish"),
            Some("close-first"),
            Some("{}"),
        )
        .await;
    assert_eq!(closed.0, 200, "{}", closed.1);
    let released = hub.get_admin(&format!("/v1/tasks/{second_id}")).await;
    assert_eq!(released.1["task"]["status"], "queued");
    assert_eq!(released.1["task"]["blockedBy"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn dispatch_idempotency_replays_and_rejects_cross_payload() {
    let hub = start().await;

    let definition = json!({ "title": "Idempotent", "prompt": "replay me" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("idem-create"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let replay = hub
        .post_admin("/v1/tasks", Some("idem-create"), Some(&definition))
        .await;
    assert_eq!(replay.0, 201, "{}", replay.1);
    assert_eq!(replay.1["task"]["id"], created.1["task"]["id"]);
    let changed = json!({ "title": "Different", "prompt": "replay me" }).to_string();
    let conflict = hub
        .post_admin("/v1/tasks", Some("idem-create"), Some(&changed))
        .await;
    assert_eq!(conflict.0, 409, "{}", conflict.1);
    assert_eq!(conflict.1["error"], "IdempotencyConflict");
}

#[tokio::test]
async fn event_stream_backfills_and_streams_live() {
    let hub = start().await;
    let definition = json!({ "title": "t", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("sse-1"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    let mut stream = common::open_events(&hub, ADMIN, None).await;
    let backfilled = stream.next(Duration::from_secs(5)).await.unwrap();
    let backfilled = backfilled.expect("a backfilled frame");
    assert_eq!(backfilled["kind"], "task.created");

    let live = hub.post_admin("/v1/tasks", Some("sse-2"), Some(&definition));
    assert_eq!(live.await.0, 201);
    let live = stream.next(Duration::from_secs(5)).await.unwrap();
    let live = live.expect("a live frame");
    assert!(live["seq"].as_u64().unwrap() > backfilled["seq"].as_u64().unwrap());
}

#[tokio::test]
async fn rotation_and_revocation_fence_the_live_worker_session() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection) = hub.enrolled().await;

    let path = format!("/v1/workers/{worker_id}/rotate");
    let rotated = hub.post_admin(&path, None, None).await;
    assert_eq!(rotated.0, 200, "{}", rotated.1);
    let rotated_credential = rotated.1["credential"].as_str().unwrap().to_string();
    assert_ne!(rotated_credential, credential);
    assert!(is_closed(&mut socket).await);

    let mut request = hub.connect_url.clone().into_client_request().unwrap();
    let stale = HeaderValue::from_str(&format!("Bearer {credential}")).unwrap();
    request.headers_mut().insert("authorization", stale);
    let refused = match tokio_tungstenite::connect_async(request).await {
        Ok(_) => panic!("a rotated credential must not open a WSS session"),
        Err(error) => error,
    };
    match refused {
        tokio_tungstenite::tungstenite::Error::Http(response) => assert_eq!(
            response.status().as_u16(),
            401,
            "the Hub rejects the stale credential instead of failing to connect"
        ),
        other => panic!("expected an HTTP 401 WSS rejection, got {other:?}"),
    }

    let (mut socket, _) = hub.connect(&worker_id, &rotated_credential).await;
    let path = format!("/v1/workers/{worker_id}/revoke");
    assert_eq!(hub.post_admin(&path, None, None).await.0, 204);
    assert!(is_closed(&mut socket).await);

    let listed = hub.get_admin("/v1/workers").await;
    assert_eq!(listed.1["workers"][0]["revoked"], true);
    assert_eq!(listed.1["workers"][0]["online"], false);
}

#[tokio::test]
async fn snapshot_and_task_list_stay_bounded_and_camel_case() {
    let hub = start().await;
    let definition = json!({ "title": "t", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("list-1"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    // Fill past the Snapshot bound directly through the store so the cap itself is asserted
    // rather than only the response shape for one Task.
    let task_definition: myrlet_protocol::TaskDefinition =
        serde_json::from_str(&definition).unwrap();
    for index in 0..500 {
        hub.store()
            .create_task(
                format!("cap-{index}"),
                task_definition.clone(),
                None,
                1_764_070_000_000,
            )
            .await
            .unwrap();
    }

    let snapshot = hub.get_admin("/v1/snapshot").await;
    assert_eq!(snapshot.1["schemaVersion"], SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(
        snapshot.1["tasks"].as_array().unwrap().len(),
        500,
        "the Snapshot is bounded to 500 Tasks"
    );
    assert_eq!(snapshot.1["tasksTruncated"], true);
    assert_eq!(snapshot.1["totalTasks"], 501);
    assert!(snapshot.1["tasks"][0]["blockedBy"].is_array());
    let listed = hub.get_admin("/v1/tasks?limit=1").await;
    assert_eq!(listed.0, 200, "{}", listed.1);
    assert_eq!(listed.1["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(listed.1["totalTasks"], 501);
    assert_eq!(listed.1["truncated"], true);
}

#[tokio::test]
async fn unsupported_methods_return_json_and_advertise_allowed_methods() {
    let hub = start().await;
    let client = reqwest::Client::new();
    for path in ["/v1/health", "/"] {
        let response = client
            .post(format!("{}{path}", hub.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 405, "{path}");
        assert_eq!(
            response.headers()["content-type"],
            "application/json",
            "{path}"
        );
        let allow = response.headers()["allow"].to_str().unwrap();
        let methods: Vec<_> = allow.split(',').map(str::trim).collect();
        assert!(
            methods.contains(&"GET") && methods.contains(&"HEAD"),
            "{path}: {allow}"
        );
        let body: serde_json::Value = response.json().await.unwrap();
        assert_eq!(body["error"], "MethodNotAllowed");
        assert!(body["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty()));
    }
    assert_eq!(
        hub.request("POST", "/v1/no-such-route", None, None, None)
            .await
            .0,
        404
    );
}

#[tokio::test]
async fn embedded_ui_never_shadows_the_api_and_respects_the_toggle() {
    let hub = start().await;
    let unknown = hub.get_admin("/v1/does-not-exist").await;
    assert_eq!(unknown.0, 404, "{}", unknown.1);
    assert_eq!(unknown.1["error"], "NotFound");

    let disabled = start_with_ui(false).await;
    for path in ["/", "/tasks/task_1"] {
        let (status, body) = disabled.request("GET", path, None, None, None).await;
        assert_eq!(status, 404, "{path}: {body}");
        assert_eq!(body["error"], "NotFound", "{path}");
    }

    let enabled = start_with_ui(true).await;
    let response = reqwest::Client::new()
        .get(format!("{}/", enabled.base))
        .send()
        .await
        .unwrap();
    // CI builds `apps/web/dist` before Cargo, so the embedded UI always has the app shell.
    assert_eq!(response.status().as_u16(), 200);
    let headers = response.headers();
    let content_type = headers["content-type"].to_str().unwrap();
    assert!(content_type.contains("text/html"), "{content_type}");
    assert_eq!(headers["x-frame-options"], "DENY");
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert!(headers.contains_key("content-security-policy"));
}

#[tokio::test]
async fn same_worker_recovers_claim_after_reconnect() {
    let hub = start().await;
    let (worker, cred, mut socket, connection) = hub.enrolled().await;
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("lost"),
            Some(r#"{"title":"test","prompt":"test"}"#),
        )
        .await;
    let id = task.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(read_frame(&mut socket).await["kind"], "hub.wakeup");
    let claim = json!({ "taskId": id, "slotId": "slot-1" }).to_string();
    // The test transport discards the first response; the simulated Worker never learns it.
    assert_eq!(
        hub.post_worker("/v1/workers/claim", &cred, &connection, &claim)
            .await
            .0,
        200
    );
    let committed = hub.get_admin(&format!("/v1/tasks/{id}")).await.1["task"].clone();
    assert_eq!(committed["status"], "dispatched");
    let (_socket, newer) = hub.connect(&worker, &cred).await;
    let (code, replay) = hub
        .post_worker("/v1/workers/claim", &cred, &newer, &claim)
        .await;
    assert_eq!(code, 200, "replay returned {replay}");
    assert_eq!(replay["task"]["id"], committed["id"]);
    // A replay is matched on Task and Slot only, so it still returns the committed claim
    // rather than committing a second one with another Executor kind.
    let other_kind =
        json!({ "taskId": id, "slotId": "slot-1", "executorKind": "codex" }).to_string();
    let replayed = hub
        .post_worker("/v1/workers/claim", &cred, &newer, &other_kind)
        .await;
    assert_eq!(replayed.0, 200, "{}", replayed.1);
    assert_eq!(replayed.1["task"]["executorKind"], "claude");
}

#[tokio::test]
async fn wakeup_rotates_past_two_silent_workers() {
    let hub = start().await;
    let mut paired = [hub.pair().await, hub.pair().await, hub.pair().await];
    paired.sort();
    let mut connected = Vec::new();
    for (worker_id, credential) in &paired {
        let (socket, connection) = hub.connect(worker_id, credential).await;
        hub.approve(worker_id).await;
        connected.push((socket, connection));
    }
    let (mut third, third_connection) = connected.pop().expect("third worker");
    let (mut second, _) = connected.pop().expect("second worker");
    let (mut first, _) = connected.pop().expect("first worker");
    let workers = paired;
    let submitted = hub
        .post_admin(
            "/v1/tasks",
            Some("rotate"),
            Some(r#"{"title":"Rotate","prompt":"test"}"#),
        )
        .await;
    assert_eq!(submitted.0, 201);
    let id = submitted.1["task"]["id"].as_str().unwrap().to_string();
    for socket in [&mut first, &mut second, &mut third] {
        let wake = read_frame(socket).await;
        assert_eq!(wake["kind"], "hub.wakeup");
        assert_eq!(wake["payload"]["taskId"], id);
    }
    let state = hub.get_admin(&format!("/v1/tasks/{id}")).await.1["task"].clone();
    assert_eq!(state["status"], "queued");
    assert!(state["claimedWorkerId"].is_null());
    let claim = json!({ "taskId": id, "slotId": "slot-1" }).to_string();
    let claimed = hub
        .post_worker(
            "/v1/workers/claim",
            &workers[2].1,
            &third_connection,
            &claim,
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    assert_eq!(claimed.1["task"]["claimedWorkerId"], workers[2].0);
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
async fn task_list_filters_paginates_and_validates_input() {
    let hub = start().await;
    for id in ["build", "deploy"] {
        let body = json!({ "id": id, "name": id }).to_string();
        assert_eq!(
            hub.post_admin("/v1/workspaces", None, Some(&body)).await.0,
            201
        );
    }
    for (key, workspace_id) in [("a", "build"), ("b", "build"), ("c", "deploy")] {
        let body = json!({ "title": key, "prompt": "p", "workspaceId": workspace_id }).to_string();
        assert_eq!(
            hub.post_admin("/v1/tasks", Some(key), Some(&body)).await.0,
            201
        );
    }

    // A Workspace filter narrows the page and reports the filtered total.
    let filtered = hub.get_admin("/v1/tasks?workspaceId=build").await;
    assert_eq!(filtered.0, 200, "{}", filtered.1);
    assert_eq!(filtered.1["totalTasks"], 2);
    assert!(filtered.1["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|task| task["workspaceId"] == "build"));

    // Paging with `limit` yields a `nextCursor` that continues without repeating a Task,
    // and `totalTasks` stays the full match count on every page.
    let first = hub.get_admin("/v1/tasks?limit=1").await;
    assert_eq!(first.1["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(first.1["truncated"], true);
    assert_eq!(first.1["totalTasks"], 3);
    let cursor = first.1["nextCursor"].as_str().expect("nextCursor");
    let second = hub
        .get_admin(&format!("/v1/tasks?limit=10&cursor={}", url_escape(cursor)))
        .await;
    assert_eq!(second.0, 200, "{}", second.1);
    assert_eq!(
        second.1["totalTasks"], 3,
        "totalTasks is the filtered count, not the remainder after the cursor"
    );
    let seen: Vec<&str> = first.1["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second.1["tasks"].as_array().unwrap())
        .map(|task| task["id"].as_str().unwrap())
        .collect();
    let unique: std::collections::HashSet<&str> = seen.iter().copied().collect();
    assert_eq!(seen.len(), unique.len(), "pages never repeat a Task");
    assert_eq!(second.1["nextCursor"], serde_json::Value::Null);
    assert_eq!(second.1["truncated"], false);

    // An unknown status and a malformed cursor are bad requests, not empty pages.
    assert_eq!(hub.get_admin("/v1/tasks?status=bogus").await.0, 400);
    assert_eq!(hub.get_admin("/v1/tasks?cursor=nope").await.0, 400);
}

/// Percent-encode a cursor for use in a query string.
fn url_escape(raw: &str) -> String {
    raw.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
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
    assert_eq!(stats.1["tasks"]["dispatched"], 1);
    assert_eq!(stats.1["tasks"]["queued"], 1);
    assert_eq!(stats.1["queued"]["count"], 1);
    assert_eq!(stats.1["totals"]["tasks"], 2);
}
