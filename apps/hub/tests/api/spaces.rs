#![allow(unused_imports)]

use crate::common::{self, *};

#[tokio::test]
async fn the_default_catalog_is_admin_writable_and_owner_readable() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;

    let admin = hub.get_admin("/v1/spaces").await;
    assert_eq!(admin.0, 200, "{}", admin.1);
    assert_eq!(admin.1["spaces"][0]["id"], "general");

    // A pending Worker has no implicit general access and sees an empty catalog.
    let pending_read = hub.get_as("/v1/spaces", &credential).await;
    assert_eq!(pending_read.0, 200, "{}", pending_read.1);
    assert_eq!(pending_read.1["spaces"], json!([]));

    // An approved Worker discovers the shared general Space.
    hub.approve(&worker_id).await;
    let worker_read = hub.get_as("/v1/spaces", &credential).await;
    assert_eq!(worker_read.0, 200, "{}", worker_read.1);
    assert_eq!(worker_read.1["spaces"][0]["id"], "general");

    // An owner-tier principal may read but never write.
    hub.set_tier(&worker_id, "owner").await;
    let owner_read = hub.get_as("/v1/spaces", &credential).await;
    assert_eq!(owner_read.0, 200, "{}", owner_read.1);
    let owner_write = hub
        .request(
            "POST",
            "/v1/spaces",
            Some(&credential),
            None,
            Some(r#"{"id":"ops","name":"Ops"}"#),
        )
        .await;
    assert_eq!(owner_write.0, 403);
    assert_eq!(owner_write.1["requiredTier"], "admin");
}

#[tokio::test]
async fn admin_crud_validates_and_protects_entries() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops","name":"Operations"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["id"], "ops");

    let duplicate = hub
        .post_admin("/v1/spaces", None, Some(r#"{"id":"ops","name":"Again"}"#))
        .await;
    assert_eq!(duplicate.0, 409);
    assert_eq!(duplicate.1["error"], "SpaceExists");

    let bad_id = hub
        .post_admin("/v1/spaces", None, Some(r#"{"id":"not valid","name":"x"}"#))
        .await;
    assert_eq!(bad_id.0, 400);
    assert_eq!(bad_id.1["error"], "InvalidInput");
    for id in [".", ".."] {
        let body = json!({ "id": id, "name": "x" }).to_string();
        let dotted = hub.post_admin("/v1/spaces", None, Some(&body)).await;
        assert_eq!(dotted.0, 400, "{id} cannot round-trip a URL path segment");
        assert_eq!(dotted.1["error"], "InvalidInput");
    }

    // `+` and `:` are valid id bytes and round-trip through path and query encoding.
    let encoded = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops+prod:one","name":"Ops Prod"}"#),
        )
        .await;
    assert_eq!(encoded.0, 201, "{}", encoded.1);
    let read = hub.get_admin("/v1/spaces/ops%2Bprod%3Aone").await;
    assert_eq!(read.0, 200, "{}", read.1);
    assert_eq!(read.1["id"], "ops+prod:one");

    let patched = hub
        .request(
            "PATCH",
            "/v1/spaces/ops",
            Some(common::ADMIN),
            None,
            Some(r#"{"name":"Build Ops"}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    assert_eq!(patched.1["name"], "Build Ops");

    let protected = hub.delete_admin("/v1/spaces/general").await;
    assert_eq!(protected.0, 409);
    assert_eq!(protected.1["error"], "SpaceProtected");

    let deleted = hub.delete_admin("/v1/spaces/ops").await;
    assert_eq!(deleted.0, 200, "{}", deleted.1);
    assert_eq!(deleted.1["removed"], true);
    assert_eq!(hub.get_admin("/v1/spaces/ops").await.0, 404);
}

#[tokio::test]
async fn tasks_must_reference_an_existing_space_and_block_its_deletion() {
    let hub = start().await;
    assert_eq!(
        create_task(&hub, "bad", "missing").await.0,
        400,
        "an unknown spaceId is invalid input"
    );

    let created = hub
        .post_admin("/v1/spaces", None, Some(r#"{"id":"ops","name":"Ops"}"#))
        .await;
    assert_eq!(created.0, 201);

    assert_eq!(create_task(&hub, "good", "ops").await.0, 201);
    let in_use = hub.delete_admin("/v1/spaces/ops").await;
    assert_eq!(in_use.0, 409);
    assert_eq!(in_use.1["error"], "SpaceInUse");

    let filtered = hub.get_admin("/v1/tasks?spaceId=ops").await;
    assert_eq!(filtered.0, 200);
    assert_eq!(filtered.1["totalTasks"], 1);
    assert_eq!(filtered.1["tasks"][0]["spaceId"], "ops");

    // `+` and `:` survive the query encoding as one exact space filter value.
    let encoded = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops+prod:one","name":"Ops Prod"}"#),
        )
        .await;
    assert_eq!(encoded.0, 201);
    assert_eq!(create_task(&hub, "encoded", "ops+prod:one").await.0, 201);
    let filtered = hub.get_admin("/v1/tasks?spaceId=ops%2Bprod%3Aone").await;
    assert_eq!(filtered.0, 200, "{}", filtered.1);
    assert_eq!(filtered.1["totalTasks"], 1);
    assert_eq!(filtered.1["tasks"][0]["spaceId"], "ops+prod:one");
}

async fn create_task(hub: &Hub, key: &str, space_id: &str) -> (u16, serde_json::Value) {
    let body = json!({
        "title": key,
        "prompt": "p",
        "spaceId": space_id,
    })
    .to_string();
    hub.post_admin("/v1/tasks", Some(key), Some(&body)).await
}

#[tokio::test]
async fn schedule_definitions_block_space_deletion_until_removed() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops","name":"Operations"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    let body = json!({
        "name": "Space work",
        "definition": {
            "title": "Scheduled work",
            "prompt": "do the work",
            "spaceId": "ops",
        },
        "nextTriggerAtMs": protocol::now_ms() + 60_000,
    })
    .to_string();
    let schedule = hub
        .post_admin("/v1/schedules", Some("space-schedule"), Some(&body))
        .await;
    assert_eq!(schedule.0, 201, "{}", schedule.1);
    let schedule_id = schedule.1["id"].as_str().unwrap().to_string();
    assert_eq!(hub.get_admin("/v1/tasks").await.1["totalTasks"], 0);

    let in_use = hub.delete_admin("/v1/spaces/ops").await;
    assert_eq!(in_use.0, 409, "{}", in_use.1);
    assert_eq!(in_use.1["error"], "SpaceInUse");
    assert_eq!(hub.get_admin("/v1/spaces/ops").await.0, 200);

    let removed = hub
        .request(
            "DELETE",
            &format!("/v1/schedules/{schedule_id}"),
            Some(common::ADMIN),
            Some("delete-space-schedule"),
            None,
        )
        .await;
    assert_eq!(removed.0, 200, "{}", removed.1);
    assert_eq!(removed.1["removed"], true);
    let freed = hub.delete_admin("/v1/spaces/ops").await;
    assert_eq!(freed.0, 200, "{}", freed.1);
    assert_eq!(freed.1["removed"], true);
}

#[tokio::test]
async fn space_grants_are_admin_managed_and_drive_worker_discovery() {
    let hub = start().await;
    let (status, _) = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops","name":"Operations"}"#),
        )
        .await;
    assert_eq!(status, 201);
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;

    // General is visible to an approved Worker; another Space is concealed.
    let spaces = hub.get_as("/v1/spaces", &credential).await;
    assert_eq!(spaces.0, 200, "{}", spaces.1);
    assert_eq!(spaces.1["spaces"].as_array().unwrap().len(), 1);
    assert_eq!(spaces.1["spaces"][0]["id"], "general");
    let hidden = hub.get_as("/v1/spaces/ops", &credential).await;
    assert_eq!(hidden.0, 404, "{}", hidden.1);

    // Only Admin may grant, change, or revoke; Owner may inspect.
    let denied = hub
        .request(
            "PUT",
            &format!("/v1/spaces/ops/grants/{worker_id}"),
            Some(&credential),
            None,
            Some(r#"{"level":"read"}"#),
        )
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
    assert_eq!(denied.1["requiredTier"], "admin");
    let created = hub
        .request(
            "PUT",
            &format!("/v1/spaces/ops/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(r#"{"level":"read"}"#),
        )
        .await;
    assert_eq!(created.0, 200, "{}", created.1);
    assert_eq!(created.1["spaceId"], "ops");
    assert_eq!(created.1["workerId"], worker_id);
    assert_eq!(created.1["level"], "read");
    let repeated = hub
        .request(
            "PUT",
            &format!("/v1/spaces/ops/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(r#"{"level":"read"}"#),
        )
        .await;
    assert_eq!(repeated.0, 200, "{}", repeated.1);
    assert_eq!(repeated.1, created.1);

    // The Worker now discovers the Space and reads its catalog entry.
    let spaces = hub.get_as("/v1/spaces", &credential).await;
    assert_eq!(spaces.0, 200, "{}", spaces.1);
    let ids: Vec<&str> = spaces.1["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|space| space["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["general", "ops"]);
    let opened = hub.get_as("/v1/spaces/ops", &credential).await;
    assert_eq!(opened.0, 200, "{}", opened.1);
    assert_eq!(opened.1["name"], "Operations");

    // Workers cannot inspect grants; Owner can read the grant list.
    let worker_list = hub.get_as("/v1/spaces/ops/grants", &credential).await;
    assert_eq!(worker_list.0, 403, "{}", worker_list.1);
    let (owner_id, owner_credential) = hub.pair().await;
    hub.approve(&owner_id).await;
    hub.set_tier(&owner_id, "owner").await;
    let owner_list = hub.get_as("/v1/spaces/ops/grants", &owner_credential).await;
    assert_eq!(owner_list.0, 200, "{}", owner_list.1);
    assert_eq!(owner_list.1["spaceId"], "ops");
    assert_eq!(owner_list.1["grants"][0]["workerId"], worker_id);
    assert_eq!(owner_list.1["grants"][0]["level"], "read");

    // Updates are ordered and validated.
    let changed = hub
        .request(
            "PUT",
            &format!("/v1/spaces/ops/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(r#"{"level":"collaborate"}"#),
        )
        .await;
    assert_eq!(changed.0, 200, "{}", changed.1);
    assert_eq!(changed.1["level"], "collaborate");
    assert_eq!(changed.1["createdAtMs"], created.1["createdAtMs"]);
    for (path, body, status) in [
        (
            "/v1/spaces/ops/grants/00000000000A0000",
            r#"{"level":"read"}"#,
            404,
        ),
        (
            "/v1/spaces/missing/grants/0000000000000000",
            r#"{"level":"read"}"#,
            404,
        ),
        (
            "/v1/spaces/ops/grants/0000000000000000",
            r#"{"level":"owner"}"#,
            400,
        ),
        (
            "/v1/spaces/ops/grants/0000000000000000",
            r#"{"level":"execute"}"#,
            400,
        ),
        (
            "/v1/spaces/general/grants/0000000000000000",
            r#"{"level":"read"}"#,
            400,
        ),
    ] {
        let response = hub
            .request("PUT", path, Some(ADMIN), None, Some(body))
            .await;
        assert_eq!(response.0, status, "{path}: {}", response.1);
    }

    // Revocation removes visibility; an absent grant is `404`; general cannot be revoked.
    let revoked = hub
        .delete_admin(&format!("/v1/spaces/ops/grants/{worker_id}"))
        .await;
    assert_eq!(revoked.0, 200, "{}", revoked.1);
    assert_eq!(revoked.1["removed"], true);
    let hidden = hub.get_as("/v1/spaces/ops", &credential).await;
    assert_eq!(hidden.0, 404, "{}", hidden.1);
    let missing = hub
        .delete_admin(&format!("/v1/spaces/ops/grants/{worker_id}"))
        .await;
    assert_eq!(missing.0, 404, "{}", missing.1);
    let general = hub
        .delete_admin("/v1/spaces/general/grants/0000000000000000")
        .await;
    assert_eq!(general.0, 400, "{}", general.1);
}

#[tokio::test]
async fn cross_space_dependencies_are_rejected_on_submit_edit_and_import() {
    let hub = start().await;
    let (status, _) = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops","name":"Operations"}"#),
        )
        .await;
    assert_eq!(status, 201);
    let general = hub
        .post_admin(
            "/v1/tasks",
            Some("general"),
            Some(r#"{"title":"General","prompt":"p"}"#),
        )
        .await
        .1["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ops = hub
        .post_admin(
            "/v1/tasks",
            Some("ops"),
            Some(r#"{"title":"Ops","prompt":"p","spaceId":"ops"}"#),
        )
        .await
        .1["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let cross = hub
        .post_admin(
            "/v1/tasks",
            Some("cross"),
            Some(
                &json!({
                    "title": "Cross",
                    "prompt": "p",
                    "spaceId": "ops",
                    "dependencies": [{ "taskId": general, "condition": "idle" }],
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(cross.0, 400, "{}", cross.1);
    assert_eq!(cross.1["error"], "InvalidInput");

    let edit = hub
        .request(
            "PATCH",
            &format!("/v1/tasks/{general}"),
            Some(ADMIN),
            Some("cross-edit"),
            Some(
                &json!({
                    "dependencies": [{ "taskId": ops, "condition": "finished" }]
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(edit.0, 400, "{}", edit.1);
    assert_eq!(edit.1["error"], "InvalidInput");

    let bundle = hub
        .post_admin(
            "/v1/task-bundles/import",
            Some("cross-bundle"),
            Some(
                &json!({
                    "tasks": [
                        { "clientRef": "a", "title": "A", "prompt": "p", "spaceId": "general" },
                        {
                            "clientRef": "b",
                            "title": "B",
                            "prompt": "p",
                            "spaceId": "ops",
                            "dependencies": [{ "taskId": "a" }]
                        }
                    ]
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(bundle.0, 400, "{}", bundle.1);
    assert_eq!(bundle.1["error"], "InvalidInput");

    // Structured conditions are serialized on reads and an omitted condition means finished.
    let idle_dependent = hub
        .post_admin(
            "/v1/tasks",
            Some("idle-dependent"),
            Some(
                &json!({
                    "title": "Idle dependent",
                    "prompt": "p",
                    "dependencies": [{ "taskId": general, "condition": "idle" }],
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(idle_dependent.0, 201, "{}", idle_dependent.1);
    assert_eq!(idle_dependent.1["task"]["status"], "held");
    let id = idle_dependent.1["task"]["id"].as_str().unwrap();
    let detail = hub.get_admin(&format!("/v1/tasks/{id}")).await;
    assert_eq!(
        detail.1["task"]["task"]["dependencies"],
        json!([{ "taskId": general, "condition": "idle" }])
    );
    assert_eq!(
        detail.1["task"]["blockedBy"],
        json!([{ "taskId": general, "status": "queued", "condition": "idle" }])
    );
}

#[tokio::test]
async fn claim_conceals_inaccessible_tasks_and_put_grant_rejects_revoked_workers() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops","name":"Operations"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("ops-task"),
            Some(r#"{"title":"Ops","prompt":"p","spaceId":"ops"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    let missing = "0000000000000000";

    let (worker_id, credential) = hub.pair().await;
    let (_socket, connection) = hub.connect(&worker_id, &credential).await;
    hub.approve(&worker_id).await;

    // A Task outside the Worker's Space visibility is concealed as missing.
    for id in [task_id.as_str(), missing] {
        let (status, response) = hub
            .post_worker(
                "/v1/worker/claim",
                &credential,
                &connection,
                &claim_body(id),
            )
            .await;
        assert_eq!(status, 404, "claim {id}: {response}");
        assert_eq!(response["error"], "NotFound", "claim {id}: {response}");
    }

    // A read grant makes the Task visible but still denies claim admission.
    let granted = hub
        .request(
            "PUT",
            &format!("/v1/spaces/ops/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(r#"{"level":"read"}"#),
        )
        .await;
    assert_eq!(granted.0, 200, "{}", granted.1);
    let (status, response) = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(status, 403, "{}", response);
    assert_eq!(response["error"], "Forbidden", "{}", response);

    // A revoked credential is rejected for both existing and missing Task IDs.
    let revoked = hub
        .post_admin(&format!("/v1/workers/{worker_id}/revoke"), None, None)
        .await;
    assert_eq!(revoked.0, 204, "{}", revoked.1);
    for id in [task_id.as_str(), missing] {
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

    // Admin cannot grant a revoked Worker access.
    let denied = hub
        .request(
            "PUT",
            &format!("/v1/spaces/ops/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(r#"{"level":"read"}"#),
        )
        .await;
    assert_eq!(denied.0, 404, "{}", denied.1);
    assert_eq!(denied.1["error"], "NotFound", "{}", denied.1);
}
