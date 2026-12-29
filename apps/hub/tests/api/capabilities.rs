#![allow(unused_imports)]

use crate::common::{self, *};

const DELIVERY_BOUND: Duration = Duration::from_secs(5);

#[tokio::test]
async fn capability_routes_enforce_authority_and_emit_camel_case_catalog_events() {
    let hub = start().await;
    let (worker_id, worker_token) = hub.pair().await;
    hub.approve(&worker_id).await;
    hub.set_tier(&worker_id, "owner").await;

    assert_eq!(
        hub.request("GET", "/v1/capabilities", None, None, None)
            .await
            .0,
        401
    );
    assert_eq!(hub.get_as("/v1/capabilities", &worker_token).await.0, 200);
    for (method, path, body) in [
        (
            "POST",
            "/v1/capabilities",
            Some(r#"{"name":"docker","description":"containers"}"#),
        ),
        ("DELETE", "/v1/capabilities/docker", None),
    ] {
        let denied = hub
            .request(method, path, Some(&worker_token), None, body)
            .await;
        assert_eq!(denied.0, 403, "{method} {path}: {}", denied.1);
        assert_eq!(denied.1["requiredTier"], "admin");
    }

    let mut stream = common::open_events(&hub, common::ADMIN).await;
    let zeta = hub
        .post_admin(
            "/v1/capabilities",
            None,
            Some(r#"{"name":"zeta","description":"last"}"#),
        )
        .await;
    assert_eq!(zeta.0, 201, "{}", zeta.1);
    assert_eq!(zeta.1["capability"]["name"], "zeta");
    assert_eq!(zeta.1["capability"]["description"], "last");
    assert!(zeta.1["capability"]["createdAtMs"].is_i64());

    let alpha = hub
        .post_admin(
            "/v1/capabilities",
            None,
            Some(r#"{"name":"alpha","description":"first"}"#),
        )
        .await;
    assert_eq!(alpha.0, 201, "{}", alpha.1);
    assert!(alpha.1["capability"]["createdAtMs"].is_i64());

    let listed = hub.get_as("/v1/capabilities", &worker_token).await;
    assert_eq!(listed.0, 200, "{}", listed.1);
    let entries = listed.1["capabilities"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["name"], "alpha");
    assert_eq!(entries[0]["description"], "first");
    assert_eq!(
        entries[0]["createdAtMs"],
        alpha.1["capability"]["createdAtMs"]
    );
    assert_eq!(entries[1]["name"], "zeta");
    assert_eq!(entries[1]["description"], "last");
    assert_eq!(
        entries[1]["createdAtMs"],
        zeta.1["capability"]["createdAtMs"]
    );

    let duplicate = hub
        .post_admin(
            "/v1/capabilities",
            None,
            Some(r#"{"name":"alpha","description":"replacement"}"#),
        )
        .await;
    assert_eq!(duplicate.0, 409, "{}", duplicate.1);
    assert_eq!(duplicate.1["error"], "CapabilityExists");
    for body in [
        r#"{"name":"Docker","description":"uppercase"}"#,
        r#"{"name":"docker","description":"   "}"#,
    ] {
        let invalid = hub.post_admin("/v1/capabilities", None, Some(body)).await;
        assert_eq!(invalid.0, 400, "{body}: {}", invalid.1);
        assert_eq!(invalid.1["error"], "InvalidInput");
    }

    let removed = hub.delete_admin("/v1/capabilities/zeta").await;
    assert_eq!(removed.0, 200, "{}", removed.1);
    assert_eq!(removed.1, json!({ "name": "zeta", "removed": true }));
    let missing = hub.delete_admin("/v1/capabilities/zeta").await;
    assert_eq!(missing.0, 404, "{}", missing.1);
    assert_eq!(missing.1["error"], "NotFound");

    for (name, removed) in [("zeta", false), ("alpha", false), ("zeta", true)] {
        let event = stream
            .next(DELIVERY_BOUND)
            .await
            .expect("capability event delivery")
            .expect("stream stays open");
        assert_eq!(event["kind"], "capability.changed");
        assert_eq!(
            event["payload"],
            json!({ "name": name, "removed": removed }),
            "{event}"
        );
        assert!(event["createdAtMs"].is_i64());
    }
}

#[tokio::test]
async fn unlisted_capabilities_are_refused_by_task_bundle_draft_and_schedule_routes() {
    let hub = start().await;
    let unlisted =
        r#"{"title":"Needs gpu","prompt":"p","routing":{"requiredCapabilities":["gpu"]}}"#;

    let rejected = hub
        .post_admin("/v1/tasks", Some("unlisted-task"), Some(unlisted))
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    assert_eq!(
        rejected.1["message"],
        "requiredCapabilities entry \"gpu\" is not a listed capability"
    );

    let base = hub
        .post_admin(
            "/v1/tasks",
            Some("base-task"),
            Some(r#"{"title":"Base","prompt":"p"}"#),
        )
        .await;
    assert_eq!(base.0, 201, "{}", base.1);
    let base_id = base.1["task"]["id"].as_str().unwrap().to_string();
    let rejected = hub
        .request(
            "PATCH",
            &format!("/v1/tasks/{base_id}"),
            Some(ADMIN),
            Some("task-capability-update"),
            Some(r#"{"routing":{"requiredCapabilities":["gpu"]}}"#),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");

    let bundle = json!({
        "tasks": [{
            "clientRef": "gpu",
            "title": "GPU",
            "prompt": "p",
            "routing": { "requiredCapabilities": ["gpu"] }
        }]
    })
    .to_string();
    let rejected = hub
        .post_admin(
            "/v1/task-bundles/import",
            Some("bundle-capability"),
            Some(&bundle),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    assert_eq!(hub.get_admin("/v1/tasks").await.1["totalTasks"], 1);

    let rejected = hub
        .post_admin("/v1/tasks/drafts", Some("draft-capability"), Some(unlisted))
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    let draft = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("valid-draft"),
            Some(r#"{"title":"Draft","prompt":"p"}"#),
        )
        .await;
    assert_eq!(draft.0, 201, "{}", draft.1);
    let draft_id = draft.1["id"].as_str().unwrap().to_string();
    let rejected = hub
        .request(
            "PATCH",
            &format!("/v1/tasks/{draft_id}"),
            Some(ADMIN),
            Some("draft-capability-update"),
            Some(r#"{"routing":{"requiredCapabilities":["gpu"]}}"#),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");

    let schedule = json!({
        "name": "gpu schedule",
        "definition": {
            "title": "Scheduled GPU",
            "prompt": "p",
            "routing": { "requiredCapabilities": ["gpu"] }
        },
        "nextTriggerAtMs": 1_000_000
    })
    .to_string();
    let rejected = hub
        .post_admin(
            "/v1/schedules",
            Some("schedule-capability"),
            Some(&schedule),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    let valid_schedule = hub
        .post_admin(
            "/v1/schedules",
            Some("valid-schedule"),
            Some(
                r#"{"name":"valid","definition":{"title":"Scheduled","prompt":"p"},"nextTriggerAtMs":1000000}"#,
            ),
        )
        .await;
    assert_eq!(valid_schedule.0, 201, "{}", valid_schedule.1);
    let schedule_id = valid_schedule.1["id"].as_str().unwrap().to_string();
    let rejected = hub
        .request(
            "PATCH",
            &format!("/v1/schedules/{schedule_id}"),
            Some(ADMIN),
            Some("schedule-capability-update"),
            Some(
                r#"{"definition":{"title":"Scheduled","prompt":"p","routing":{"requiredCapabilities":["gpu"]}}}"#,
            ),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");

    let role = hub
        .request(
            "PUT",
            "/v1/roles/gpu-role",
            Some(ADMIN),
            None,
            Some(r#"{"routing":{"requiredCapabilities":["gpu"]}}"#),
        )
        .await;
    assert_eq!(role.0, 200, "{}", role.1);
    let rejected = hub
        .post_admin(
            "/v1/tasks",
            Some("role-capability"),
            Some(r#"{"title":"Role task","prompt":"p","role":"gpu-role"}"#),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    assert_eq!(hub.get_admin("/v1/tasks").await.1["totalTasks"], 2);
}

#[tokio::test]
async fn schedule_reference_blocks_capability_deletion_until_schedule_removal() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/capabilities",
            None,
            Some(r#"{"name":"docker","description":"containers"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    let schedule = json!({
        "name": "disabled docker",
        "definition": {
            "title": "Docker job",
            "prompt": "p",
            "routing": { "requiredCapabilities": ["docker"] }
        },
        "nextTriggerAtMs": 1_000_000,
        "enabled": false
    })
    .to_string();
    let created = hub
        .post_admin("/v1/schedules", Some("docker-schedule"), Some(&schedule))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let schedule_id = created.1["id"].as_str().unwrap().to_string();
    assert_eq!(created.1["enabled"], false);

    let blocked = hub.delete_admin("/v1/capabilities/docker").await;
    assert_eq!(blocked.0, 409, "{}", blocked.1);
    assert_eq!(blocked.1["error"], "CapabilityInUse");
    assert_eq!(
        hub.get_admin("/v1/capabilities").await.1["capabilities"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let deleted = hub
        .request(
            "DELETE",
            &format!("/v1/schedules/{schedule_id}"),
            Some(ADMIN),
            Some("delete-docker-schedule"),
            None,
        )
        .await;
    assert_eq!(deleted.0, 200, "{}", deleted.1);
    assert_eq!(deleted.1["removed"], true);
    let removed = hub.delete_admin("/v1/capabilities/docker").await;
    assert_eq!(removed.0, 200, "{}", removed.1);
    assert_eq!(removed.1["removed"], true);
}

#[tokio::test]
async fn eligibility_diagnostics_wire_shape_tracks_pending_approval_and_draining() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/capabilities",
            None,
            Some(r#"{"name":"gpu","description":"GPU access"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    let (worker_id, worker_token) = hub.pair().await;
    let (_socket, _connection) = hub
        .connect_with_inventory(
            &worker_id,
            &worker_token,
            json!({
                "slots": 1,
                "capabilities": ["gpu"],
                "executors": [{ "kind": "codex", "models": [] }]
            }),
        )
        .await;
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("eligibility-gpu"),
            Some(
                r#"{"title":"GPU work","prompt":"p","routing":{"requiredCapabilities":["gpu"],"preferredExecutorKind":"codex"}}"#,
            ),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    let path = format!("/v1/tasks/{task_id}/eligibility");

    let pending = hub.get_admin(&path).await;
    assert_eq!(pending.0, 200, "{}", pending.1);
    assert_eq!(pending.1["taskId"], task_id);
    assert_eq!(pending.1["claimable"], true);
    assert_eq!(pending.1["blockedBy"], json!([]));
    assert_eq!(pending.1["diagnostics"]["onlineEligibleWorkerCount"], 0);
    assert_eq!(
        pending.1["diagnostics"]["missingCapabilities"],
        json!(["gpu"])
    );
    assert_eq!(
        pending.1["diagnostics"]["workerWithPreferredExecutorKindOnline"],
        false
    );
    assert!(pending.1["diagnostics"]["queuedForMs"].as_u64().is_some());
    assert!(pending.1["diagnostics"]
        .get("workerWithPreferredRoleOnline")
        .is_none());
    let concealed = hub.get_as(&path, &worker_token).await;
    assert_eq!(concealed.0, 404, "{}", concealed.1);

    hub.approve(&worker_id).await;
    let approved = hub.get_admin(&path).await;
    assert_eq!(approved.0, 200, "{}", approved.1);
    assert_eq!(approved.1["diagnostics"]["onlineEligibleWorkerCount"], 1);
    assert_eq!(approved.1["diagnostics"]["missingCapabilities"], json!([]));
    assert_eq!(
        approved.1["diagnostics"]["workerWithPreferredExecutorKindOnline"],
        true
    );
    let visible = hub.get_as(&path, &worker_token).await;
    assert_eq!(visible.0, 200, "{}", visible.1);
    assert_eq!(visible.1["diagnostics"]["onlineEligibleWorkerCount"], 1);
    assert_eq!(visible.1["diagnostics"]["missingCapabilities"], json!([]));
    assert_eq!(
        visible.1["diagnostics"]["workerWithPreferredExecutorKindOnline"],
        true
    );

    let draining = hub
        .patch_admin(
            &format!("/v1/workers/{worker_id}"),
            Some(r#"{"draining":true}"#),
        )
        .await;
    assert_eq!(draining.0, 200, "{}", draining.1);
    let drained = hub.get_admin(&path).await;
    assert_eq!(drained.0, 200, "{}", drained.1);
    assert_eq!(drained.1["diagnostics"]["onlineEligibleWorkerCount"], 0);
    assert_eq!(
        drained.1["diagnostics"]["missingCapabilities"],
        json!(["gpu"])
    );
    assert_eq!(
        drained.1["diagnostics"]["workerWithPreferredExecutorKindOnline"],
        false
    );
}
