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

#[tokio::test]
async fn a_claim_for_a_busy_slot_returns_slot_occupied() {
    let hub = start().await;
    let (_worker_id, credential, _socket, connection) = hub.enrolled().await;
    let first = queued_task(&hub, "busy-first", "Busy first").await;
    let second = queued_task(&hub, "busy-second", "Busy second").await;

    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&first),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);

    let busy = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&second),
        )
        .await;
    assert_eq!(busy.0, 409, "{}", busy.1);
    assert_eq!(busy.1["error"], "SlotOccupied");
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
async fn multi_dependency_release_tracks_each_declared_condition() {
    let hub = start().await;
    let (_worker_id, credential, _socket, connection) = hub.enrolled().await;

    let idle_prereq = hub
        .post_admin(
            "/v1/tasks",
            Some("idle-prereq"),
            Some(
                &json!({
                    "title": "Idle prereq",
                    "prompt": "p",
                    "execution": { "completionPolicy": "manual" },
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(idle_prereq.0, 201, "{}", idle_prereq.1);
    let idle_prereq_id = idle_prereq.1["task"]["id"].as_str().unwrap().to_string();

    let finished_prereq = hub
        .post_admin(
            "/v1/tasks",
            Some("finished-prereq"),
            Some(&json!({ "title": "Finished prereq", "prompt": "p" }).to_string()),
        )
        .await;
    assert_eq!(finished_prereq.0, 201, "{}", finished_prereq.1);
    let finished_prereq_id = finished_prereq.1["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let ready_dependent = hub
        .post_admin(
            "/v1/tasks",
            Some("ready-dependent"),
            Some(
                &json!({
                    "title": "Ready dependent",
                    "prompt": "p",
                    "dependencies": [{ "taskId": finished_prereq_id }],
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(ready_dependent.0, 201, "{}", ready_dependent.1);
    assert_eq!(ready_dependent.1["task"]["status"], "held");
    assert_eq!(ready_dependent.1["eligible"], false);
    let ready_dependent_id = ready_dependent.1["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let mixed_dependent = hub
        .post_admin(
            "/v1/tasks",
            Some("mixed-dependent"),
            Some(
                &json!({
                    "title": "Mixed dependent",
                    "prompt": "p",
                    "dependencies": [
                        { "taskId": finished_prereq_id, "condition": "finished" },
                        { "taskId": idle_prereq_id, "condition": "idle" },
                    ],
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(mixed_dependent.0, 201, "{}", mixed_dependent.1);
    assert_eq!(mixed_dependent.1["task"]["status"], "held");
    assert_eq!(mixed_dependent.1["eligible"], false);
    let mixed_dependent_id = mixed_dependent.1["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let initial = hub
        .get_admin(&format!("/v1/tasks/{mixed_dependent_id}"))
        .await;
    assert_eq!(initial.0, 200, "{}", initial.1);
    assert_eq!(initial.1["task"]["status"], "held");
    let mut blockers: Vec<(&str, &str, &str)> = initial.1["task"]["blockedBy"]
        .as_array()
        .unwrap()
        .iter()
        .map(|block| {
            (
                block["taskId"].as_str().unwrap(),
                block["status"].as_str().unwrap(),
                block["condition"].as_str().unwrap(),
            )
        })
        .collect();
    blockers.sort();
    let mut expected_blockers = vec![
        (idle_prereq_id.as_str(), "queued", "idle"),
        (finished_prereq_id.as_str(), "queued", "finished"),
    ];
    expected_blockers.sort();
    assert_eq!(blockers, expected_blockers);
    let eligibility = hub
        .get_admin(&format!("/v1/tasks/{mixed_dependent_id}/eligibility"))
        .await;
    assert_eq!(eligibility.0, 200, "{}", eligibility.1);
    assert_eq!(eligibility.1["claimable"], false);
    assert_eq!(eligibility.1["blockedBy"].as_array().unwrap().len(), 2);

    // Finish the `finished` prerequisite: only the dependent whose conditions all hold moves.
    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&finished_prereq_id),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    for (seq, event) in [
        (1u64, json!({ "kind": "begin", "roundNumber": 1 })),
        (
            2u64,
            json!({ "kind": "settle", "roundNumber": 1, "reason": "closed" }),
        ),
        (3u64, json!({ "kind": "finish" })),
    ] {
        let reported = hub
            .post_worker(
                &format!("/v1/worker/tasks/{finished_prereq_id}/lifecycle"),
                &credential,
                &connection,
                &json!({ "seq": seq, "observedAtMs": seq as i64, "event": event }).to_string(),
            )
            .await;
        assert_eq!(reported.0, 200, "{}", reported.1);
    }
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{finished_prereq_id}"))
            .await
            .1["task"]["status"],
        "finished"
    );
    let released = hub
        .get_admin(&format!("/v1/tasks/{ready_dependent_id}"))
        .await;
    assert_eq!(released.1["task"]["status"], "queued");
    assert_eq!(released.1["task"]["blockedBy"], json!([]));

    let waiting = hub
        .get_admin(&format!("/v1/tasks/{mixed_dependent_id}"))
        .await;
    assert_eq!(waiting.1["task"]["status"], "held");
    assert_eq!(
        waiting.1["task"]["blockedBy"],
        json!([{ "taskId": idle_prereq_id, "status": "queued", "condition": "idle" }])
    );

    // A durable idle Round on the idle prerequisite releases the remaining dependent.
    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&idle_prereq_id),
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
                &format!("/v1/worker/tasks/{idle_prereq_id}/lifecycle"),
                &credential,
                &connection,
                &json!({ "seq": seq, "observedAtMs": seq as i64, "event": event }).to_string(),
            )
            .await;
        assert_eq!(reported.0, 200, "{}", reported.1);
    }
    let promoted = hub
        .get_admin(&format!("/v1/tasks/{mixed_dependent_id}"))
        .await;
    assert_eq!(promoted.1["task"]["status"], "queued");
    assert_eq!(promoted.1["task"]["blockedBy"], json!([]));
}

#[tokio::test]
async fn dependency_edits_reject_cycles_self_references_and_non_siblings() {
    let hub = start().await;
    let root = queued_task(&hub, "root-1", "Root 1").await;
    let other_root = queued_task(&hub, "root-2", "Root 2").await;
    let a = child_task(&hub, "a", &root).await;
    let b = child_task(&hub, "b", &root).await;
    let c = child_task(&hub, "c", &root).await;
    let other_child = child_task(&hub, "other-child", &other_root).await;

    // Build the chain b -> a and c -> b.
    for (key, task_id, dependency) in [
        ("dep-b", b.as_str(), a.as_str()),
        ("dep-c", c.as_str(), b.as_str()),
    ] {
        let update = hub
            .request(
                "PATCH",
                &format!("/v1/tasks/{task_id}"),
                Some(ADMIN),
                Some(key),
                Some(&json!({ "dependencies": [{ "taskId": dependency }] }).to_string()),
            )
            .await;
        assert_eq!(update.0, 200, "{}", update.1);
        assert_eq!(update.1["status"], "held");
    }

    // a depending on c would close a three-node cycle and must not mutate a.
    let cycle = hub
        .request(
            "PATCH",
            &format!("/v1/tasks/{a}"),
            Some(ADMIN),
            Some("dep-a-cycle"),
            Some(&json!({ "dependencies": [{ "taskId": c }] }).to_string()),
        )
        .await;
    assert_eq!(cycle.0, 400, "{}", cycle.1);
    assert_eq!(cycle.1["error"], "InvalidInput");
    assert_eq!(cycle.1["message"], "dependencies must not form a cycle");
    let unchanged = hub.get_admin(&format!("/v1/tasks/{a}")).await;
    assert_eq!(unchanged.1["task"]["status"], "queued");
    assert_eq!(unchanged.1["task"]["task"]["dependencies"], json!([]));

    // Self-reference and cross-parent dependencies are refused on edit and submission.
    let self_reference = hub
        .request(
            "PATCH",
            &format!("/v1/tasks/{a}"),
            Some(ADMIN),
            Some("dep-a-self"),
            Some(&json!({ "dependencies": [{ "taskId": a }] }).to_string()),
        )
        .await;
    assert_eq!(self_reference.0, 400, "{}", self_reference.1);
    assert_eq!(
        self_reference.1["message"],
        "a task cannot depend on itself"
    );
    let non_sibling = hub
        .request(
            "PATCH",
            &format!("/v1/tasks/{a}"),
            Some(ADMIN),
            Some("dep-a-other-child"),
            Some(&json!({ "dependencies": [{ "taskId": other_child }] }).to_string()),
        )
        .await;
    assert_eq!(non_sibling.0, 400, "{}", non_sibling.1);
    assert_eq!(non_sibling.1["message"], "dependencies must be siblings");
    let parent_on_child = hub
        .request(
            "PATCH",
            &format!("/v1/tasks/{root}"),
            Some(ADMIN),
            Some("dep-root-child"),
            Some(&json!({ "dependencies": [{ "taskId": a }] }).to_string()),
        )
        .await;
    assert_eq!(parent_on_child.0, 400, "{}", parent_on_child.1);
    assert_eq!(
        parent_on_child.1["message"],
        "dependencies must be siblings"
    );
    let new_cross_parent = hub
        .post_admin(
            "/v1/tasks",
            Some("cross-parent"),
            Some(
                &json!({
                    "title": "Cross parent",
                    "prompt": "p",
                    "parentTaskId": other_root,
                    "dependencies": [{ "taskId": a }],
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(new_cross_parent.0, 400, "{}", new_cross_parent.1);
    assert_eq!(
        new_cross_parent.1["message"],
        "dependencies must be siblings"
    );

    // A Bundle cycle resolved through @handles is rejected before any Task is written.
    let bundle = hub
        .post_admin(
            "/v1/task-bundles/import",
            Some("bundle-cycle"),
            Some(
                &json!({
                    "tasks": [
                        { "clientRef": "x", "handle": "x", "title": "X", "prompt": "p",
                          "dependencies": [{ "taskId": "@z" }] },
                        { "clientRef": "y", "handle": "y", "title": "Y", "prompt": "p",
                          "dependencies": [{ "taskId": "@x" }] },
                        { "clientRef": "z", "handle": "z", "title": "Z", "prompt": "p",
                          "dependencies": [{ "taskId": "@y" }] }
                    ]
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(bundle.0, 400, "{}", bundle.1);
    assert_eq!(bundle.1["error"], "InvalidInput");
    assert!(
        bundle.1["message"]
            .as_str()
            .unwrap()
            .contains("dependency cycle"),
        "{}",
        bundle.1
    );
    let listed = hub.get_admin("/v1/tasks?limit=200").await;
    assert_eq!(listed.1["totalTasks"], 6);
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

/// Claim order is `priority DESC, created_at_ms ASC, id ASC`: `high` before `normal` before
/// `low`, FIFO within one priority, and a `held` high-priority Task with an unsatisfied
/// dependency is never hinted or listed as claimable.
#[tokio::test]
async fn claim_order_is_priority_descending_then_fifo() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;

    // Submitted in arrival order: low, normal, normal, high.
    let mut submitted = Vec::new();
    for (title, priority, rank) in [
        ("low", "low", 0i64),
        ("normal-old", "normal", 1),
        ("normal-new", "normal", 1),
        ("high", "high", 2),
    ] {
        let definition = json!({ "title": title, "prompt": "p", "priority": priority }).to_string();
        let created = hub
            .post_admin("/v1/tasks", Some(title), Some(&definition))
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
        assert_eq!(created.1["task"]["status"], "queued", "{}", created.1);
        let id = created.1["task"]["id"].as_str().unwrap().to_string();
        let read = hub.get_admin(&format!("/v1/tasks/{id}")).await;
        assert_eq!(read.0, 200, "{}", read.1);
        let created_at_ms = read.1["task"]["createdAtMs"].as_i64().unwrap();
        if priority == "normal" {
            assert!(
                read.1["task"]["task"].get("priority").is_none(),
                "the omitted/default priority is not serialized: {}",
                read.1
            );
        } else {
            assert_eq!(read.1["task"]["task"]["priority"], priority);
        }
        submitted.push((rank, created_at_ms, id));
    }
    // A high-priority Task with an unsatisfied dependency stays held and unclaimable.
    let blocked = json!({
        "title": "blocked-high",
        "prompt": "p",
        "priority": "high",
        "dependencies": [{ "taskId": submitted[0].2 }],
    })
    .to_string();
    let blocked = hub
        .post_admin("/v1/tasks", Some("blocked-high"), Some(&blocked))
        .await;
    assert_eq!(blocked.0, 201, "{}", blocked.1);
    assert_eq!(blocked.1["task"]["status"], "held");
    let blocked_id = blocked.1["task"]["id"].as_str().unwrap().to_string();

    submitted.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let expected: Vec<String> = submitted.into_iter().map(|(_, _, id)| id).collect();

    // The Worker reports its inventory on connect; both the wakeup scan and the Admin
    // claimable projection follow the same order and exclude the held Task.
    let inventory = json!({
        "slots": 4,
        "capabilities": ["shell"],
        "executors": [{"kind": "claude", "models": []}],
    });
    let (mut socket, connection) = hub
        .connect_with_inventory(&worker_id, &credential, inventory)
        .await;
    let detail = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    let claimable: Vec<String> = detail.1["claimableTaskIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap().to_string())
        .collect();
    assert_eq!(claimable, expected);
    assert!(!claimable.contains(&blocked_id));

    // Each Worker is offered only its authoritative head. Claiming the offered head advances
    // to the next Task in claim order; duplicates of an already-claimed Task are ignored.
    let mut hinted = Vec::new();
    for (index, expected_id) in expected.iter().enumerate() {
        loop {
            let frame = read_frame(&mut socket).await;
            if frame["kind"] != "hub.wakeup" {
                continue;
            }
            let got = frame["payload"]["taskId"].as_str().unwrap().to_string();
            if expected[..index].contains(&got) {
                continue;
            }
            assert_eq!(&got, expected_id, "hint order must follow claim order");
            hinted.push(got);
            break;
        }
        let claim =
            json!({ "taskId": expected_id, "slotId": format!("slot-{}", index + 1) }).to_string();
        let claimed = hub
            .post_worker("/v1/worker/claim", &credential, &connection, &claim)
            .await;
        assert_eq!(claimed.0, 200, "{}", claimed.1);
        if index == 0 {
            // Claiming the first Task leaves the rest in the same relative order.
            let detail = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
            let claimable: Vec<String> = detail.1["claimableTaskIds"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| id.as_str().unwrap().to_string())
                .collect();
            assert_eq!(claimable, expected[1..]);
        }
    }
    assert_eq!(hinted, expected);
}

/// A new high-priority Task that sorts before the wakeup scan's resume cursor rewinds the
/// scan instead of waiting for the sweep to wrap. A marker Task on the second page holds the
/// cursor mid-sweep, and an eligible Task on the third page would be hinted first without
/// the rewind.
#[tokio::test]
async fn a_new_high_priority_task_rewinds_a_mid_sweep_wakeup_scan() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    let (status, _) = hub
        .post_admin(
            "/v1/capabilities",
            None,
            Some(&json!({ "name": "gpu", "description": "GPU" }).to_string()),
        )
        .await;
    assert_eq!(status, 201);

    let ineligible = |title: &str| {
        json!({
            "title": title,
            "prompt": "p",
            "routing": { "requiredCapabilities": ["gpu"] },
        })
        .to_string()
    };
    let eligible = |title: &str| json!({ "title": title, "prompt": "p" }).to_string();

    // Page 1: 100 Tasks this Worker cannot run.
    let mut ids = Vec::new();
    for index in 0..100 {
        let key = format!("gpu-a-{index}");
        let created = hub
            .post_admin("/v1/tasks", Some(&key), Some(&ineligible(&key)))
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
        ids.push(created.1["task"]["id"].as_str().unwrap().to_string());
    }
    // Page 2: an eligible marker followed by 99 more ineligible Tasks.
    let created = hub
        .post_admin("/v1/tasks", Some("marker"), Some(&eligible("marker")))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let marker_id = created.1["task"]["id"].as_str().unwrap().to_string();
    ids.push(marker_id.clone());
    for index in 0..99 {
        let key = format!("gpu-b-{index}");
        let created = hub
            .post_admin("/v1/tasks", Some(&key), Some(&ineligible(&key)))
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
        ids.push(created.1["task"]["id"].as_str().unwrap().to_string());
    }
    // Page 3: one eligible Task that the continued scan would reach first.
    let created = hub
        .post_admin("/v1/tasks", Some("later"), Some(&eligible("later")))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let later_id = created.1["task"]["id"].as_str().unwrap().to_string();
    ids.push(later_id.clone());
    assert_eq!(ids.len(), 201);

    // Pin deterministic arrival order so the scan pages are exactly known.
    let base = 1_700_000_000_000i64;
    let mut sql = String::new();
    for (index, id) in ids.iter().enumerate() {
        sql.push_str(&format!(
            "UPDATE tasks SET created_at_ms = {} WHERE id = '{id}';",
            base + index as i64
        ));
    }
    hub.store().execute_test_sql(sql).await.unwrap();

    let (mut socket, _connection) = hub.connect(&worker_id, &credential).await;

    // Pass 1 scans page 1 (all ineligible); pass 2 scans page 2 and hints the marker, leaving
    // the resume cursor at the end of page 2 with page 3 still unscanned.
    let mut marker_hinted = false;
    for _ in 0..8 {
        let frame = read_frame(&mut socket).await;
        if frame["kind"] == "hub.wakeup" && frame["payload"]["taskId"] == marker_id.as_str() {
            marker_hinted = true;
            break;
        }
    }
    assert!(
        marker_hinted,
        "the marker Task on the second page is hinted"
    );

    // A new eligible high-priority Task sorts before the mid-sweep cursor. The next pass
    // must rewind and hint it instead of continuing onto the eligible Task on page 3.
    let high = hub
        .post_admin(
            "/v1/tasks",
            Some("high-rewind"),
            Some(&json!({ "title": "high-rewind", "prompt": "p", "priority": "high" }).to_string()),
        )
        .await;
    assert_eq!(high.0, 201, "{}", high.1);
    let high_id = high.1["task"]["id"].as_str().unwrap().to_string();

    let next = read_frame(&mut socket).await;
    assert_eq!(next["kind"], "hub.wakeup");
    assert_eq!(
        next["payload"]["taskId"], high_id,
        "the new high-priority Task must be hinted before later Task {later_id}"
    );
}

/// Regression: a 1-slot Worker that already holds an active claim may only be hinted the
/// highest-priority queued Task, never a lower-priority one behind it, so a Slot release
/// cannot accept low after dropping normal. After the release, hints and claims follow the
/// Hub's authoritative `high` -> `normal` -> `low` order.
#[tokio::test]
async fn a_busy_worker_is_not_hinted_lower_priority_tasks_and_releases_in_priority_order() {
    use futures::StreamExt;
    use tokio_tungstenite::tungstenite::Message;

    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;

    let submit = |key: &'static str, title: &'static str, priority: &'static str| {
        let hub = &hub;
        async move {
            let definition =
                json!({ "title": title, "prompt": "p", "priority": priority }).to_string();
            let created = hub
                .post_admin("/v1/tasks", Some(key), Some(&definition))
                .await;
            assert_eq!(created.0, 201, "{}", created.1);
            created.1["task"]["id"].as_str().unwrap().to_string()
        }
    };
    // Queue arrival order is low, normal, high while no Worker is online.
    let low = submit("busy-low", "low", "low").await;
    let normal = submit("busy-normal", "normal", "normal").await;
    let high = submit("busy-high", "high", "high").await;

    hub.approve(&worker_id).await;
    let (mut socket, connection) = hub.connect(&worker_id, &credential).await;

    // The free Worker is offered only its authoritative head, high.
    let first = read_frame(&mut socket).await;
    assert_eq!(first["kind"], "hub.wakeup");
    assert_eq!(first["payload"]["taskId"], high);

    let claim = |task_id: &str| json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim(&high))
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);

    // The one Slot is now held across several wakeup passes. The busy Worker may be
    // re-hinted the head Task, normal, but must never see low while normal is queued.
    let mut busy_hints = Vec::new();
    let busy_deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(2_500);
    loop {
        let remaining = busy_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, socket.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => {
                let frame: Value = serde_json::from_str(text.as_str()).unwrap();
                if frame["kind"] == "hub.wakeup" {
                    busy_hints.push(frame["payload"]["taskId"].as_str().unwrap().to_string());
                }
            }
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(error))) => panic!("socket read failed: {error}"),
            Ok(None) => panic!("socket closed"),
            Err(_) => break,
        }
    }
    assert!(
        busy_hints.iter().all(|id| id == &normal),
        "a busy Worker must not be hinted low while normal is queued: {busy_hints:?}"
    );
    assert!(
        busy_hints.iter().any(|id| id == &normal),
        "the head Task normal is still re-hinted to the busy Worker"
    );

    // A definite no-launch Finish releases the Slot; the next pass must hint the head of
    // the queue, normal, before low.
    for (seq, event) in [
        (1u64, json!({ "kind": "rejected" })),
        (2u64, json!({ "kind": "finish" })),
    ] {
        let body = json!({ "seq": seq, "observedAtMs": seq as i64, "event": event });
        let reported = hub
            .post_worker(
                &format!("/v1/worker/tasks/{high}/lifecycle"),
                &credential,
                &connection,
                &body.to_string(),
            )
            .await;
        assert_eq!(reported.0, 200, "{}", reported.1);
    }

    let mut claims = vec![high.clone()];
    let hint = next_wakeup_task(&mut socket).await;
    assert_eq!(hint, normal, "low must never be hinted ahead of normal");
    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim(&normal),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    claims.push(normal.clone());

    // The same pass also hinted low while normal was still queued; it must not commit
    // while normal holds the Slot, and normal must finish first.
    let busy_low = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim(&low))
        .await;
    assert_eq!(busy_low.0, 409, "{}", busy_low.1);
    loop {
        let hint = next_wakeup_task(&mut socket).await;
        if hint == low {
            break;
        }
        assert_eq!(hint, normal, "unexpected wakeup hint");
    }

    for (seq, event) in [
        (1u64, json!({ "kind": "rejected" })),
        (2u64, json!({ "kind": "finish" })),
    ] {
        let body = json!({ "seq": seq, "observedAtMs": seq as i64, "event": event });
        let reported = hub
            .post_worker(
                &format!("/v1/worker/tasks/{normal}/lifecycle"),
                &credential,
                &connection,
                &body.to_string(),
            )
            .await;
        assert_eq!(reported.0, 200, "{}", reported.1);
    }
    // The released Slot now accepts low, completing the strictly monotonic claim order.
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim(&low))
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    claims.push(low.clone());
    assert_eq!(claims, vec![high, normal, low]);
}

/// Read frames until one names a wakeup Task.
async fn next_wakeup_task(socket: &mut Socket) -> String {
    loop {
        let frame = read_frame(socket).await;
        if frame["kind"] == "hub.wakeup" {
            return frame["payload"]["taskId"].as_str().unwrap().to_string();
        }
    }
}

/// Submit one Task under an explicit parent and return its id.
async fn child_task(hub: &Hub, key: &str, parent: &str) -> String {
    let body = json!({ "title": key, "prompt": "p", "parentTaskId": parent }).to_string();
    let created = hub.post_admin("/v1/tasks", Some(key), Some(&body)).await;
    assert_eq!(created.0, 201, "{key}: {}", created.1);
    created.1["task"]["id"].as_str().unwrap().to_string()
}
