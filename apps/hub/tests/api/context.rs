//! Scoped Prompt management and claim delivery over HTTP.

use protocol::MAX_CONTEXT_BYTES;
use std::time::Duration;

use serde_json::{json, Value};

use crate::common::{self, *};

async fn put(hub: &Hub, path: &str, body: &str) -> (u16, Value) {
    hub.request("PUT", path, Some(common::ADMIN), None, Some(body))
        .await
}

#[tokio::test]
async fn admin_cruds_scoped_prompts_and_a_claim_captures_the_three() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;

    let created = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"release-1","name":"Release 1"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    // Same name across scopes: the Hub Prompt and a Space id may coincide.
    let hub_prompt = put(&hub, "/v1/prompts/hub", r#"{"text":"Hub instructions."}"#).await;
    assert_eq!(hub_prompt.0, 200, "{}", hub_prompt.1);
    assert_eq!(hub_prompt.1["id"], "hub");
    assert_eq!(hub_prompt.1["name"], "myrlet");
    assert_eq!(hub_prompt.1["text"], "Hub instructions.");
    assert_eq!(hub_prompt.1["isDefault"], false);
    let space_prompt = put(
        &hub,
        "/v1/prompts/space:release-1",
        r#"{"text":"Release context."}"#,
    )
    .await;
    assert_eq!(space_prompt.0, 200, "{}", space_prompt.1);
    assert_eq!(space_prompt.1["id"], "space:release-1");
    assert_eq!(space_prompt.1["name"], "release-1");
    let worker_prompt = put(
        &hub,
        &format!("/v1/prompts/worker:{worker_id}"),
        r#"{"text":"Worker constraints."}"#,
    )
    .await;
    assert_eq!(worker_prompt.0, 200, "{}", worker_prompt.1);

    let list = hub.get_admin("/v1/prompts").await;
    assert_eq!(list.0, 200);
    let prompts = list.1["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 3);
    assert_eq!(prompts[0]["id"], "hub");
    assert_eq!(prompts[0]["name"], "myrlet");
    assert!(prompts[0].get("text").is_none());
    assert_eq!(prompts[0]["byteLength"], "Hub instructions.".len());
    assert_eq!(prompts[0]["isDefault"], false);

    assert_eq!(
        hub.get_admin("/v1/prompts/space:release-1").await.1["text"],
        "Release context."
    );

    // An approved Worker needs an explicit execute grant on a non-general Space.
    let grant = hub
        .request(
            "PUT",
            &format!("/v1/spaces/release-1/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(r#"{"level":"collaborate"}"#),
        )
        .await;
    assert_eq!(grant.0, 200, "{}", grant.1);

    // Creating a Task with that Space and claiming it captures all three Prompts.
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("context-task"),
            Some(r#"{"title":"Context","prompt":"goal","spaceId":"release-1"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(read_frame(&mut socket).await["kind"], "hub.wakeup");
    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    let context = &claimed.1["context"];
    assert_eq!(context["spaceId"], "release-1");
    assert_eq!(context["workerId"], worker_id);
    assert_eq!(context["hubPrompt"], "Hub instructions.");
    assert_eq!(context["spacePrompt"], "Release context.");
    assert_eq!(context["workerPrompt"], "Worker constraints.");

    // A later Prompt edit cannot rewrite the replayed claim.
    put(&hub, "/v1/prompts/hub", r#"{"text":"Edited."}"#).await;
    let replay = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["context"], claimed.1["context"]);
}

#[tokio::test]
async fn prompt_management_enforces_authorization_and_not_found() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;

    // No credential at all is rejected before any authorization tier is considered.
    let anonymous = hub.request("GET", "/v1/prompts", None, None, None).await;
    assert_eq!(anonymous.0, 401, "{}", anonymous.1);
    let anonymous_write = hub
        .request(
            "PUT",
            "/v1/prompts/hub",
            None,
            None,
            Some(r#"{"text":"x"}"#),
        )
        .await;
    assert_eq!(anonymous_write.0, 401, "{}", anonymous_write.1);

    // A worker-tier principal cannot read or write, including named Prompts.
    let worker_read = hub.get_as("/v1/prompts", &credential).await;
    assert_eq!(worker_read.0, 403, "{}", worker_read.1);
    let worker_named_read = hub.get_as("/v1/prompts/review", &credential).await;
    assert_eq!(worker_named_read.0, 403, "{}", worker_named_read.1);
    let worker_write = hub
        .request(
            "PUT",
            "/v1/prompts/hub",
            Some(&credential),
            None,
            Some(r#"{"text":"x"}"#),
        )
        .await;
    assert_eq!(worker_write.0, 403);
    assert_eq!(worker_write.1["requiredTier"], "admin");
    let worker_named_write = hub
        .request(
            "PUT",
            "/v1/prompts/review",
            Some(&credential),
            None,
            Some(r#"{"text":"x"}"#),
        )
        .await;
    assert_eq!(worker_named_write.0, 403);
    assert_eq!(worker_named_write.1["requiredTier"], "admin");

    // Admin may configure a named Prompt; Owner may read it but never write or delete.
    assert_eq!(
        put(&hub, "/v1/prompts/review", r#"{"text":"Review prompt."}"#)
            .await
            .0,
        200
    );
    hub.approve(&worker_id).await;
    hub.set_tier(&worker_id, "owner").await;
    let owner_read = hub.get_as("/v1/prompts", &credential).await;
    assert_eq!(owner_read.0, 200, "{}", owner_read.1);
    assert_eq!(owner_read.1["prompts"][0]["id"], "review");
    let owner_read_one = hub.get_as("/v1/prompts/hub", &credential).await;
    assert_eq!(owner_read_one.0, 404, "{}", owner_read_one.1);
    let owner_named_read = hub.get_as("/v1/prompts/review", &credential).await;
    assert_eq!(owner_named_read.0, 200, "{}", owner_named_read.1);
    assert_eq!(owner_named_read.1["text"], "Review prompt.");
    let owner_write = hub
        .request(
            "PUT",
            "/v1/prompts/hub",
            Some(&credential),
            None,
            Some(r#"{"text":"x"}"#),
        )
        .await;
    assert_eq!(owner_write.0, 403);
    assert_eq!(owner_write.1["requiredTier"], "admin");
    let owner_named_write = hub
        .request(
            "PUT",
            "/v1/prompts/review",
            Some(&credential),
            None,
            Some(r#"{"text":"x"}"#),
        )
        .await;
    assert_eq!(owner_named_write.0, 403);
    assert_eq!(owner_named_write.1["requiredTier"], "admin");
    let owner_delete = delete(&hub, "/v1/prompts/hub", &credential).await;
    assert_eq!(owner_delete.0, 403);
    let owner_named_delete = delete(&hub, "/v1/prompts/review", &credential).await;
    assert_eq!(owner_named_delete.0, 403);

    // Unconfigured reads and deletes are 404.
    assert_eq!(hub.get_admin("/v1/prompts/hub").await.0, 404);
    assert_eq!(delete(&hub, "/v1/prompts/hub", common::ADMIN).await.0, 404);

    // Unknown scoped targets are 404; malformed ids and text are 400.
    assert_eq!(
        put(&hub, "/v1/prompts/space:missing", r#"{"text":"x"}"#)
            .await
            .0,
        404
    );
    assert_eq!(
        put(
            &hub,
            "/v1/prompts/worker:1111111111110000",
            r#"{"text":"x"}"#
        )
        .await
        .0,
        404
    );
    let invalid = put(&hub, "/v1/prompts/workspace:x", r#"{"text":"x"}"#).await;
    assert_eq!(invalid.0, 400);
    assert_eq!(invalid.1["error"], "InvalidInput");
    assert_eq!(
        put(&hub, "/v1/prompts/hub", r#"{"text":"  "}"#).await.0,
        400
    );

    // A configured Prompt deletes once, then 404s.
    assert_eq!(put(&hub, "/v1/prompts/hub", r#"{"text":"x"}"#).await.0, 200);
    let removed = delete(&hub, "/v1/prompts/hub", common::ADMIN).await;
    assert_eq!(removed.0, 200, "{}", removed.1);
    assert_eq!(removed.1["id"], "hub");
    assert_eq!(removed.1["removed"], true);
    assert_eq!(hub.get_admin("/v1/prompts/hub").await.0, 404);
}

#[tokio::test]
async fn the_removed_catalog_routes_do_not_exist() {
    let hub = start().await;
    for (method, path) in [
        ("GET", "/v1/skills"),
        ("PUT", "/v1/skills/review"),
        ("GET", "/v1/bindings/hub"),
        ("PUT", "/v1/bindings/hub"),
    ] {
        let (status, _) = hub
            .request(method, path, Some(common::ADMIN), None, Some("{}"))
            .await;
        assert!(
            status == 404 || status == 405,
            "{method} {path} returned {status}"
        );
    }
}

#[tokio::test]
async fn a_snapshot_over_the_api_budget_leaves_the_task_unclaimed() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;

    let full = "a".repeat(64_000);
    for path in [
        "/v1/prompts/hub".to_string(),
        "/v1/prompts/space:general".to_string(),
        format!("/v1/prompts/worker:{worker_id}"),
    ] {
        assert_eq!(
            put(&hub, &path, &json!({ "text": full }).to_string())
                .await
                .0,
            200,
            "{path}"
        );
    }

    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("too-big"),
            Some(&json!({"title":"Too big","prompt":"a".repeat(6000)}).to_string()),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(read_frame(&mut socket).await["kind"], "hub.wakeup");
    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let rejected = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(rejected.0, 409, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "ContextSnapshotTooLarge");
    let message = rejected.1["message"].as_str().unwrap();
    assert!(
        message.contains(&MAX_CONTEXT_BYTES.to_string()),
        "{message}"
    );
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "queued");
    assert!(shown.1["task"]["claimedWorkerId"].is_null());

    let smaller = hub
        .post_admin(
            "/v1/tasks",
            Some("fits"),
            Some(r#"{"title":"Fits","priority":"low","prompt":"goal"}"#),
        )
        .await;
    assert_eq!(smaller.0, 201, "{}", smaller.1);
    let claim_next = || hub.post_worker("/v1/worker/claim-next", &credential, &connection, "{}");
    let (next, replay) = tokio::join!(claim_next(), claim_next());
    assert_eq!(next.0, 200, "{}", next.1);
    assert_eq!(next.1["taskId"], smaller.1["task"]["id"]);
    assert_eq!(replay, next);
}

/// The next `hub.wakeup` for `task_id` within `window`, skipping hints for other Tasks.
async fn next_hint_for(socket: &mut Socket, task_id: &str, window: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + window;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return false;
        }
        match tokio::time::timeout(remaining, common::read_frame(socket)).await {
            Ok(frame) if frame["kind"] == "hub.wakeup" && frame["payload"]["taskId"] == task_id => {
                return true
            }
            Ok(_) => continue,
            Err(_) => return false,
        }
    }
}

#[tokio::test]
async fn an_oversized_claim_stops_wakeups_until_the_context_fits_again() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let full = "a".repeat(65_536);
    let worker_prompt = format!("/v1/prompts/worker:{worker_id}");
    for path in [
        "/v1/prompts/hub".to_string(),
        "/v1/prompts/space:general".to_string(),
        worker_prompt.clone(),
    ] {
        let body = json!({ "text": full }).to_string();
        assert_eq!(put(&hub, &path, &body).await.0, 200, "{path}");
    }
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("oversized-wakeups"),
            Some(r#"{"title":"Too big","prompt":"goal"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    assert!(next_hint_for(&mut socket, &task_id, Duration::from_millis(4_500)).await);

    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let rejected = hub
        .post_worker("/v1/worker/claim-next", &credential, &connection, "{}")
        .await;
    assert_eq!(rejected.0, 409, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "ContextSnapshotTooLarge");

    // Editing or deleting an unrelated named Prompt leaves the oversized Context and its
    // refusal marks unchanged, so it must not re-hint the queued Task.
    assert_eq!(
        put(
            &hub,
            "/v1/prompts/review",
            r#"{"text":"Named review prompt."}"#
        )
        .await
        .0,
        200
    );
    assert_eq!(
        delete(&hub, "/v1/prompts/review", common::ADMIN).await.0,
        200
    );

    // The background scan runs every second and re-hints an unclaimed Task every second;
    // the unchanged oversized Context must not be hinted to this Worker again.
    assert!(
        !next_hint_for(&mut socket, &task_id, Duration::from_millis(3_500)).await,
        "an unchanged oversized Context keeps receiving wakeups"
    );
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "queued");

    // Shortening one scope brings the Context under the budget: the next pass hints the
    // Worker again and the same claim now commits.
    assert_eq!(delete(&hub, &worker_prompt, common::ADMIN).await.0, 200);
    assert!(
        next_hint_for(&mut socket, &task_id, Duration::from_millis(4_500)).await,
        "a corrected Context is hinted again"
    );
    let accepted = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(accepted.0, 200, "{}", accepted.1);
    assert_eq!(accepted.1["taskId"], task_id);
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["status"],
        "starting"
    );
    assert!(accepted.1["context"]["workerPrompt"].is_null());
}

#[tokio::test]
async fn admin_cruds_named_prompts_with_independent_scoped_collisions() {
    let hub = start().await;
    let created_space = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"review","name":"Review"}"#),
        )
        .await;
    assert_eq!(created_space.0, 201, "{}", created_space.1);

    let text = "# Review checklist\n\n- Exact markdown ✓\n";
    let created = put(
        &hub,
        "/v1/prompts/review",
        &json!({ "text": text }).to_string(),
    )
    .await;
    assert_eq!(created.0, 200, "{}", created.1);
    assert_eq!(created.1["id"], "review");
    assert_eq!(created.1["name"], "review");
    assert_eq!(created.1["text"], text);
    assert_eq!(created.1["isDefault"], false);
    let space_prompt = put(
        &hub,
        "/v1/prompts/space:review",
        r#"{"text":"Space review prompt."}"#,
    )
    .await;
    assert_eq!(space_prompt.0, 200, "{}", space_prompt.1);

    // Same resource name and key coexist as independent Prompt IDs.
    assert_eq!(hub.get_admin("/v1/prompts/review").await.1["text"], text);
    assert_eq!(
        hub.get_admin("/v1/prompts/space:review").await.1["text"],
        "Space review prompt."
    );

    let list = hub.get_admin("/v1/prompts").await;
    assert_eq!(list.0, 200);
    let prompts = list.1["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0]["id"], "review");
    assert_eq!(prompts[0]["name"], "review");
    assert_eq!(prompts[0]["byteLength"], text.len());
    assert_eq!(prompts[0]["isDefault"], false);
    assert!(prompts[0].get("text").is_none());
    assert_eq!(prompts[1]["id"], "space:review");

    // Replace keeps the row identity and exact new text.
    let replaced = put(&hub, "/v1/prompts/review", r#"{"text":"Review v2."}"#).await;
    assert_eq!(replaced.0, 200, "{}", replaced.1);
    assert_eq!(replaced.1["text"], "Review v2.");
    assert_eq!(replaced.1["createdAtMs"], created.1["createdAtMs"]);
    assert_eq!(
        hub.get_admin("/v1/prompts/review").await.1["text"],
        "Review v2."
    );

    // Reserved and malformed IDs are 400, never silently named keys.
    let long_key = "k".repeat(protocol::MAX_PROMPT_KEY_CHARS + 1);
    for id in [
        "space",
        "worker",
        "Review",
        "-review",
        "review:extra",
        "space:",
        "worker:not-a-worker",
        long_key.as_str(),
    ] {
        let rejected = put(&hub, &format!("/v1/prompts/{id}"), r#"{"text":"x"}"#).await;
        assert_eq!(rejected.0, 400, "{id}: {}", rejected.1);
        assert_eq!(rejected.1["error"], "InvalidInput", "{id}");
    }
    assert_eq!(
        put(&hub, "/v1/prompts/review", r#"{"text":"  "}"#).await.0,
        400
    );
    assert_eq!(hub.get_admin("/v1/prompts/missing-key").await.0, 404);
    assert_eq!(
        delete(&hub, "/v1/prompts/missing-key", common::ADMIN)
            .await
            .0,
        404
    );

    // Deleting the named key leaves the colliding Space Prompt untouched.
    let removed = delete(&hub, "/v1/prompts/review", common::ADMIN).await;
    assert_eq!(removed.0, 200, "{}", removed.1);
    assert_eq!(removed.1["id"], "review");
    assert_eq!(removed.1["removed"], true);
    assert_eq!(hub.get_admin("/v1/prompts/review").await.0, 404);
    assert_eq!(
        hub.get_admin("/v1/prompts/space:review").await.1["text"],
        "Space review prompt."
    );

    // Deleting the Space removes only its scoped Prompt, not the same-named independent key.
    assert_eq!(
        put(
            &hub,
            "/v1/prompts/review",
            r#"{"text":"Independent review prompt."}"#
        )
        .await
        .0,
        200
    );
    let removed_space = hub
        .request(
            "DELETE",
            "/v1/spaces/review",
            Some(common::ADMIN),
            None,
            None,
        )
        .await;
    assert_eq!(removed_space.0, 200, "{}", removed_space.1);
    assert_eq!(hub.get_admin("/v1/prompts/space:review").await.0, 404);
    assert_eq!(
        hub.get_admin("/v1/prompts/review").await.1["text"],
        "Independent review prompt."
    );
}

#[tokio::test]
async fn named_prompt_key_and_text_bounds_are_exact_and_all_verbs_validate_ids() {
    let hub = start().await;
    let max_key = "k".repeat(protocol::MAX_PROMPT_KEY_CHARS);
    let exact_text = "é".repeat(protocol::MAX_PROMPT_TEXT_BYTES / "é".len());
    assert_eq!(exact_text.len(), protocol::MAX_PROMPT_TEXT_BYTES);

    let created = put(
        &hub,
        &format!("/v1/prompts/{max_key}"),
        &json!({ "text": exact_text }).to_string(),
    )
    .await;
    assert_eq!(created.0, 200, "{}", created.1);
    assert_eq!(created.1["id"], max_key);
    assert_eq!(created.1["name"], max_key);
    assert_eq!(created.1["text"], exact_text);
    assert_eq!(created.1["isDefault"], false);

    let oversized = format!("{exact_text}a");
    let rejected = put(
        &hub,
        &format!("/v1/prompts/{max_key}"),
        &json!({ "text": oversized }).to_string(),
    )
    .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    assert_eq!(
        hub.get_admin(&format!("/v1/prompts/{max_key}")).await.1["text"],
        exact_text
    );

    let too_long_key = format!("{max_key}k");
    for invalid in [
        too_long_key.as_str(),
        "space",
        "worker",
        ".review",
        "review:extra",
        "space:",
        "worker:not-a-worker",
    ] {
        let path = format!("/v1/prompts/{invalid}");
        let put_response = hub
            .request(
                "PUT",
                &path,
                Some(common::ADMIN),
                None,
                Some(r#"{"text":"x"}"#),
            )
            .await;
        assert_eq!(put_response.0, 400, "PUT {invalid}: {}", put_response.1);
        assert_eq!(put_response.1["error"], "InvalidInput", "PUT {invalid}");

        let get_response = hub.get_admin(&path).await;
        assert_eq!(get_response.0, 400, "GET {invalid}: {}", get_response.1);
        assert_eq!(get_response.1["error"], "InvalidInput", "GET {invalid}");

        let delete_response = delete(&hub, &path, common::ADMIN).await;
        assert_eq!(
            delete_response.0, 400,
            "DELETE {invalid}: {}",
            delete_response.1
        );
        assert_eq!(
            delete_response.1["error"], "InvalidInput",
            "DELETE {invalid}"
        );
    }

    let listed = hub.get_admin("/v1/prompts").await;
    assert_eq!(listed.0, 200, "{}", listed.1);
    assert_eq!(listed.1["prompts"].as_array().unwrap().len(), 1);
    assert_eq!(listed.1["prompts"][0]["id"], max_key);
    assert_eq!(
        listed.1["prompts"][0]["byteLength"],
        protocol::MAX_PROMPT_TEXT_BYTES
    );
}

#[tokio::test]
async fn named_prompts_never_enter_claim_or_replay() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    assert_eq!(
        put(&hub, "/v1/prompts/hub", r#"{"text":"Hub scoped text."}"#)
            .await
            .0,
        200
    );
    let marker = "NAMED REVIEW MARKER";
    assert_eq!(
        put(
            &hub,
            "/v1/prompts/review",
            &json!({ "text": marker }).to_string()
        )
        .await
        .0,
        200
    );

    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("named-unrelated"),
            Some(r#"{"title":"Unrelated","prompt":"goal"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(read_frame(&mut socket).await["kind"], "hub.wakeup");
    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    let context = &claimed.1["context"];
    assert_eq!(context["hubPrompt"], "Hub scoped text.");
    assert!(context["spacePrompt"].is_null());
    assert!(context["workerPrompt"].is_null());
    assert_eq!(claimed.1["task"]["prompt"], "goal");
    assert!(
        !context.to_string().contains(marker),
        "named Prompt leaked into claim context: {context}"
    );

    // Editing and deleting the named Prompt changes neither replay nor the Task.
    assert_eq!(
        put(&hub, "/v1/prompts/review", r#"{"text":"EDITED NAMED"}"#)
            .await
            .0,
        200
    );
    let replay = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["context"], claimed.1["context"]);
    assert_eq!(replay.1["task"], claimed.1["task"]);
    assert_eq!(
        delete(&hub, "/v1/prompts/review", common::ADMIN).await.0,
        200
    );
    let replay = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["context"], claimed.1["context"]);
    assert_eq!(replay.1["task"], claimed.1["task"]);
}

#[tokio::test]
async fn explicit_named_prompt_use_is_frozen_in_the_submitted_task() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let explicit_text = "EXPLICIT REVIEW TEXT\n\nCheck every edge.";
    assert_eq!(
        put(
            &hub,
            "/v1/prompts/review",
            &json!({ "text": explicit_text }).to_string()
        )
        .await
        .0,
        200
    );

    // The Owner explicitly reads the named value and includes it in the Task prompt.
    let fetched = hub.get_admin("/v1/prompts/review").await;
    assert_eq!(fetched.0, 200);
    let fetched_text = fetched.1["text"].as_str().unwrap().to_string();
    assert_eq!(fetched_text, explicit_text);
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("named-explicit"),
            Some(
                &json!({
                    "title": "Explicit use",
                    "prompt": fetched_text,
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(read_frame(&mut socket).await["kind"], "hub.wakeup");
    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    assert_eq!(claimed.1["task"]["prompt"], explicit_text);
    assert!(claimed.1["context"]["hubPrompt"].is_null());
    assert!(claimed.1["context"]["spacePrompt"].is_null());
    assert!(claimed.1["context"]["workerPrompt"].is_null());

    // Editing the source named Prompt does not rewrite submitted input or replay.
    assert_eq!(
        put(
            &hub,
            "/v1/prompts/review",
            r#"{"text":"CHANGED AFTER SUBMIT"}"#
        )
        .await
        .0,
        200
    );
    let replay = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["task"], claimed.1["task"]);
    assert_eq!(replay.1["context"], claimed.1["context"]);
}

#[tokio::test]
async fn named_prompt_retries_keep_one_row_and_preserve_scoped_collision() {
    let hub = start().await;
    let created_space = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"review","name":"Review"}"#),
        )
        .await;
    assert_eq!(created_space.0, 201, "{}", created_space.1);
    let body = json!({ "text": "Named retry prompt." }).to_string();
    let created = put(&hub, "/v1/prompts/review", &body).await;
    assert_eq!(created.0, 200, "{}", created.1);
    let scoped = put(
        &hub,
        "/v1/prompts/space:review",
        r#"{"text":"Scoped review prompt."}"#,
    )
    .await;
    assert_eq!(scoped.0, 200, "{}", scoped.1);

    // Retrying the same named PUT keeps one row, exact text, and the original created time.
    let repeated = put(&hub, "/v1/prompts/review", &body).await;
    assert_eq!(repeated.0, 200, "{}", repeated.1);
    assert_eq!(repeated.1["id"], "review");
    assert_eq!(repeated.1["text"], "Named retry prompt.");
    assert_eq!(repeated.1["createdAtMs"], created.1["createdAtMs"]);
    assert_eq!(repeated.1["isDefault"], false);
    let list = hub.get_admin("/v1/prompts").await;
    assert_eq!(list.0, 200);
    let prompts = list.1["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 2);
    assert_eq!(
        prompts
            .iter()
            .filter(|prompt| prompt["id"] == "review")
            .count(),
        1
    );
    assert_eq!(
        hub.get_admin("/v1/prompts/review").await.1["text"],
        "Named retry prompt."
    );
    assert_eq!(
        hub.get_admin("/v1/prompts/space:review").await.1["text"],
        "Scoped review prompt."
    );

    // Retrying DELETE after success returns 404 and keeps the colliding Space Prompt.
    let removed = delete(&hub, "/v1/prompts/review", common::ADMIN).await;
    assert_eq!(removed.0, 200, "{}", removed.1);
    assert_eq!(removed.1["id"], "review");
    assert_eq!(removed.1["removed"], true);
    let repeated_delete = delete(&hub, "/v1/prompts/review", common::ADMIN).await;
    assert_eq!(repeated_delete.0, 404, "{}", repeated_delete.1);
    assert_eq!(repeated_delete.1["error"], "NotFound");
    let retained = hub.get_admin("/v1/prompts/space:review").await;
    assert_eq!(retained.0, 200, "{}", retained.1);
    assert_eq!(retained.1["text"], "Scoped review prompt.");
}
