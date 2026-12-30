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

    // Admin may assign `worker` or `owner` and a display name — never `admin`.
    let body = r#"{"permissionTier":"owner","name":"builder"}"#;
    let updated = hub.patch_admin(&path, Some(body)).await;
    assert_eq!(updated.0, 200, "{}", updated.1);
    assert_eq!(updated.1["permissionTier"], "owner");
    assert_eq!(updated.1["name"], "builder");
    assert!(updated.1.get("roles").is_none());
    let rejected = hub
        .patch_admin(&path, Some(r#"{"permissionTier":"admin"}"#))
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "BadRequest");
    let detail = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(detail.1["worker"]["name"], "builder");
    assert!(detail.1["worker"].get("roles").is_none());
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
        hub.get_as("/v1/workers", &credential).await.0,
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
async fn re_pairing_resets_approval_tier_inventory_and_explicit_space_grants() {
    let hub = start().await;
    let (worker_id, credential, _socket, _connection) = hub.enrolled().await;
    hub.set_tier(&worker_id, "owner").await;
    assert_eq!(
        hub.post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops","name":"Operations"}"#),
        )
        .await
        .0,
        201
    );
    let grant_path = format!("/v1/spaces/ops/grants/{worker_id}");
    let granted = hub
        .request(
            "PUT",
            &grant_path,
            Some(common::ADMIN),
            None,
            Some(r#"{"level":"collaborate"}"#),
        )
        .await;
    assert_eq!(granted.0, 200, "{}", granted.1);
    assert_eq!(hub.get_as("/v1/spaces/ops", &credential).await.0, 200);

    let revoked = hub
        .post_admin(&format!("/v1/workers/{worker_id}/revoke"), None, None)
        .await;
    assert_eq!(revoked.0, 204, "{}", revoked.1);

    // The fresh pairing keeps the identity but drops the old trust decision, inventory,
    // elevated tier, and explicit Space grant.
    let (repaired, new_credential) = hub.pair_as(Some(&worker_id)).await;
    assert_eq!(repaired, worker_id);
    assert_ne!(new_credential, credential);
    let detail = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["worker"]["approval"], "pending");
    assert_eq!(detail.1["worker"]["permissionTier"], "worker");
    assert_eq!(detail.1["worker"]["revoked"], false);
    assert!(detail.1["worker"]["inventory"].is_null());
    assert_eq!(
        hub.get_admin("/v1/spaces/ops/grants").await.1["grants"],
        json!([])
    );
    assert_eq!(hub.get_as("/v1/spaces/ops", &new_credential).await.0, 404);
    let pending_spaces = hub.get_as("/v1/spaces", &new_credential).await;
    assert_eq!(pending_spaces.0, 200, "{}", pending_spaces.1);
    assert_eq!(pending_spaces.1["spaces"], json!([]));
    assert_eq!(hub.get_as("/v1/spaces", &credential).await.0, 401);

    // Approval restores only the implicit general access; the cleared explicit grant stays gone.
    hub.approve(&worker_id).await;
    let approved_spaces = hub.get_as("/v1/spaces", &new_credential).await;
    assert_eq!(approved_spaces.0, 200, "{}", approved_spaces.1);
    let ids: Vec<&str> = approved_spaces.1["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|space| space["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["general"]);
}

#[tokio::test]
async fn rotated_revoked_and_repaired_worker_tokens_are_rejected_on_task_reads() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "worker-token-read")
        .await;
    assert_eq!(
        hub.get_as(&format!("/v1/tasks/{task_id}"), &credential)
            .await
            .0,
        200
    );

    // Rotation kills the old Worker token at the Task-read boundary immediately.
    let rotated = hub
        .post_admin(&format!("/v1/workers/{worker_id}/rotate"), None, None)
        .await;
    assert_eq!(rotated.0, 200, "{}", rotated.1);
    let rotated_credential = rotated.1["credential"].as_str().unwrap().to_string();
    for path in [
        format!("/v1/tasks/{task_id}"),
        format!("/v1/tasks/{task_id}/tree"),
        "/v1/tasks".to_string(),
    ] {
        let (status, body) = hub.get_as(&path, &credential).await;
        assert_eq!(status, 401, "rotated GET {path}: {body}");
        assert_eq!(body["error"], "Unauthorized", "{path}: {body}");
    }
    let (status, body) = hub
        .get_as(&format!("/v1/tasks/{task_id}"), &rotated_credential)
        .await;
    assert_eq!(status, 200, "rotated credential read: {body}");

    // Revocation kills the rotated token on reads, including the Task it claimed.
    assert_eq!(
        hub.post_admin(&format!("/v1/workers/{worker_id}/revoke"), None, None)
            .await
            .0,
        204
    );
    for path in [
        format!("/v1/tasks/{task_id}"),
        format!("/v1/tasks/{task_id}/activity"),
        "/v1/tasks".to_string(),
    ] {
        let (status, body) = hub.get_as(&path, &rotated_credential).await;
        assert_eq!(status, 401, "revoked GET {path}: {body}");
        assert_eq!(body["error"], "Unauthorized", "{path}: {body}");
    }

    // Re-pairing starts a fresh credential; neither prior credential revives, and the
    // pending replacement cannot read the old claimed Task until approval.
    let (repaired, new_credential) = hub.pair_as(Some(&worker_id)).await;
    assert_eq!(repaired, worker_id);
    for stale in [&credential, &rotated_credential] {
        assert_eq!(
            hub.get_as(&format!("/v1/tasks/{task_id}"), stale).await.0,
            401
        );
    }
    let pending_read = hub
        .get_as(&format!("/v1/tasks/{task_id}"), &new_credential)
        .await;
    assert_eq!(pending_read.0, 404, "{}", pending_read.1);
    assert_eq!(hub.get_as("/v1/spaces", &new_credential).await.0, 200);
}

#[tokio::test]
async fn worker_eligibility_reports_real_fleet_diagnostics() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "worker-diagnostics")
        .await;

    let (status, body) = hub
        .get_as(&format!("/v1/tasks/{task_id}/eligibility"), &credential)
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["taskId"], task_id);
    assert_eq!(body["diagnostics"]["onlineEligibleWorkerCount"], 1);
    assert!(body["diagnostics"]["missingCapabilities"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(body["diagnostics"]["queuedForMs"], serde_json::Value::Null);
    assert!(body["diagnostics"]
        .get("workerWithPreferredRoleOnline")
        .is_none());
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
    let worker_read = hub.get_as("/v1/settings/security-trust", &credential).await;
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
async fn a_pending_owner_cannot_use_global_authority_and_keeps_granted_reads() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.set_tier(&worker_id, "owner").await;

    let general_task = queued_task(&hub, "pending-owner-general", "General").await;
    let hidden = hub
        .get_as(&format!("/v1/tasks/{general_task}"), &credential)
        .await;
    assert_eq!(hidden.0, 404, "{}", hidden.1);

    let space = json!({ "id": "pending-owner-space", "name": "Granted" }).to_string();
    assert_eq!(
        hub.post_admin("/v1/spaces", None, Some(&space)).await.0,
        201
    );
    let restricted = json!({
        "title": "Granted Task",
        "prompt": "p",
        "spaceId": "pending-owner-space",
    })
    .to_string();
    let created = hub
        .post_admin(
            "/v1/tasks",
            Some("pending-owner-granted-task"),
            Some(&restricted),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let restricted_task = created.1["task"]["id"].as_str().unwrap();
    let grant = hub
        .request(
            "PUT",
            &format!("/v1/spaces/pending-owner-space/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(r#"{"level":"read"}"#),
        )
        .await;
    assert_eq!(grant.0, 200, "{}", grant.1);

    let granted = hub
        .get_as(&format!("/v1/tasks/{restricted_task}"), &credential)
        .await;
    assert_eq!(granted.0, 200, "{}", granted.1);
    assert_eq!(granted.1["task"]["id"], restricted_task);

    let fleet = hub.get_as("/v1/workers", &credential).await;
    assert_eq!(fleet.0, 403, "{}", fleet.1);
    let task_body = json!({ "title": "Denied", "prompt": "p" }).to_string();
    let write = hub
        .request(
            "POST",
            "/v1/tasks",
            Some(&credential),
            Some("pending-owner-write"),
            Some(&task_body),
        )
        .await;
    assert_eq!(write.0, 403, "{}", write.1);

    hub.approve(&worker_id).await;
    let general = hub
        .get_as(&format!("/v1/tasks/{general_task}"), &credential)
        .await;
    assert_eq!(general.0, 200, "{}", general.1);
    assert_eq!(hub.get_as("/v1/workers", &credential).await.0, 200);
    let approved_write = hub
        .request(
            "POST",
            "/v1/tasks",
            Some(&credential),
            Some("approved-owner-write"),
            Some(&task_body),
        )
        .await;
    assert_eq!(approved_write.0, 201, "{}", approved_write.1);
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
    let empty = hub.get_as("/v1/capabilities", &credential).await;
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
            Some(r#"{"name":"builder"}"#),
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
    assert_eq!(event["payload"]["changedFields"], json!(["name"]));
}

#[tokio::test]
async fn worker_list_and_detail_shapes_follow_the_documented_tier_split() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    hub.set_tier(&worker_id, "owner").await;

    let admin_list = hub.get_admin("/v1/workers").await;
    let owner_list = hub.get_as("/v1/workers", &credential).await;
    for (tier, (status, body)) in [("admin", admin_list), ("owner", owner_list)] {
        assert_eq!(status, 200, "{tier}: {body}");
        let entry = &body["workers"][0];
        assert!(entry["workerId"].is_string(), "{tier}: {entry}");
        assert_eq!(entry["draining"], false, "{tier}: {entry}");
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
        .get_as(&format!("/v1/workers/{worker_id}"), &credential)
        .await;
    assert_eq!(owner_detail.0, 200, "{}", owner_detail.1);
    assert!(owner_detail.1.get("createdAtMs").is_none());
    assert!(owner_detail.1.get("rotatedAtMs").is_none());
    assert_eq!(owner_detail.1["claimableTaskIds"], json!([]));
}

#[tokio::test]
async fn draining_stops_new_claims_until_admin_clears_it() {
    let hub = start().await;
    let (drained_id, drained_credential) = hub.pair().await;
    let (other_id, other_credential) = hub.pair().await;
    hub.approve(&drained_id).await;
    hub.approve(&other_id).await;
    let two_slots = json!({
        "slots": 2,
        "capabilities": ["shell"],
        "executors": [{"kind": "claude", "models": []}],
    });
    let (drained_socket, drained_connection) = hub
        .connect_with_inventory(&drained_id, &drained_credential, two_slots)
        .await;
    let (_other_socket, other_connection) = hub.connect(&other_id, &other_credential).await;
    let claimed_before = queued_task(&hub, "drain-active", "Active").await;
    let claimed = hub
        .post_worker(
            "/v1/worker/claim",
            &drained_credential,
            &drained_connection,
            &claim_body(&claimed_before),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);

    let path = format!("/v1/workers/{drained_id}");
    let (status, body) = hub.patch_admin(&path, Some(r#"{"draining":true}"#)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["draining"], true);

    // The shared list and both detail views carry the switch.
    let list = hub.get_admin("/v1/workers").await;
    assert_eq!(list.0, 200, "{}", list.1);
    let entry = list.1["workers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["workerId"] == drained_id)
        .expect("drained Worker in list");
    assert_eq!(entry["draining"], true);
    let detail = hub.get_admin(&path).await;
    assert_eq!(detail.1["worker"]["draining"], true);
    assert!(detail.1["claimableTaskIds"].as_array().unwrap().is_empty());

    // A queued Task cannot be claimed by the draining Worker, but the other eligible
    // Worker claims it.
    let queued = queued_task(&hub, "drain-queued", "Queued").await;
    let refused = hub
        .post_worker(
            "/v1/worker/claim",
            &drained_credential,
            &drained_connection,
            &claim_body(&queued),
        )
        .await;
    assert_eq!(refused.0, 409, "{}", refused.1);
    assert_eq!(refused.1["error"], "InvalidTransition");
    let taken = hub
        .post_worker(
            "/v1/worker/claim",
            &other_credential,
            &other_connection,
            &claim_body(&queued),
        )
        .await;
    assert_eq!(taken.0, 200, "{}", taken.1);

    // Clearing draining restores claims immediately on the Worker's free Slot.
    let (status, body) = hub.patch_admin(&path, Some(r#"{"draining":false}"#)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["draining"], false);
    let resumed = queued_task(&hub, "drain-resumed", "Resumed").await;
    let claim = json!({ "taskId": resumed, "slotId": "slot-2" }).to_string();
    let resumed_claim = hub
        .post_worker(
            "/v1/worker/claim",
            &drained_credential,
            &drained_connection,
            &claim,
        )
        .await;
    assert_eq!(resumed_claim.0, 200, "{}", resumed_claim.1);
    let _ = drained_socket;
    let _ = other_id;
}

#[tokio::test]
async fn runtime_settings_are_admin_only_override_and_reset_to_startup_defaults() {
    let hub = common::start_with_config(|config| {
        config.archive_retention_days = Some(7);
    })
    .await;
    let (worker_id, credential) = hub.pair().await;
    hub.set_tier(&worker_id, "owner").await;

    let read = hub.get_admin("/v1/settings/runtime").await;
    assert_eq!(read.0, 200, "{}", read.1);
    assert_eq!(read.1["archiveRetentionDays"]["value"], 7);
    assert_eq!(read.1["archiveRetentionDays"]["default"], 7);
    assert_eq!(read.1["archiveRetentionDays"]["source"], "default");
    assert_eq!(read.1["mcpMode"]["value"], "read_only");
    assert_eq!(read.1["mcpMode"]["source"], "default");
    assert_eq!(read.1["mcpAllowAdminToken"]["value"], false);
    assert_eq!(read.1["mcpOAuthAllowedSubjects"]["value"], json!([]));
    assert_eq!(read.1["mcpOAuthAllowedEmails"]["value"], json!([]));

    for (method, body) in [("GET", None), ("PATCH", Some(r#"{"mcpMode":"full"}"#))] {
        let denied = hub
            .request(
                method,
                "/v1/settings/runtime",
                Some(&credential),
                None,
                body,
            )
            .await;
        assert_eq!(denied.0, 403, "{}", denied.1);
        assert_eq!(denied.1["requiredTier"], "admin");
    }

    let patched = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"archiveRetentionDays":30,"mcpMode":"light_actions","mcpAllowAdminToken":true,"mcpOAuthAllowedSubjects":["alice"],"mcpOAuthAllowedEmails":["bob@example.test"]}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    assert_eq!(patched.1["archiveRetentionDays"]["value"], 30);
    assert_eq!(patched.1["archiveRetentionDays"]["default"], 7);
    assert_eq!(patched.1["archiveRetentionDays"]["source"], "override");
    assert_eq!(patched.1["mcpMode"]["value"], "light_actions");
    assert_eq!(patched.1["mcpMode"]["source"], "override");
    assert_eq!(patched.1["mcpAllowAdminToken"]["value"], true);
    assert_eq!(
        patched.1["mcpOAuthAllowedSubjects"]["value"],
        json!(["alice"])
    );
    assert_eq!(
        patched.1["mcpOAuthAllowedEmails"]["value"],
        json!(["bob@example.test"])
    );
    assert_eq!(hub.get_admin("/v1/settings/runtime").await.1, patched.1);

    // Explicit null resets each override back to the hub.yaml startup default.
    let reset = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"archiveRetentionDays":null,"mcpMode":null,"mcpAllowAdminToken":null,"mcpOAuthAllowedSubjects":null,"mcpOAuthAllowedEmails":null}"#),
        )
        .await;
    assert_eq!(reset.0, 200, "{}", reset.1);
    assert_eq!(reset.1["archiveRetentionDays"]["value"], 7);
    assert_eq!(reset.1["archiveRetentionDays"]["source"], "default");
    assert_eq!(reset.1["mcpMode"]["value"], "read_only");
    assert_eq!(reset.1["mcpMode"]["source"], "default");
    assert_eq!(reset.1["mcpAllowAdminToken"]["value"], false);
    assert_eq!(reset.1["mcpOAuthAllowedSubjects"]["value"], json!([]));
    assert_eq!(reset.1["mcpOAuthAllowedEmails"]["value"], json!([]));

    for (body, code) in [
        (r#"{"archiveRetentionDays":0}"#, "InvalidInput"),
        (r#"{}"#, "InvalidInput"),
        (r#"{"mcpOAuthAllowedSubjects":[""]}"#, "InvalidInput"),
        (r#"{"unknownSetting":true}"#, "BadRequest"),
    ] {
        let rejected = hub.patch_admin("/v1/settings/runtime", Some(body)).await;
        assert_eq!(rejected.0, 400, "{body}: {}", rejected.1);
        assert_eq!(rejected.1["error"], code, "{body}: {}", rejected.1);
    }
}

#[tokio::test]
async fn runtime_settings_refuse_an_empty_oauth_allowlist_when_oauth_is_configured() {
    let hub = common::start_with_config(|config| {
        config.mcp = hub::McpConfig {
            enabled: true,
            mode: protocol::McpMode::ReadOnly,
            allow_admin_token: false,
            oauth: Some(hub::McpOAuthConfig {
                issuer: "https://id.example.test".to_owned(),
                public_resource_url: "https://hub.example.test".to_owned(),
                audience: None,
                jwks_url: None,
                allowed_subjects: vec!["alice".to_owned()],
                allowed_emails: vec![],
            }),
        };
    })
    .await;
    let rejected = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"mcpOAuthAllowedSubjects":[],"mcpOAuthAllowedEmails":[]}"#),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    assert!(rejected.1["message"]
        .as_str()
        .unwrap()
        .contains("cannot both be empty"));
    let read = hub.get_admin("/v1/settings/runtime").await;
    assert_eq!(read.1["mcpOAuthAllowedSubjects"]["value"], json!(["alice"]));
    assert_eq!(read.1["mcpOAuthAllowedSubjects"]["source"], "default");
}

#[tokio::test]
async fn auto_approve_enrollment_code_approves_only_that_pairing() {
    let hub = start().await;
    let (status, issued) = hub
        .post_admin(
            "/v1/enrollment-codes",
            None,
            Some(r#"{"ttlSeconds":600,"suggestedWorkerId":"0000000000000000","autoApprove":true}"#),
        )
        .await;
    assert_eq!(status, 200, "{issued}");
    assert_eq!(issued["autoApprove"], true);
    assert_eq!(issued["suggestedWorkerId"], "0000000000000000");
    let pair_body = json!({"enrollmentCode": issued["enrollmentCode"]}).to_string();
    let (status, paired) = hub
        .request("POST", "/v1/worker/pair", None, None, Some(&pair_body))
        .await;
    assert_eq!(status, 200, "{paired}");
    assert_eq!(paired["workerId"], "0000000000000000");
    let detail = hub.get_admin("/v1/workers/0000000000000000").await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["worker"]["approval"], "approved");
    let (_, policy) = hub.get_admin("/v1/settings/security-trust").await;
    assert_eq!(policy["requireWorkerApproval"], true);

    let (status, ordinary) = hub
        .post_admin(
            "/v1/enrollment-codes",
            None,
            Some(r#"{"ttlSeconds":600,"suggestedWorkerId":"1111111111110000"}"#),
        )
        .await;
    assert_eq!(status, 200, "{ordinary}");
    assert_eq!(ordinary["autoApprove"], false);
    let pair_body = json!({"enrollmentCode": ordinary["enrollmentCode"]}).to_string();
    let (status, paired) = hub
        .request("POST", "/v1/worker/pair", None, None, Some(&pair_body))
        .await;
    assert_eq!(status, 200, "{paired}");
    let detail = hub.get_admin("/v1/workers/1111111111110000").await;
    assert_eq!(detail.1["worker"]["approval"], "pending");
}

#[tokio::test]
async fn pairing_code_redemption_is_single_use_and_expired_codes_are_rejected() {
    let hub = start().await;
    let (status, issued) = hub
        .post_admin(
            "/v1/enrollment-codes",
            None,
            Some(r#"{"ttlSeconds":600,"suggestedWorkerId":"0000000000000000"}"#),
        )
        .await;
    assert_eq!(status, 200, "{issued}");
    let pair_body = json!({"enrollmentCode": issued["enrollmentCode"]}).to_string();
    let (status, paired) = hub
        .request("POST", "/v1/worker/pair", None, None, Some(&pair_body))
        .await;
    assert_eq!(status, 200, "{paired}");
    assert_eq!(paired["workerId"], "0000000000000000");
    let credential = paired["credential"].as_str().unwrap();

    let replay = hub
        .request("POST", "/v1/worker/pair", None, None, Some(&pair_body))
        .await;
    assert_eq!(replay.0, 401, "{}", replay.1);
    assert_eq!(replay.1["error"], "Unauthorized");
    assert_eq!(
        hub.get_as("/v1/spaces", credential).await.0,
        200,
        "the winning credential remains active"
    );

    // Create an already-expired code directly at the Store boundary so the HTTP contract
    // is deterministic without sleeping for the one-second minimum TTL.
    let expired_worker = WorkerId::new("2222222222220000").unwrap();
    let expired = hub
        .store()
        .create_enrollment_code(
            Some(1),
            Some(expired_worker),
            false,
            protocol::now_ms() - 2_000,
        )
        .await
        .unwrap();
    let expired_body = json!({"enrollmentCode": expired.enrollment_code}).to_string();
    let denied = hub
        .request("POST", "/v1/worker/pair", None, None, Some(&expired_body))
        .await;
    assert_eq!(denied.0, 401, "{}", denied.1);
    assert_eq!(denied.1["error"], "Unauthorized");
    assert_eq!(hub.get_admin("/v1/workers/2222222222220000").await.0, 404);
}
