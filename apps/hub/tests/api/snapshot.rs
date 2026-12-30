//! Global Snapshot HTTP contract: page bounds, Space scope, optional Role, and Worker
//! connectivity, draining, and inventory projections.

use crate::common::{self, *};

#[tokio::test]
async fn snapshot_truncates_at_exactly_five_hundred_tasks_and_reports_the_full_total() {
    let hub = start().await;
    let definition: protocol::TaskDefinition =
        serde_json::from_value(json!({ "title": "Bound", "prompt": "p" })).unwrap();
    for index in 0..500 {
        hub.store()
            .create_task(
                format!("snapshot-bound-{index}"),
                definition.clone(),
                store::access::Coordinator::admin(),
                1_764_070_000_000 + i64::from(index),
            )
            .await
            .unwrap();
    }

    let at_bound = hub.get_admin("/v1/snapshot").await;
    assert_eq!(at_bound.0, 200, "{}", at_bound.1);
    assert_eq!(at_bound.1["tasks"].as_array().unwrap().len(), 500);
    assert_eq!(at_bound.1["totalTasks"], 500);
    assert_eq!(at_bound.1["tasksTruncated"], false);
    assert!(at_bound.1.get("schemaVersion").is_none());

    let extra = hub
        .post_admin(
            "/v1/tasks",
            Some("snapshot-over-bound"),
            Some(r#"{"title":"Over","prompt":"p"}"#),
        )
        .await;
    assert_eq!(extra.0, 201, "{}", extra.1);
    let extra_id = extra.1["task"]["id"].as_str().unwrap();

    let truncated = hub.get_admin("/v1/snapshot").await;
    assert_eq!(truncated.0, 200, "{}", truncated.1);
    assert_eq!(truncated.1["tasks"].as_array().unwrap().len(), 500);
    assert_eq!(truncated.1["totalTasks"], 501);
    assert_eq!(truncated.1["tasksTruncated"], true);
    assert_eq!(truncated.1["tasks"][0]["id"], extra_id);
}

#[tokio::test]
async fn snapshot_is_global_across_spaces_and_preserves_a_nullable_role() {
    let hub = start().await;
    for (id, name) in [("ops", "Operations"), ("empty", "Empty")] {
        let created = hub
            .post_admin(
                "/v1/spaces",
                None,
                Some(&json!({ "id": id, "name": name }).to_string()),
            )
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
    }
    let role = hub
        .request(
            "PUT",
            "/v1/roles/reviewer",
            Some(common::ADMIN),
            None,
            Some("{}"),
        )
        .await;
    assert_eq!(role.0, 200, "{}", role.1);

    let empty = hub.get_admin("/v1/snapshot").await;
    assert_eq!(empty.0, 200, "{}", empty.1);
    assert_eq!(empty.1["tasks"], json!([]));
    assert_eq!(empty.1["workers"], json!([]));
    assert_eq!(empty.1["totalTasks"], 0);
    assert_eq!(empty.1["tasksTruncated"], false);

    let plain = hub
        .post_admin(
            "/v1/tasks",
            Some("snapshot-general"),
            Some(r#"{"title":"General","prompt":"p"}"#),
        )
        .await;
    assert_eq!(plain.0, 201, "{}", plain.1);
    let plain_id = plain.1["task"]["id"].as_str().unwrap().to_string();
    let scoped = hub
        .post_admin(
            "/v1/tasks",
            Some("snapshot-ops"),
            Some(r#"{"title":"Ops","prompt":"p","spaceId":"ops","role":"reviewer"}"#),
        )
        .await;
    assert_eq!(scoped.0, 201, "{}", scoped.1);
    let scoped_id = scoped.1["task"]["id"].as_str().unwrap().to_string();

    let snapshot = hub.get_admin("/v1/snapshot").await;
    assert_eq!(snapshot.0, 200, "{}", snapshot.1);
    assert_eq!(snapshot.1["totalTasks"], 2);
    assert_eq!(snapshot.1["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(snapshot.1["tasksTruncated"], false);
    let task = |id: &str| {
        snapshot.1["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == id)
            .unwrap()
    };
    assert_eq!(task(&plain_id)["spaceId"], "general");
    assert!(task(&plain_id)["role"].is_null());
    assert_eq!(task(&scoped_id)["spaceId"], "ops");
    assert_eq!(task(&scoped_id)["role"], "reviewer");
    assert!(snapshot.1["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|task| task["spaceId"] != "empty"));

    let empty_tasks = hub.get_admin("/v1/tasks?spaceId=empty").await;
    assert_eq!(empty_tasks.0, 200, "{}", empty_tasks.1);
    assert_eq!(empty_tasks.1["totalTasks"], 0);
    assert_eq!(empty_tasks.1["tasks"], json!([]));

    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    let grant = hub
        .request(
            "PUT",
            &format!("/v1/spaces/ops/grants/{worker_id}"),
            Some(common::ADMIN),
            None,
            Some(r#"{"level":"read"}"#),
        )
        .await;
    assert_eq!(grant.0, 200, "{}", grant.1);
    let spaces = hub.get_as("/v1/spaces", &credential).await;
    assert_eq!(spaces.0, 200, "{}", spaces.1);
    let readable: Vec<&str> = spaces.1["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|space| space["id"].as_str().unwrap())
        .collect();
    assert_eq!(readable, ["general", "ops"]);
    let denied = hub.get_as("/v1/snapshot", &credential).await;
    assert_eq!(denied.0, 403, "{}", denied.1);
    assert_eq!(denied.1["error"], "Forbidden");
    assert_eq!(denied.1["requiredTier"], "owner");
    assert_eq!(denied.1["currentTier"], "worker");
}

#[tokio::test]
async fn snapshot_worker_projection_tracks_connectivity_draining_and_slots() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let initial = hub.get_admin("/v1/snapshot").await;
    let worker = |snapshot: &Value| {
        snapshot["workers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|worker| worker["workerId"] == worker_id.as_str())
            .cloned()
            .unwrap()
    };
    let before_connect = worker(&initial.1);
    assert_eq!(before_connect["online"], false);
    assert_eq!(before_connect["draining"], false);
    assert_eq!(before_connect["activeTasks"], 0);
    assert!(before_connect["inventory"].is_null());

    let capability = hub
        .post_admin(
            "/v1/capabilities",
            None,
            Some(r#"{"name":"known","description":"Known test capability"}"#),
        )
        .await;
    assert_eq!(capability.0, 201, "{}", capability.1);
    let inventory = json!({
        "slots": 3,
        "capabilities": ["known", "unlisted"],
        "executors": [{"kind": "codex", "models": ["gpt-5-codex"]}],
        "osFamily": "linux",
    });
    let (mut socket, connection) = hub
        .connect_with_inventory(&worker_id, &credential, inventory)
        .await;
    hub.approve(&worker_id).await;

    let connected = hub.get_admin("/v1/snapshot").await;
    assert_eq!(connected.0, 200, "{}", connected.1);
    let entry = worker(&connected.1);
    assert_eq!(entry["online"], true);
    assert_eq!(entry["approval"], "approved");
    assert_eq!(entry["draining"], false);
    assert_eq!(entry["activeTasks"], 0);
    assert_eq!(entry["inventory"]["slots"], 3);
    assert_eq!(
        entry["inventory"]["capabilities"],
        json!(["known", "unlisted"])
    );
    assert_eq!(entry["inventory"]["executors"][0]["kind"], "codex");
    assert_eq!(
        entry["inventory"]["executors"][0]["models"],
        json!(["gpt-5-codex"])
    );
    assert_eq!(entry["inventory"]["osFamily"], "linux");
    assert_eq!(entry["unknownCapabilities"], json!(["unlisted"]));

    let task_id = queued_task(&hub, "snapshot-worker-claim", "Claimed on slot 2").await;
    let wakeup = read_frame(&mut socket).await;
    assert_eq!(wakeup["kind"], "hub.wakeup");
    assert_eq!(wakeup["payload"]["taskId"], task_id);
    let claim = json!({ "taskId": task_id, "slotId": "slot-2" }).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);

    let occupied = hub.get_admin("/v1/snapshot").await;
    let entry = worker(&occupied.1);
    assert_eq!(entry["activeTasks"], 1);
    assert_eq!(entry["inventory"]["slots"], 3);
    let claimed_task = occupied.1["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == task_id.as_str())
        .unwrap();
    assert_eq!(claimed_task["claimedWorkerId"], worker_id);
    assert_eq!(claimed_task["slotId"], "slot-2");

    let drained = hub
        .patch_admin(
            &format!("/v1/workers/{worker_id}"),
            Some(r#"{"draining":true}"#),
        )
        .await;
    assert_eq!(drained.0, 200, "{}", drained.1);
    let while_draining = hub.get_admin("/v1/snapshot").await;
    let entry = worker(&while_draining.1);
    assert_eq!(entry["online"], true);
    assert_eq!(entry["draining"], true);
    assert_eq!(entry["activeTasks"], 1);
    assert_eq!(entry["inventory"]["slots"], 3);

    drop(socket);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let snapshot = hub.get_admin("/v1/snapshot").await;
        assert_eq!(snapshot.0, 200, "{}", snapshot.1);
        if worker(&snapshot.1)["online"] == false {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "Worker did not project offline after its socket closed: {}",
            snapshot.1
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let offline = worker(&hub.get_admin("/v1/snapshot").await.1);
    assert_eq!(offline["online"], false);
    assert_eq!(offline["draining"], true);
    assert_eq!(offline["activeTasks"], 1);
    assert_eq!(offline["inventory"]["slots"], 3);

    let cleared = hub
        .patch_admin(
            &format!("/v1/workers/{worker_id}"),
            Some(r#"{"draining":false}"#),
        )
        .await;
    assert_eq!(cleared.0, 200, "{}", cleared.1);
    let after_clear = hub.get_admin("/v1/snapshot").await;
    assert_eq!(worker(&after_clear.1)["draining"], false);
}
