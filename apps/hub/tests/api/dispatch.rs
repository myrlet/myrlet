#![allow(unused_imports)]

use crate::common::{self, *};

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
        "dependencies": [{"taskId": first_id}],
    })
    .to_string();
    let blocked = hub
        .post_admin("/v1/tasks", Some("blocked"), Some(&blocked))
        .await;
    assert_eq!(blocked.0, 201, "{}", blocked.1);
    assert_eq!(blocked.1["task"]["status"], "held");
    assert_eq!(blocked.1["eligible"], false);
    assert!(blocked.1["task"].get("blockedBy").is_none());
    let id = blocked.1["task"]["id"].as_str().unwrap();
    let shown = hub.get_admin(&format!("/v1/tasks/{id}")).await;
    assert_eq!(shown.1["task"]["blockedBy"][0]["taskId"], first_id);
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
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    assert_eq!(claimed.1["taskId"], task_id);
    assert!(claimed.1["task"].get("deliverable").is_none());
    assert_eq!(claimed.1["slotId"], "slot-1");
    assert_eq!(claimed.1["context"]["workerId"], _worker_id);
    assert_eq!(claimed.1["executorKind"], "claude");
    assert!(claimed.1.get("delivery").is_none());

    // The winning Worker can replay its claim without committing another one.
    let repeated = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(repeated.0, 200, "{}", repeated.1);
    assert_eq!(repeated.1, claimed.1);
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["claimedWorkerId"], _worker_id);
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
        .post_worker("/v1/worker/claim", &credential, &connection, &missing_slot)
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
    assert_eq!(
        rejected.1["message"],
        "requiredCapabilities entry \"gpu\" is not a listed capability"
    );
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

    // The background loop owns the bounded scan: a page holding only the ineligible prefix
    // sends nothing, so the newer Task's hint arrives only once the scan advances or wraps.
    let mut hinted = false;
    for _ in 0..4 {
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
        "dependencies": [{"taskId": first_id}],
    })
    .to_string();
    let second = hub.post_admin("/v1/tasks", Some("s"), Some(&second)).await;
    let second_id = second.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(second.1["task"]["status"], "held");

    let (_, credential, _socket, connection) = hub.enrolled().await;
    let claim = json!({"taskId": first_id,"slotId":"slot-1"}).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200);
    // A definite no-launch: `Rejected` (no Round) then `Finish` moves the Task to `finished`.
    for (seq, event) in [
        (1u64, json!({ "kind": "rejected" })),
        (2u64, json!({ "kind": "finish" })),
    ] {
        let body = json!({ "seq": seq, "observedAtMs": seq as i64, "event": event });
        let reported = hub
            .post_worker(
                &format!("/v1/worker/tasks/{first_id}/lifecycle"),
                &credential,
                &connection,
                &body.to_string(),
            )
            .await;
        assert_eq!(reported.0, 200, "{}", reported.1);
    }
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
        .post_worker("/v1/worker/claim", &workers[2].1, &third_connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    assert_eq!(claimed.1["context"]["workerId"], workers[2].0);
}
