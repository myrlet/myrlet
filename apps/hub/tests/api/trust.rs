#![allow(unused_imports)]

use crate::common::{self, *};

#[tokio::test]
async fn a_new_pairing_defaults_to_the_worker_tier() {
    let hub = start().await;
    let (worker_id, _credential) = hub.pair().await;
    let detail = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["worker"]["permissionTier"], "worker");
    assert!(detail.1.get("permissionTier").is_none());
}

#[tokio::test]
async fn only_admin_changes_worker_attributes() {
    let hub = start().await;
    let (worker_id, worker_credential) = hub.pair().await;
    let path = format!("/v1/workers/{worker_id}");

    // Missing credentials are 401; a Worker credential is 403 with the tier it needs.
    assert_eq!(
        hub.request(
            "PATCH",
            &path,
            None,
            None,
            Some(r#"{"permissionTier":"owner"}"#)
        )
        .await
        .0,
        401
    );
    let denied = hub
        .request(
            "PATCH",
            &path,
            Some(&worker_credential),
            None,
            Some(r#"{"permissionTier":"owner"}"#),
        )
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
    assert_eq!(denied.1["error"], "Forbidden");
    assert_eq!(denied.1["requiredTier"], "admin");
    assert_eq!(denied.1["currentTier"], "worker");

    // Admin may assign `worker` or `owner`, a display name, and roles — never `admin`.
    let body = r#"{"permissionTier":"owner","name":"builder","roles":["gpu"]}"#;
    let updated = hub.patch_admin(&path, Some(body)).await;
    assert_eq!(updated.0, 200, "{}", updated.1);
    assert_eq!(updated.1["permissionTier"], "owner");
    assert_eq!(updated.1["name"], "builder");
    assert_eq!(updated.1["roles"][0], "gpu");
    let rejected = hub
        .patch_admin(&path, Some(r#"{"permissionTier":"admin"}"#))
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "BadRequest");
    let detail = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(detail.1["worker"]["name"], "builder");
    assert_eq!(detail.1["worker"]["roles"][0], "gpu");
    assert_eq!(detail.1["worker"]["permissionTier"], "owner");
}

#[tokio::test]
async fn credential_rotation_preserves_the_tier_and_repairing_resets_it() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.set_tier(&worker_id, "owner").await;

    let rotated = hub
        .post_admin(&format!("/v1/workers/{worker_id}/rotate"), None, None)
        .await;
    assert_eq!(rotated.0, 200, "rotation failed: {rotated:?}");
    assert_eq!(
        hub.get_admin(&format!("/v1/workers/{worker_id}")).await.1["worker"]["permissionTier"],
        "owner"
    );

    // Revocation then re-pairing starts a fresh trust decision at the `worker` tier.
    assert_eq!(
        hub.post_admin(&format!("/v1/workers/{worker_id}/revoke"), None, None)
            .await
            .0,
        204
    );
    assert_eq!(
        hub.request("GET", "/v1/workers", Some(&credential), None, None)
            .await
            .0,
        401,
        "a revoked credential is no longer valid"
    );
    let (repaired, _credential) = hub.pair_as(Some(&worker_id)).await;
    assert_eq!(repaired, worker_id);
    assert_eq!(
        hub.get_admin(&format!("/v1/workers/{worker_id}")).await.1["worker"]["permissionTier"],
        "worker"
    );
}

#[tokio::test]
async fn worker_eligibility_reports_real_fleet_diagnostics() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "worker-diagnostics")
        .await;

    let (status, body) = hub
        .request(
            "GET",
            &format!("/v1/tasks/{task_id}/eligibility"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["taskId"], task_id);
    assert_eq!(body["diagnostics"]["onlineEligibleWorkerCount"], 1);
    assert!(body["diagnostics"]["missingCapabilities"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(body["diagnostics"]["queuedForMs"], serde_json::Value::Null);
    assert_eq!(
        body["diagnostics"]["workerWithPreferredRoleOnline"],
        serde_json::Value::Null
    );
    let _ = worker_id;
}

#[tokio::test]
async fn the_policy_defaults_on_and_is_admin_only() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let admin = hub.get_admin("/v1/settings/security-trust").await;
    assert_eq!(admin.0, 200, "{}", admin.1);
    assert_eq!(admin.1["requireWorkerApproval"], true);

    // Even an owner-tier Worker cannot read or change system security configuration.
    hub.set_tier(&worker_id, "owner").await;
    let worker_read = hub
        .request(
            "GET",
            "/v1/settings/security-trust",
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(worker_read.0, 403, "{}", worker_read.1);
    assert_eq!(worker_read.1["requiredTier"], "admin");
    let denied = hub
        .request(
            "PATCH",
            "/v1/settings/security-trust",
            Some(&credential),
            None,
            Some(r#"{"requireWorkerApproval":false}"#),
        )
        .await;
    assert_eq!(denied.0, 403);
    assert_eq!(
        hub.get_admin("/v1/settings/security-trust").await.1["requireWorkerApproval"],
        true
    );
}

#[tokio::test]
async fn an_admin_updates_the_policy() {
    let hub = start().await;
    let patched = hub
        .request(
            "PATCH",
            "/v1/settings/security-trust",
            Some(ADMIN),
            None,
            Some(r#"{"requireWorkerApproval":false}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    assert_eq!(patched.1["requireWorkerApproval"], false);
    let read = hub.get_admin("/v1/settings/security-trust").await;
    assert_eq!(read.1, patched.1);
}

#[tokio::test]
async fn a_pending_worker_cannot_claim_and_approval_is_idempotent() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let (mut socket, connection) = hub.connect(&worker_id, &credential).await;
    let listed = hub.get_admin("/v1/workers").await;
    assert_eq!(listed.1["workers"][0]["approval"], "pending");
    assert_eq!(listed.1["workers"][0]["inventory"]["slots"], 1);

    // A pending Worker is never woken; the claim gate is the Hub's, not a local check.
    let task_id = queued_task(&hub, "pending", "Trust").await;
    let refused = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(refused.0, 409, "{}", refused.1);
    assert_eq!(refused.1["error"], "InvalidTransition");

    let approve = format!("/v1/workers/{worker_id}/approve");
    assert_eq!(hub.post_admin(&approve, None, None).await.0, 204);
    assert_eq!(hub.post_admin(&approve, None, None).await.0, 204);
    let detail = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(detail.1["worker"]["approval"], "approved");
    assert_eq!(detail.1["worker"]["inventory"]["slots"], 1);
    assert!(
        detail.1["claimableTaskIds"]
            .as_array()
            .unwrap()
            .contains(&json!(task_id)),
        "an approved Worker can see what it could claim: {}",
        detail.1
    );
    // The woken Worker then claims the Task it saw.
    let _ = read_frame(&mut socket).await;
    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
}

#[tokio::test]
async fn a_reported_inventory_is_latest_only_and_replaces_the_previous_one() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let (socket, _connection) = hub.connect(&worker_id, &credential).await;
    hub.approve(&worker_id).await;

    // Reconnect with a changed inventory; `worker.hello` is the only report channel.
    drop(socket);
    let hello = json!({
        "kind": "worker.hello",
        "messageId": "msg_hello_2",
        "workerId": worker_id,
        "sentAtMs": 2,
        "payload": {
            "inventory": {
                "slots": 2,
                "capabilities": ["shell", "gpu"],
                "executors": [{"kind": "codex", "models": ["gpt-5-codex"]}, {"kind": "claude", "models": []}],
                "osFamily": "linux",
            },
            "retainedTaskIds": [],
        },
    });
    let mut socket = hub.connect_with(&credential).await.unwrap();
    use futures::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    socket
        .send(Message::Text(hello.to_string()))
        .await
        .expect("send hello");
    let welcome = read_frame(&mut socket).await;
    assert_eq!(welcome["kind"], "hub.welcome");
    assert!(welcome["payload"]["connectionId"].is_string());

    let detail = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(detail.1["worker"]["inventory"]["slots"], 2);
    assert_eq!(
        detail.1["worker"]["inventory"]["executors"][0]["kind"],
        "codex"
    );
    assert_eq!(
        detail.1["worker"]["inventory"]["executors"][0]["models"][0],
        "gpt-5-codex"
    );
    // Both names are unlisted, so both are derived as unknown.
    assert_eq!(
        detail.1["worker"]["unknownCapabilities"],
        json!(["shell", "gpu"])
    );
    assert_eq!(detail.1["worker"]["inventory"]["osFamily"], "linux");
    assert_eq!(detail.1["worker"]["metrics"]["freshness"], "neverReported");
    let listed = hub.get_admin("/v1/workers").await;
    assert_eq!(listed.1["workers"][0]["inventory"]["osFamily"], "linux");
    let snapshot = hub.get_admin("/v1/snapshot").await;
    assert_eq!(snapshot.1["workers"][0]["inventory"]["osFamily"], "linux");
    assert_eq!(
        snapshot.1["workers"][0]["metrics"]["freshness"],
        "neverReported"
    );
}

#[tokio::test]
async fn capabilities_are_listed_added_and_removed() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.set_tier(&worker_id, "owner").await;

    // The list is readable by any authenticated tier.
    let empty = hub
        .request("GET", "/v1/capabilities", Some(&credential), None, None)
        .await;
    assert_eq!(empty.0, 200, "{}", empty.1);
    assert!(empty.1["capabilities"].as_array().unwrap().is_empty());

    let body = json!({ "name": "docker", "description": "runs containers" }).to_string();
    let created = hub.post_admin("/v1/capabilities", None, Some(&body)).await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["capability"]["name"], "docker");
    // A duplicate name is a conflict.
    let duplicate = hub.post_admin("/v1/capabilities", None, Some(&body)).await;
    assert_eq!(duplicate.0, 409, "{}", duplicate.1);
    assert_eq!(duplicate.1["error"], "CapabilityExists");
    // An invalid name is bad input.
    let invalid = hub
        .post_admin(
            "/v1/capabilities",
            None,
            Some(r#"{"name":"Docker","description":"d"}"#),
        )
        .await;
    assert_eq!(invalid.0, 400, "{}", invalid.1);

    // A Task may now require it, which blocks removal until the Task is terminal.
    let demanding = json!({
        "title": "Needs docker",
        "prompt": "p",
        "routing": { "requiredCapabilities": ["docker"] },
    })
    .to_string();
    let task = hub
        .post_admin("/v1/tasks", Some("docker-task"), Some(&demanding))
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    let in_use = hub.delete_admin("/v1/capabilities/docker").await;
    assert_eq!(in_use.0, 409, "{}", in_use.1);
    assert_eq!(in_use.1["error"], "CapabilityInUse");

    hub.post_admin(
        &format!("/v1/tasks/{task_id}/cancel"),
        Some("cancel-docker"),
        Some("{}"),
    )
    .await;
    let removed = hub.delete_admin("/v1/capabilities/docker").await;
    assert_eq!(removed.0, 200, "{}", removed.1);
    assert_eq!(removed.1["removed"], true);
    let missing = hub.delete_admin("/v1/capabilities/docker").await;
    assert_eq!(missing.0, 404, "{}", missing.1);
}

#[tokio::test]
async fn a_worker_attribute_change_is_observable_by_another_connected_client() {
    let hub = start().await;
    let (worker_id, _credential) = hub.pair().await;

    // Subscribe before the change so no committed event can fall between the two.
    let mut stream = common::open_events(&hub, ADMIN).await;

    let patched = hub
        .patch_admin(
            &format!("/v1/workers/{worker_id}"),
            Some(r#"{"name":"builder","roles":["gpu"]}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);

    // The stream replays from the start; the committed attribute change is the newest event.
    let event = loop {
        let event = stream
            .next(std::time::Duration::from_secs(5))
            .await
            .expect("stream read")
            .expect("a frame");
        if event["kind"] == "worker.updated" {
            break event;
        }
    };
    assert_eq!(event["payload"]["workerId"], worker_id);
    assert_eq!(event["payload"]["changedFields"], json!(["name", "roles"]));
}

#[tokio::test]
async fn worker_list_and_detail_shapes_follow_the_documented_tier_split() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    hub.set_tier(&worker_id, "owner").await;

    let admin_list = hub.get_admin("/v1/workers").await;
    let owner_list = hub
        .request("GET", "/v1/workers", Some(&credential), None, None)
        .await;
    for (tier, (status, body)) in [("admin", admin_list), ("owner", owner_list)] {
        assert_eq!(status, 200, "{tier}: {body}");
        let entry = &body["workers"][0];
        assert!(entry["workerId"].is_string(), "{tier}: {entry}");
        for field in ["createdAtMs", "rotatedAtMs", "claimableTaskIds"] {
            assert!(
                entry.get(field).is_none(),
                "the shared list shape must not carry administration-only {field}: {entry}"
            );
        }
    }

    let admin_detail = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(admin_detail.0, 200, "{}", admin_detail.1);
    assert!(
        admin_detail.1["createdAtMs"].is_number(),
        "{}",
        admin_detail.1
    );
    assert!(admin_detail.1["claimableTaskIds"].is_array());

    let owner_detail = hub
        .request(
            "GET",
            &format!("/v1/workers/{worker_id}"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(owner_detail.0, 200, "{}", owner_detail.1);
    assert!(owner_detail.1.get("createdAtMs").is_none());
    assert!(owner_detail.1.get("rotatedAtMs").is_none());
    assert_eq!(owner_detail.1["claimableTaskIds"], json!([]));
}
