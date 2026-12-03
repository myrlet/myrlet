//! Public HTTP management and claim delivery for Hub-managed prompts/skills.

#![allow(unused_imports)]

use myrlet_protocol::{
    ClaimContextSnapshot, ContextPrompt, WorkspaceId, MAX_CONTEXT_SNAPSHOT_BYTES,
};
use serde_json::{json, Value};

use crate::common::{self, *};

async fn put(hub: &Hub, path: &str, body: &str) -> (u16, Value) {
    hub.request("PUT", path, Some(common::ADMIN), None, Some(body))
        .await
}

#[tokio::test]
async fn admin_manages_separate_catalogs_and_bindings_and_claims_the_snapshot() {
    let hub = start().await;
    let (worker_id, credential, mut socket, connection) = hub.enrolled().await;

    let created = hub
        .post_admin(
            "/v1/workspaces",
            None,
            Some(r#"{"id":"release-1","name":"Release 1"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    let prompt = put(
        &hub,
        "/v1/prompts/review",
        r#"{"text":"Review the change before acting."}"#,
    )
    .await;
    assert_eq!(prompt.0, 200, "{}", prompt.1);
    assert_eq!(prompt.1["name"], "review");
    assert_eq!(prompt.1["text"], "Review the change before acting.");

    let skill_body = json!({
        "files": [
            {"path":"SKILL.md","text":"---\nname: review\ndescription: Review safely.\n---\n\n# Review\n"},
            {"path":"references/checklist.md","text":"- check one\n"}
        ]
    })
    .to_string();
    let skill = put(&hub, "/v1/skills/review", &skill_body).await;
    assert_eq!(skill.0, 200, "{}", skill.1);
    assert_eq!(skill.1["name"], "review");
    assert_eq!(skill.1["description"], "Review safely.");
    assert_eq!(skill.1["files"].as_array().unwrap().len(), 2);

    // Same name in two independent namespaces; both are readable.
    assert_eq!(hub.get_admin("/v1/prompts/review").await.0, 200);
    assert_eq!(hub.get_admin("/v1/skills/review").await.0, 200);
    let prompt_list = hub.get_admin("/v1/prompts").await.1;
    assert_eq!(prompt_list["prompts"].as_array().unwrap().len(), 1);
    assert!(prompt_list["prompts"][0].get("text").is_none());
    assert_eq!(
        prompt_list["prompts"][0]["byteLength"],
        "Review the change before acting.".len()
    );
    assert_eq!(
        hub.get_admin("/v1/skills").await.1["skills"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let binding = put(
        &hub,
        "/v1/bindings/workspace:release-1",
        r#"{"prompts":["review"],"skills":["review"]}"#,
    )
    .await;
    assert_eq!(binding.0, 200, "{}", binding.1);
    assert_eq!(binding.1["scope"], "workspace:release-1");
    assert_eq!(binding.1["prompts"], json!(["review"]));
    let read_binding = hub.get_admin("/v1/bindings/workspace:release-1").await;
    assert_eq!(read_binding.1, binding.1);
    assert_eq!(
        put(
            &hub,
            "/v1/bindings/hub",
            r#"{"prompts":["missing"],"skills":[]}"#
        )
        .await
        .0,
        400
    );

    // Editing the catalog before the first claim is what the claim receives.
    put(
        &hub,
        "/v1/prompts/review",
        r#"{"text":"Review version two."}"#,
    )
    .await;
    put(
        &hub,
        "/v1/skills/review",
        &json!({"files":[
            {"path":"SKILL.md","text":"---\nname: review\ndescription: Review safely.\n---\n\nv2\n"},
            {"path":"references/checklist.md","text":"v2 checklist\n"}
        ]})
        .to_string(),
    )
    .await;

    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("context-task"),
            Some(r#"{"title":"Context","prompt":"goal","workspaceId":"release-1"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(read_frame(&mut socket).await["kind"], "hub.wakeup");

    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let claimed = hub
        .post_worker("/v1/workers/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
    assert_eq!(claimed.1["task"]["claimedWorkerId"], worker_id);
    assert_eq!(claimed.1["context"]["prompts"][0]["name"], "review");
    assert_eq!(
        claimed.1["context"]["prompts"][0]["source"],
        "workspace:release-1"
    );
    assert_eq!(
        claimed.1["context"]["prompts"][0]["text"],
        "Review version two."
    );
    assert_eq!(
        claimed.1["context"]["skills"][0]["files"][1]["path"],
        "references/checklist.md"
    );
    assert!(claimed.1["context"]["skills"][0]["files"][1]["text"]
        .as_str()
        .unwrap()
        .contains("v2"));

    // A later catalog edit cannot rewrite replay.
    put(
        &hub,
        "/v1/prompts/review",
        r#"{"text":"Review version three."}"#,
    )
    .await;
    let replay = hub
        .post_worker("/v1/workers/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["context"], claimed.1["context"]);
}

fn snapshot_size(text_len: usize) -> usize {
    serde_json::to_vec(&ClaimContextSnapshot {
        workspace_id: WorkspaceId::new("general"),
        prompts: vec![ContextPrompt {
            name: "big".into(),
            source: "hub".into(),
            text: "a".repeat(text_len),
        }],
        skills: Vec::new(),
    })
    .unwrap()
    .len()
}

#[tokio::test]
async fn a_snapshot_one_byte_over_the_api_budget_leaves_the_task_unclaimed() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let exact = MAX_CONTEXT_SNAPSHOT_BYTES - snapshot_size(0);
    assert_eq!(snapshot_size(exact), MAX_CONTEXT_SNAPSHOT_BYTES);

    let body = json!({ "text": "a".repeat(exact + 1) }).to_string();
    assert_eq!(put(&hub, "/v1/prompts/big", &body).await.0, 200);
    assert_eq!(
        put(
            &hub,
            "/v1/bindings/hub",
            r#"{"prompts":["big"],"skills":[]}"#
        )
        .await
        .0,
        200
    );
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("too-big"),
            Some(r#"{"title":"Too big","prompt":"goal"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(read_frame(&mut socket).await["kind"], "hub.wakeup");
    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let rejected = hub
        .post_worker("/v1/workers/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(rejected.0, 409, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "ContextSnapshotTooLarge");
    assert!(rejected.1["message"]
        .as_str()
        .unwrap()
        .contains(&(MAX_CONTEXT_SNAPSHOT_BYTES + 1).to_string()));
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "queued");
    assert!(shown.1["task"]["claimedWorkerId"].is_null());
}
