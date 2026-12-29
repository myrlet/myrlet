//! Role (Task Blueprint) CRUD authorization and submit-time resolution over HTTP.

#![allow(unused_imports)]

use crate::common::{self, *};

async fn put(hub: &Hub, path: &str, token: &str, body: &str) -> (u16, Value) {
    hub.request("PUT", path, Some(token), None, Some(body))
        .await
}

#[tokio::test]
async fn role_crud_enforces_auth_and_validates_references() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;

    let anonymous = hub.request("GET", "/v1/roles", None, None, None).await;
    assert_eq!(anonymous.0, 401, "{}", anonymous.1);
    let anonymous_write = put(&hub, "/v1/roles/reviewer", "", r#"{"description":"x"}"#).await;
    assert_eq!(anonymous_write.0, 401, "{}", anonymous_write.1);

    // A worker-tier principal cannot read or write Roles, and tier checks happen before
    // malformed-path or existence responses.
    let worker_read = hub.get_as("/v1/roles", &credential).await;
    assert_eq!(worker_read.0, 403, "{}", worker_read.1);
    let worker_read_one = hub.get_as("/v1/roles/missing", &credential).await;
    assert_eq!(worker_read_one.0, 403, "{}", worker_read_one.1);
    let worker_write = put(&hub, "/v1/roles/reviewer", &credential, r#"{}"#).await;
    assert_eq!(worker_write.0, 403, "{}", worker_write.1);
    assert_eq!(worker_write.1["requiredTier"], "admin");

    // Admin validation: malformed names, missing promptKey, missing Space, body name mismatch.
    let bad_name = put(&hub, "/v1/roles/Reviewer", common::ADMIN, r#"{}"#).await;
    assert_eq!(bad_name.0, 400, "{}", bad_name.1);
    assert_eq!(bad_name.1["error"], "InvalidInput");
    let missing_prompt = put(
        &hub,
        "/v1/roles/reviewer",
        common::ADMIN,
        r#"{"promptKey":"review"}"#,
    )
    .await;
    assert_eq!(missing_prompt.0, 400, "{}", missing_prompt.1);
    assert_eq!(missing_prompt.1["error"], "InvalidInput");
    assert_eq!(
        put(
            &hub,
            "/v1/prompts/review",
            common::ADMIN,
            r#"{"text":"Review instructions."}"#
        )
        .await
        .0,
        200
    );
    let missing_space = put(
        &hub,
        "/v1/roles/reviewer",
        common::ADMIN,
        r#"{"spaceId":"absent"}"#,
    )
    .await;
    assert_eq!(missing_space.0, 400, "{}", missing_space.1);
    let mismatch = put(
        &hub,
        "/v1/roles/reviewer",
        common::ADMIN,
        r#"{"name":"other"}"#,
    )
    .await;
    assert_eq!(mismatch.0, 400, "{}", mismatch.1);

    let created = put(
        &hub,
        "/v1/roles/reviewer",
        common::ADMIN,
        r#"{
            "description":"Reviews changes",
            "promptKey":"review",
            "tags":["review-team"],
            "routing":{"preferredExecutorKind":"codex"},
            "execution":{"completionPolicy":"manual","timeoutSeconds":900}
        }"#,
    )
    .await;
    assert_eq!(created.0, 200, "{}", created.1);
    assert_eq!(created.1["name"], "reviewer");
    assert_eq!(created.1["description"], "Reviews changes");
    assert_eq!(created.1["promptKey"], "review");
    assert!(created.1["spaceId"].is_null());
    assert_eq!(created.1["tags"], json!(["review-team"]));
    assert_eq!(created.1["routing"]["preferredExecutorKind"], "codex");
    assert_eq!(created.1["execution"]["completionPolicy"], "manual");
    assert_eq!(created.1["execution"]["timeoutSeconds"], 900);
    let created_at = created.1["createdAtMs"].clone();
    assert_eq!(created.1["updatedAtMs"], created_at);

    let list = hub.get_admin("/v1/roles").await;
    assert_eq!(list.0, 200, "{}", list.1);
    assert_eq!(list.1["roles"].as_array().unwrap().len(), 1);
    assert_eq!(list.1["roles"][0]["name"], "reviewer");
    let one = hub.get_admin("/v1/roles/reviewer").await;
    assert_eq!(one.0, 200, "{}", one.1);
    assert_eq!(one.1, created.1);

    // Owner may read but not write.
    hub.approve(&worker_id).await;
    hub.set_tier(&worker_id, "owner").await;
    let owner_list = hub.get_as("/v1/roles", &credential).await;
    assert_eq!(owner_list.0, 200, "{}", owner_list.1);
    assert_eq!(hub.get_as("/v1/roles/reviewer", &credential).await.0, 200);
    let owner_write = put(&hub, "/v1/roles/reviewer", &credential, r#"{}"#).await;
    assert_eq!(owner_write.0, 403, "{}", owner_write.1);
    assert_eq!(owner_write.1["requiredTier"], "admin");
    let owner_delete = delete(&hub, "/v1/roles/reviewer", &credential).await;
    assert_eq!(owner_delete.0, 403, "{}", owner_delete.1);

    let replaced = put(
        &hub,
        "/v1/roles/reviewer",
        common::ADMIN,
        r#"{"description":"Updated","promptKey":"review"}"#,
    )
    .await;
    assert_eq!(replaced.0, 200, "{}", replaced.1);
    assert_eq!(replaced.1["createdAtMs"], created_at);
    assert_eq!(replaced.1["description"], "Updated");

    let removed = delete(&hub, "/v1/roles/reviewer", common::ADMIN).await;
    assert_eq!(removed.0, 200, "{}", removed.1);
    assert_eq!(removed.1["name"], "reviewer");
    assert_eq!(removed.1["removed"], true);
    assert_eq!(hub.get_admin("/v1/roles/reviewer").await.0, 404);
    assert_eq!(
        delete(&hub, "/v1/roles/reviewer", common::ADMIN).await.0,
        404
    );
}

#[tokio::test]
async fn submit_resolves_role_prompt_and_handle_without_mutating_snapshot() {
    let hub = start().await;
    assert_eq!(
        hub.post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"reviews","name":"Reviews"}"#)
        )
        .await
        .0,
        201
    );
    assert_eq!(
        put(
            &hub,
            "/v1/prompts/review",
            common::ADMIN,
            r#"{"text":"NAMED REVIEW"}"#
        )
        .await
        .0,
        200
    );
    assert_eq!(
        put(
            &hub,
            "/v1/roles/reviewer",
            common::ADMIN,
            r#"{
                "promptKey":"review",
                "spaceId":"reviews",
                "tags":["review-team"],
                "routing":{"preferredExecutorKind":"codex"},
                "execution":{"preferredModel":"model-1","timeoutSeconds":900,
                             "completionPolicy":"manual"}
            }"#
        )
        .await
        .0,
        200
    );

    let submitted = hub
        .post_admin(
            "/v1/tasks",
            Some("role-task"),
            Some(
                &json!({
                    "title": "Review the change",
                    "prompt": "TASK BODY",
                    "role": "reviewer",
                    "handle": "review-a",
                    "tags": ["urgent"],
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(submitted.0, 201, "{}", submitted.1);
    let task_id = submitted.1["task"]["id"].as_str().unwrap().to_string();
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.0, 200, "{}", shown.1);
    let task = &shown.1["task"]["task"];
    assert_eq!(task["spaceId"], "reviews");
    assert_eq!(task["prompt"], "NAMED REVIEW\n\nTASK BODY");
    assert_eq!(
        task["tags"],
        json!(["urgent", "review-team", "role:reviewer"])
    );
    assert_eq!(task["routing"]["preferredExecutorKind"], "codex");
    assert_eq!(task["execution"]["preferredModel"], "model-1");
    assert_eq!(task["execution"]["timeoutSeconds"], 900);
    assert_eq!(task["execution"]["completionPolicy"], "manual");
    assert_eq!(task["handle"], "review-a");
    assert_eq!(task["role"], "reviewer");

    // A duplicate active handle in the same Space is rejected; another Space is independent.
    let duplicate = hub
        .post_admin(
            "/v1/tasks",
            Some("role-task-duplicate"),
            Some(
                &json!({
                    "title": "Duplicate",
                    "prompt": "body",
                    "role": "reviewer",
                    "handle": "review-a",
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(duplicate.0, 400, "{}", duplicate.1);
    assert_eq!(duplicate.1["error"], "InvalidInput");
    let other_space = hub
        .post_admin(
            "/v1/tasks",
            Some("review-a-general"),
            Some(r#"{"title":"Other","prompt":"body","handle":"review-a"}"#),
        )
        .await;
    assert_eq!(other_space.0, 201, "{}", other_space.1);

    // Reserved and malformed handles are rejected at the wire boundary as invalid input.
    for handle in [
        "owner", "admin", "all", "task", "Bad", "-bad", "bad-", "a_b",
    ] {
        let rejected = hub
            .post_admin(
                "/v1/tasks",
                Some(&format!("bad-handle-{handle}")),
                Some(&json!({"title":"Bad","prompt":"body","handle":handle}).to_string()),
            )
            .await;
        assert_eq!(rejected.0, 400, "{handle}: {}", rejected.1);
        assert_eq!(
            rejected.1["error"], "InvalidInput",
            "{handle}: {}",
            rejected.1
        );
    }

    // Editing the Role or its Named Prompt does not mutate the submitted snapshot.
    assert_eq!(
        put(
            &hub,
            "/v1/roles/reviewer",
            common::ADMIN,
            r#"{"description":"changed"}"#
        )
        .await
        .0,
        200
    );
    assert_eq!(
        put(
            &hub,
            "/v1/prompts/review",
            common::ADMIN,
            r#"{"text":"CHANGED PROMPT"}"#
        )
        .await
        .0,
        200
    );
    let unchanged = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(unchanged.1["task"]["task"], *task);
    assert_eq!(
        unchanged.1["task"]["task"]["prompt"],
        "NAMED REVIEW\n\nTASK BODY"
    );

    // Deleting the Role leaves the snapshot intact but breaks new resolution.
    assert_eq!(
        delete(&hub, "/v1/roles/reviewer", common::ADMIN).await.0,
        200
    );
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["task"],
        *task
    );
    let missing_role = hub
        .post_admin(
            "/v1/tasks",
            Some("missing-role"),
            Some(r#"{"title":"Missing","prompt":"body","role":"reviewer"}"#),
        )
        .await;
    assert_eq!(missing_role.0, 400, "{}", missing_role.1);

    // Cancelling the first Task frees its handle for reuse in the same Space.
    let cancel = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/cancel"),
            Some("cancel-role-task"),
            Some(r#"{}"#),
        )
        .await;
    assert_eq!(cancel.0, 200, "{}", cancel.1);
    let reused = hub
        .post_admin(
            "/v1/tasks",
            Some("reuse-handle"),
            Some(r#"{"title":"Reuse","prompt":"body","spaceId":"reviews","handle":"review-a"}"#),
        )
        .await;
    assert_eq!(reused.0, 201, "{}", reused.1);
}

#[tokio::test]
async fn role_bounds_hold() {
    let hub = start().await;
    let max_name = "a".repeat(59);
    assert_eq!(
        put(&hub, &format!("/v1/roles/{max_name}"), common::ADMIN, "{}")
            .await
            .0,
        200
    );
    let over = "a".repeat(60);
    let oversized_name = put(&hub, &format!("/v1/roles/{over}"), common::ADMIN, "{}").await;
    assert_eq!(oversized_name.0, 400, "{}", oversized_name.1);
    assert_eq!(oversized_name.1["error"], "InvalidInput");

    let submitted = hub
        .post_admin(
            "/v1/tasks",
            Some("max-role"),
            Some(&json!({"title": "Max", "prompt": "p", "role": max_name}).to_string()),
        )
        .await;
    assert_eq!(submitted.0, 201, "{}", submitted.1);

    let mut tags: Vec<String> = (0..64).map(|index| format!("tag-{index}")).collect();
    let too_many = put(
        &hub,
        "/v1/roles/too-many",
        common::ADMIN,
        &json!({"tags": tags}).to_string(),
    )
    .await;
    assert_eq!(too_many.0, 400, "{}", too_many.1);
    tags.pop();
    tags.push("role:too-many".to_string());
    assert_eq!(
        put(
            &hub,
            "/v1/roles/too-many",
            common::ADMIN,
            &json!({"tags": tags}).to_string(),
        )
        .await
        .0,
        200
    );
    let full = hub
        .post_admin(
            "/v1/tasks",
            Some("full-tags"),
            Some(&json!({"title": "Full", "prompt": "p", "role": "too-many"}).to_string()),
        )
        .await;
    assert_eq!(full.0, 201, "{}", full.1);
    let id = full.1["task"]["id"].as_str().unwrap().to_string();
    let shown = hub.get_admin(&format!("/v1/tasks/{id}")).await;
    assert_eq!(
        shown.1["task"]["task"]["tags"].as_array().unwrap().len(),
        64
    );
}

#[tokio::test]
async fn snapshot_and_task_list_expose_optional_role() {
    let hub = start().await;
    assert_eq!(
        put(&hub, "/v1/roles/reviewer", common::ADMIN, "{}").await.0,
        200
    );
    let with_role = hub
        .post_admin(
            "/v1/tasks",
            Some("summary-role"),
            Some(r#"{"title":"With role","prompt":"body","role":"reviewer"}"#),
        )
        .await;
    assert_eq!(with_role.0, 201, "{}", with_role.1);
    let with_role_id = with_role.1["task"]["id"].as_str().unwrap().to_string();
    let plain = hub
        .post_admin(
            "/v1/tasks",
            Some("summary-plain"),
            Some(r#"{"title":"Plain","prompt":"body"}"#),
        )
        .await;
    assert_eq!(plain.0, 201, "{}", plain.1);
    let plain_id = plain.1["task"]["id"].as_str().unwrap().to_string();

    let snapshot = hub.get_admin("/v1/snapshot").await;
    assert_eq!(snapshot.0, 200, "{}", snapshot.1);
    let snapshot_task = |id: &str| {
        snapshot.1["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == id)
            .unwrap()
    };
    assert_eq!(snapshot_task(&with_role_id)["role"], "reviewer");
    assert!(snapshot_task(&plain_id)["role"].is_null());

    let listed = hub.get_admin("/v1/tasks?limit=10").await;
    assert_eq!(listed.0, 200, "{}", listed.1);
    let listed_task = |id: &str| {
        listed.1["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == id)
            .unwrap()
    };
    assert_eq!(listed_task(&with_role_id)["role"], "reviewer");
    assert!(listed_task(&plain_id)["role"].is_null());
}

#[tokio::test]
async fn role_validation_rejects_invalid_executor_alias_and_timeout() {
    let hub = start().await;

    let invalid_alias = put(
        &hub,
        "/v1/roles/bad-alias",
        common::ADMIN,
        r#"{"routing":{"preferredExecutorName":"Not An Alias"}}"#,
    )
    .await;
    assert_eq!(invalid_alias.0, 400, "{}", invalid_alias.1);
    assert_eq!(invalid_alias.1["error"], "InvalidInput");
    assert!(invalid_alias.1["message"]
        .as_str()
        .unwrap()
        .contains("preferredExecutorName"));
    assert_eq!(hub.get_admin("/v1/roles/bad-alias").await.0, 404);

    let invalid_timeout = put(
        &hub,
        "/v1/roles/bad-timeout",
        common::ADMIN,
        &json!({
            "execution": {
                "timeoutSeconds": i64::MAX as u64 / 1_000 + 1
            }
        })
        .to_string(),
    )
    .await;
    assert_eq!(invalid_timeout.0, 400, "{}", invalid_timeout.1);
    assert_eq!(invalid_timeout.1["error"], "InvalidInput");
    assert!(invalid_timeout.1["message"]
        .as_str()
        .unwrap()
        .contains("timeoutSeconds"));
    assert_eq!(hub.get_admin("/v1/roles/bad-timeout").await.0, 404);
}
