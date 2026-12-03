#![allow(unused_imports)]

use std::time::Duration;

use futures::StreamExt;
use myrlet_protocol::{WorkerId, SNAPSHOT_SCHEMA_VERSION, WORKER_PROTOCOL_VERSION};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

use crate::common::{self, *};

#[tokio::test]
async fn authentication_precedes_body_parsing_and_separates_principals() {
    let hub = start().await;
    let anonymous = hub
        .request("POST", "/v1/tasks", None, Some("k1"), Some("{nope"))
        .await;
    assert_eq!(anonymous.0, 401);
    let wrong = hub
        .request("POST", "/v1/tasks", Some("bad"), Some("k1"), Some("{nope"))
        .await;
    assert_eq!(wrong.0, 401);
    let malformed = hub.post_admin("/v1/tasks", Some("k1"), Some("{nope")).await;
    assert_eq!(malformed.0, 400);
    assert_eq!(malformed.1["error"], "BadRequest");

    let (worker_id, credential) = hub.pair().await;
    // A worker-tier credential cannot enumerate the fleet, coordinate Tasks, or
    // administer Workers; each denial names the required and current tier.
    let listed = hub
        .request("GET", "/v1/workers", Some(&credential), None, None)
        .await;
    assert_eq!(listed.0, 403, "{}", listed.1);
    assert_eq!(listed.1["error"], "Forbidden");
    assert_eq!(listed.1["requiredTier"], "owner");
    assert_eq!(listed.1["currentTier"], "worker");
    let rotate = format!("/v1/workers/{worker_id}/rotate");
    let denied = hub
        .request("POST", &rotate, Some(&credential), None, None)
        .await;
    assert_eq!(denied.0, 403, "a Worker credential must not rotate");
    assert_eq!(denied.1["requiredTier"], "admin");
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("owner-required"),
            Some(r#"{"title":"T","prompt":"p"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap();
    let coordinate = hub
        .request(
            "POST",
            &format!("/v1/tasks/{task_id}/cancel"),
            Some(&credential),
            Some("worker-cancel"),
            Some("{}"),
        )
        .await;
    assert_eq!(coordinate.0, 403, "{}", coordinate.1);
    // Admin is a separate principal; it cannot report Worker execution state.
    let progress = "/v1/worker/tasks/task_x/progress";
    assert_eq!(
        hub.post_admin(progress, None, Some("{}")).await.0,
        401,
        "the Admin cannot report Progress"
    );
    assert_eq!(hub.get_admin("/v1/workers/connect").await.0, 401);
}

#[tokio::test]
async fn owner_tier_reads_globally_and_coordinates_but_cannot_administer() {
    let hub = start().await;
    let (worker_id, credential, _socket, _connection) = hub.enrolled().await;
    hub.set_tier(&worker_id, "owner").await;
    let definition = json!({ "title": "Readable", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("read-1"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let task_id = created.1["task"]["id"].as_str().unwrap().to_string();

    for path in [
        "/v1/tasks".to_string(),
        format!("/v1/tasks/{task_id}"),
        format!("/v1/tasks/{task_id}/tree"),
        format!("/v1/tasks/{task_id}/eligibility"),
        format!("/v1/tasks/{task_id}/activity"),
        "/v1/workers".to_string(),
        format!("/v1/workers/{worker_id}"),
        "/v1/snapshot".to_string(),
        "/v1/capabilities".to_string(),
    ] {
        let (status, body) = hub
            .request("GET", &path, Some(&credential), None, None)
            .await;
        assert_eq!(status, 200, "an owner tier may read {path}: {body}");
    }
    // An owner coordinates Tasks it owns but cannot administer Workers or settings.
    let owned = hub
        .post_admin("/v1/tasks", Some("owner-task"), Some(&definition))
        .await;
    let owned_id = owned.1["task"]["id"].as_str().unwrap().to_string();
    // The Admin-submitted Task has no owner, so the owner-tier Worker is denied.
    let denied = hub
        .request(
            "POST",
            &format!("/v1/tasks/{task_id}/cancel"),
            Some(&credential),
            Some("owner-cancel"),
            Some("{}"),
        )
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
    assert_eq!(denied.1["error"], "NotTaskOwner");
    let takeover = hub
        .request(
            "POST",
            &format!("/v1/tasks/{owned_id}/owner"),
            Some(&credential),
            Some("owner-take"),
            Some("{}"),
        )
        .await;
    assert_eq!(takeover.0, 200, "{}", takeover.1);
    assert_eq!(takeover.1["ownerWorkerId"], worker_id);
    for (method, path, body) in [
        ("POST", format!("/v1/workers/{worker_id}/rotate"), None),
        (
            "PATCH",
            format!("/v1/workers/{worker_id}"),
            Some(r#"{"permissionTier":"worker"}"#),
        ),
        (
            "PATCH",
            "/v1/settings/security-trust".to_string(),
            Some(r#"{"requireWorkerApproval":false}"#),
        ),
        (
            "POST",
            "/v1/capabilities".to_string(),
            Some(r#"{"name":"x","description":"d"}"#),
        ),
    ] {
        let denied = hub
            .request(method, &path, Some(&credential), None, body)
            .await;
        assert_eq!(denied.0, 403, "{method} {path}: {}", denied.1);
        assert_eq!(denied.1["requiredTier"], "admin", "{method} {path}");
    }
}

#[tokio::test]
async fn worker_tier_cannot_coordinate_tasks_or_read_worker_state() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let task_id = queued_task(&hub, "coordinate", "Coordinate").await;
    let denied = hub
        .request(
            "POST",
            &format!("/v1/tasks/{task_id}/cancel"),
            Some(&credential),
            Some("worker-cancel"),
            Some("{}"),
        )
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
    assert_eq!(denied.1["requiredTier"], "owner");
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["status"],
        "queued"
    );
    for method in ["rotate", "revoke", "approve"] {
        let denied = hub
            .request(
                "POST",
                &format!("/v1/workers/{worker_id}/{method}"),
                Some(&credential),
                None,
                None,
            )
            .await;
        assert_eq!(denied.0, 403, "{method}: {}", denied.1);
        assert_eq!(denied.1["requiredTier"], "admin");
    }
    // A worker-tier credential cannot even list capabilities? It may: the list is open
    // to any authenticated tier, but adding one is Admin-only.
    assert_eq!(
        hub.request("GET", "/v1/capabilities", Some(&credential), None, None)
            .await
            .0,
        200
    );
    let denied = hub
        .request(
            "POST",
            "/v1/capabilities",
            Some(&credential),
            None,
            Some(r#"{"name":"x","description":"d"}"#),
        )
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
}

#[tokio::test]
async fn admin_cannot_impersonate_worker_execution_operations() {
    let hub = start().await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let definition = json!({ "title": "Claim", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("claim"), Some(&definition))
        .await;
    let task_id = created.1["task"]["id"].as_str().unwrap().to_owned();
    let _ = read_frame(&mut socket).await;

    // Claim, WSS connect, and every report route reject the Admin principal.
    assert_eq!(
        hub.request(
            "POST",
            "/v1/workers/claim",
            Some(common::ADMIN),
            None,
            Some(&claim_body(&task_id)),
        )
        .await
        .0,
        401
    );
    assert_eq!(
        hub.get_admin("/v1/workers/connect?workerId=wkr_000000000000")
            .await
            .0,
        401
    );
    for route in ["progress", "result", "finish", "activity"] {
        let path = format!("/v1/worker/tasks/task_x/{route}");
        assert_eq!(
            hub.post_admin(&path, None, Some("{}")).await.0,
            401,
            "{route}"
        );
    }
    // The Worker itself still owns these operations.
    let claimed = hub
        .post_worker(
            "/v1/workers/claim",
            &credential,
            &connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
}

#[tokio::test]
async fn insufficient_credentials_are_distinguished_from_invalid_ones() {
    let hub = start().await;
    assert_eq!(
        hub.request("GET", "/v1/snapshot", None, None, None).await.0,
        401
    );
    assert_eq!(
        hub.request("GET", "/v1/snapshot", Some("not-a-token"), None, None)
            .await
            .0,
        401
    );
    let (_, credential) = hub.pair().await;
    // A valid credential with the wrong tier is 403, not 401.
    let forbidden = hub
        .request("GET", "/v1/snapshot", Some(&credential), None, None)
        .await;
    assert_eq!(forbidden.0, 403, "{}", forbidden.1);
    assert_eq!(forbidden.1["requiredTier"], "owner");
    assert_eq!(forbidden.1["currentTier"], "worker");
}

#[tokio::test]
async fn a_colliding_admin_token_never_authenticates_as_a_worker() {
    // Configure the Hub Admin token and a stored Worker credential to the same value.
    let hub = start_with_config(|config| {
        config.admin_token = COLLIDING_TOKEN.to_string();
    })
    .await;
    let state = hub.state();
    state
        .store
        .pair_with_credential(
            WorkerId::new("wkr_000000000000"),
            COLLIDING_TOKEN.to_string(),
            myrlet_hub::state::now_ms(),
        )
        .await
        .unwrap();

    // Admin operations still work with that value.
    let snapshot = hub
        .request("GET", "/v1/snapshot", Some(COLLIDING_TOKEN), None, None)
        .await;
    assert_eq!(snapshot.0, 200, "{}", snapshot.1);
    let task = hub
        .post_admin_with(
            COLLIDING_TOKEN,
            "/v1/tasks",
            Some("collision"),
            Some(r#"{"title":"T","prompt":"p"}"#),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);
    let task_id = task.1["task"]["id"].as_str().unwrap().to_owned();

    // Worker-only HTTP endpoints reject the Admin principal.
    assert_eq!(
        hub.request(
            "POST",
            "/v1/workers/claim",
            Some(COLLIDING_TOKEN),
            None,
            Some(&claim_body(&task_id)),
        )
        .await
        .0,
        401
    );
    for route in ["progress", "result", "finish", "activity"] {
        let path = format!("/v1/worker/tasks/task_x/{route}");
        assert_eq!(
            hub.post_worker(&path, COLLIDING_TOKEN, "token", "{}")
                .await
                .0,
            401,
            "{route} must reject the Admin principal"
        );
    }

    // WSS rejects the Admin principal before the handshake completes.
    let refused = match hub.connect_with(COLLIDING_TOKEN).await {
        Ok(_) => panic!("the Admin principal must not open a Worker WSS session"),
        Err(error) => error,
    };
    match *refused {
        tokio_tungstenite::tungstenite::Error::Http(response) => assert_eq!(
            response.status().as_u16(),
            401,
            "the Hub rejects the Admin principal instead of failing to connect"
        ),
        other => panic!("expected an HTTP 401 WSS rejection, got {other:?}"),
    }

    // A genuine Worker credential still authenticates as a Worker.
    let (worker_id, credential) = hub.pair_with_admin(COLLIDING_TOKEN).await;
    let (mut socket, connection) = hub.connect(&worker_id, &credential).await;
    hub.approve_with(COLLIDING_TOKEN, &worker_id).await;
    let _ = read_frame(&mut socket).await;
    let claimed = hub
        .post_worker(
            "/v1/workers/claim",
            &credential,
            &connection,
            &claim_body(&task_id),
        )
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
}

const COLLIDING_TOKEN: &str = "one-shared-bearer-value";
