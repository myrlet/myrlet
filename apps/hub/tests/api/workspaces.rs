#![allow(unused_imports)]

use std::time::Duration;

use futures::StreamExt;
use myrlet_protocol::{WorkerId, SNAPSHOT_SCHEMA_VERSION, WORKER_PROTOCOL_VERSION};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

use crate::common::{self, *};

#[tokio::test]
async fn the_default_catalog_is_admin_writable_and_owner_readable() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;

    let admin = hub.get_admin("/v1/workspaces").await;
    assert_eq!(admin.0, 200, "{}", admin.1);
    assert_eq!(admin.1["workspaces"][0]["id"], "general");

    // A worker-tier principal cannot read the global catalog.
    let worker_read = hub
        .request("GET", "/v1/workspaces", Some(&credential), None, None)
        .await;
    assert_eq!(worker_read.0, 403, "{}", worker_read.1);
    assert_eq!(worker_read.1["requiredTier"], "owner");

    // An owner-tier principal may read but never write.
    hub.set_tier(&worker_id, "owner").await;
    let owner_read = hub
        .request("GET", "/v1/workspaces", Some(&credential), None, None)
        .await;
    assert_eq!(owner_read.0, 200, "{}", owner_read.1);
    let owner_write = hub
        .request(
            "POST",
            "/v1/workspaces",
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
            "/v1/workspaces",
            None,
            Some(r#"{"id":"ops","name":"Operations","prompt":"run the runbook"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["id"], "ops");
    assert_eq!(created.1["prompt"], "run the runbook");

    let duplicate = hub
        .post_admin(
            "/v1/workspaces",
            None,
            Some(r#"{"id":"ops","name":"Again"}"#),
        )
        .await;
    assert_eq!(duplicate.0, 409);
    assert_eq!(duplicate.1["error"], "WorkspaceExists");

    let bad_id = hub
        .post_admin(
            "/v1/workspaces",
            None,
            Some(r#"{"id":"not valid","name":"x"}"#),
        )
        .await;
    assert_eq!(bad_id.0, 400);
    assert_eq!(bad_id.1["error"], "InvalidInput");
    for id in [".", ".."] {
        let body = json!({ "id": id, "name": "x" }).to_string();
        let dotted = hub.post_admin("/v1/workspaces", None, Some(&body)).await;
        assert_eq!(dotted.0, 400, "{id} cannot round-trip a URL path segment");
        assert_eq!(dotted.1["error"], "InvalidInput");
    }

    // `+` and `:` are valid id bytes and round-trip through path and query encoding.
    let encoded = hub
        .post_admin(
            "/v1/workspaces",
            None,
            Some(r#"{"id":"ops+prod:one","name":"Ops Prod"}"#),
        )
        .await;
    assert_eq!(encoded.0, 201, "{}", encoded.1);
    let read = hub.get_admin("/v1/workspaces/ops%2Bprod%3Aone").await;
    assert_eq!(read.0, 200, "{}", read.1);
    assert_eq!(read.1["id"], "ops+prod:one");

    let patched = hub
        .request(
            "PATCH",
            "/v1/workspaces/ops",
            Some(common::ADMIN),
            None,
            Some(r#"{"name":"Build Ops","prompt":null}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    assert_eq!(patched.1["name"], "Build Ops");
    assert_eq!(patched.1["prompt"], serde_json::Value::Null);

    let protected = hub
        .request(
            "DELETE",
            "/v1/workspaces/general",
            Some(common::ADMIN),
            None,
            None,
        )
        .await;
    assert_eq!(protected.0, 409);
    assert_eq!(protected.1["error"], "WorkspaceProtected");

    let deleted = hub
        .request(
            "DELETE",
            "/v1/workspaces/ops",
            Some(common::ADMIN),
            None,
            None,
        )
        .await;
    assert_eq!(deleted.0, 200, "{}", deleted.1);
    assert_eq!(deleted.1["removed"], true);
    assert_eq!(hub.get_admin("/v1/workspaces/ops").await.0, 404);
}

#[tokio::test]
async fn tasks_must_reference_an_existing_workspace_and_block_its_deletion() {
    let hub = start().await;
    assert_eq!(
        create_task(&hub, "bad", "missing").await.0,
        400,
        "an unknown workspaceId is invalid input"
    );

    let created = hub
        .post_admin("/v1/workspaces", None, Some(r#"{"id":"ops","name":"Ops"}"#))
        .await;
    assert_eq!(created.0, 201);

    assert_eq!(create_task(&hub, "good", "ops").await.0, 201);
    let in_use = hub
        .request(
            "DELETE",
            "/v1/workspaces/ops",
            Some(common::ADMIN),
            None,
            None,
        )
        .await;
    assert_eq!(in_use.0, 409);
    assert_eq!(in_use.1["error"], "WorkspaceInUse");

    let filtered = hub.get_admin("/v1/tasks?workspaceId=ops").await;
    assert_eq!(filtered.0, 200);
    assert_eq!(filtered.1["totalTasks"], 1);
    assert_eq!(filtered.1["tasks"][0]["workspaceId"], "ops");

    // `+` and `:` survive the query encoding as one exact workspace filter value.
    let encoded = hub
        .post_admin(
            "/v1/workspaces",
            None,
            Some(r#"{"id":"ops+prod:one","name":"Ops Prod"}"#),
        )
        .await;
    assert_eq!(encoded.0, 201);
    assert_eq!(create_task(&hub, "encoded", "ops+prod:one").await.0, 201);
    let filtered = hub
        .get_admin("/v1/tasks?workspaceId=ops%2Bprod%3Aone")
        .await;
    assert_eq!(filtered.0, 200, "{}", filtered.1);
    assert_eq!(filtered.1["totalTasks"], 1);
    assert_eq!(filtered.1["tasks"][0]["workspaceId"], "ops+prod:one");
}

async fn create_task(hub: &Hub, key: &str, workspace_id: &str) -> (u16, serde_json::Value) {
    let body = json!({
        "title": key,
        "prompt": "p",
        "workspaceId": workspace_id,
    })
    .to_string();
    hub.post_admin("/v1/tasks", Some(key), Some(&body)).await
}
