//! Canonical Worker IDs are enforced on `TaskDefinition.routing` at every write boundary.
//!
//! The preference stays soft: it does not require the Worker to exist, only to be a
//! canonical identifier. A noncanonical value is rejected instead of being persisted.

use crate::common::*;

use serde_json::json;

/// A canonical Worker ID that was never enrolled in this Hub.
const UNREGISTERED: &str = "ABCDEFGHJKMNPQRT";
const LEGACY: &str = "wkr_000000000000";

fn definition(preferred_worker_id: &str) -> String {
    json!({
        "title": "Route this Task",
        "prompt": "Do the work.",
        "routing": { "preferredWorkerId": preferred_worker_id }
    })
    .to_string()
}

#[tokio::test]
async fn submit_rejects_a_noncanonical_preferred_worker_and_accepts_an_unregistered_one() {
    let hub = start().await;

    let rejected = hub
        .post_admin("/v1/tasks", Some("submit-bad"), Some(&definition(LEGACY)))
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    assert!(
        rejected.1["message"]
            .as_str()
            .unwrap()
            .contains("preferredWorkerId"),
        "{}",
        rejected.1
    );

    let accepted = hub
        .post_admin(
            "/v1/tasks",
            Some("submit-ok"),
            Some(&definition(UNREGISTERED)),
        )
        .await;
    assert_eq!(accepted.0, 201, "{}", accepted.1);
    let task_id = accepted.1["task"]["id"]
        .as_str()
        .expect("task id")
        .to_owned();
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.0, 200, "{}", shown.1);
    assert_eq!(
        shown.1["task"]["task"]["routing"]["preferredWorkerId"],
        UNREGISTERED
    );
}

#[tokio::test]
async fn draft_creation_rejects_a_noncanonical_preferred_worker() {
    let hub = start().await;

    let rejected = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("draft-bad"),
            Some(&definition(LEGACY)),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");

    let accepted = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("draft-ok"),
            Some(&definition(UNREGISTERED)),
        )
        .await;
    assert_eq!(accepted.0, 201, "{}", accepted.1);
    assert_eq!(accepted.1["status"], "draft");
    let task_id = accepted.1["id"].as_str().unwrap();
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["task"]["routing"]
            ["preferredWorkerId"],
        UNREGISTERED
    );
}

#[tokio::test]
async fn bundle_import_rejects_a_noncanonical_preferred_worker() {
    let hub = start().await;
    let bundle = |preferred_worker_id: &str| {
        json!({
            "tasks": [{
                "clientRef": "root",
                "title": "Bundled Task",
                "prompt": "Do the work.",
                "routing": { "preferredWorkerId": preferred_worker_id }
            }]
        })
        .to_string()
    };

    let rejected = hub
        .post_admin(
            "/v1/task-bundles/import",
            Some("bundle-bad"),
            Some(&bundle(LEGACY)),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");

    let accepted = hub
        .post_admin(
            "/v1/task-bundles/import",
            Some("bundle-ok"),
            Some(&bundle(UNREGISTERED)),
        )
        .await;
    assert_eq!(accepted.0, 201, "{}", accepted.1);
}

#[tokio::test]
async fn pending_update_rejects_a_noncanonical_preferred_worker() {
    let hub = start().await;
    let task_id = queued_task(&hub, "update-source", "Edit this Task").await;
    let routing = |preferred_worker_id: &str| {
        json!({ "routing": { "preferredWorkerId": preferred_worker_id } }).to_string()
    };

    let rejected = hub
        .request(
            "PATCH",
            &format!("/v1/tasks/{task_id}"),
            Some(ADMIN),
            Some("update-bad"),
            Some(&routing(LEGACY)),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");

    let accepted = hub
        .request(
            "PATCH",
            &format!("/v1/tasks/{task_id}"),
            Some(ADMIN),
            Some("update-ok"),
            Some(&routing(UNREGISTERED)),
        )
        .await;
    assert_eq!(accepted.0, 200, "{}", accepted.1);
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["task"]["routing"]
            ["preferredWorkerId"],
        UNREGISTERED
    );
}
