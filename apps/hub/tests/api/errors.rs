#![allow(unused_imports)]

//! Error-body shape, request-validation, and `Allow`-header regressions.
//!
//! These assert the caller-facing contract added by the fail-fast change: a rejected request
//! names what to fix, never leaking a store or filesystem cause.

use crate::common::{self, *};

use futures::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn body_decode_errors_name_the_offending_field() {
    let hub = start().await;

    let unknown = hub
        .post_admin(
            "/v1/tasks",
            Some("unknown"),
            Some(r#"{"titel":"T","prompt":"p"}"#),
        )
        .await;
    assert_eq!(unknown.0, 400, "{}", unknown.1);
    assert_eq!(unknown.1["error"], "BadRequest");
    assert!(
        unknown.1["message"]
            .as_str()
            .unwrap()
            .contains("unknown field `titel`"),
        "{}",
        unknown.1
    );
    assert_eq!(unknown.1["field"], "titel");

    let missing = hub
        .post_admin("/v1/tasks", Some("missing"), Some(r#"{"prompt":"p"}"#))
        .await;
    assert_eq!(missing.0, 400, "{}", missing.1);
    assert!(
        missing.1["message"]
            .as_str()
            .unwrap()
            .contains("missing field `title`"),
        "{}",
        missing.1
    );
    assert_eq!(missing.1["field"], "title");

    let wrong_type = hub
        .post_admin(
            "/v1/tasks",
            Some("wrong-type"),
            Some(r#"{"title":1,"prompt":"p"}"#),
        )
        .await;
    assert_eq!(wrong_type.0, 400, "{}", wrong_type.1);
    assert!(
        wrong_type.1["message"]
            .as_str()
            .unwrap()
            .contains("the request body is not valid JSON"),
        "{}",
        wrong_type.1
    );
}

#[tokio::test]
async fn query_parameters_are_validated_on_activity_and_events() {
    let hub = start().await;
    let task_id = queued_task(&hub, "query", "Query").await;

    let unknown = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity?bogus=1"))
        .await;
    assert_eq!(unknown.0, 400, "{}", unknown.1);
    assert_eq!(unknown.1["error"], "InvalidInput");
    assert_eq!(unknown.1["param"], "bogus");
    assert!(unknown.1["message"]
        .as_str()
        .unwrap()
        .contains("unknown query parameter: bogus"));

    let duplicate = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity?limit=2&limit=3"))
        .await;
    assert_eq!(duplicate.0, 400, "{}", duplicate.1);
    assert_eq!(duplicate.1["param"], "limit");

    let events = hub.get_admin("/v1/events?bogus=1").await;
    assert_eq!(events.0, 400, "{}", events.1);
    assert_eq!(events.1["error"], "InvalidInput");
    assert_eq!(events.1["param"], "bogus");

    let duplicate_cursor = hub.get_admin("/v1/events?cursor=1&cursor=2").await;
    assert_eq!(duplicate_cursor.0, 400, "{}", duplicate_cursor.1);
    assert_eq!(duplicate_cursor.1["param"], "cursor");

    // A present but unreadable Last-Event-ID is rejected, never treated as absent so the
    // query cursor could silently take over.
    let invalid_header = reqwest::Client::new()
        .get(format!("{}/v1/events?cursor=1", hub.base))
        .bearer_auth(common::ADMIN)
        .header("last-event-id", "not-a-sequence")
        .send()
        .await
        .unwrap();
    assert_eq!(invalid_header.status().as_u16(), 400);
    let body: Value = invalid_header.json().await.unwrap();
    assert_eq!(body["param"], "Last-Event-ID", "{body}");
}

#[tokio::test]
async fn malformed_path_ids_are_rejected_before_lookup() {
    let hub = start().await;

    let task = hub.get_admin("/v1/tasks/bad!id").await;
    assert_eq!(task.0, 400, "{}", task.1);
    assert_eq!(task.1["error"], "InvalidInput");
    assert_eq!(task.1["param"], "taskId");
    assert!(task.1["hint"]
        .as_str()
        .unwrap()
        .contains("16 uppercase Crockford Base32"));

    let worker = hub.get_admin("/v1/workers/not-canonical").await;
    assert_eq!(worker.0, 400, "{}", worker.1);
    assert_eq!(worker.1["param"], "workerId");
    assert!(worker.1["hint"]
        .as_str()
        .unwrap()
        .contains("16 uppercase Crockford Base32"));

    let space = hub.get_admin("/v1/spaces/bad%20id").await;
    assert_eq!(space.0, 400, "{}", space.1);
    assert_eq!(space.1["param"], "spaceId");
    assert!(space.1["hint"].as_str().unwrap().contains("A-Z a-z 0-9"));

    // A syntactically valid but out-of-scope Task still follows concealment, not validation.
    let (_, credential) = hub.pair().await;
    let hidden = hub
        .request(
            "GET",
            "/v1/tasks/ABCDEFGHJKMNPQRV",
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(hidden.0, 404, "{}", hidden.1);
    assert_eq!(hidden.1["error"], "NotFound");
}

#[tokio::test]
async fn out_of_range_limits_and_depths_are_rejected_not_clamped() {
    let hub = start().await;
    let task_id = queued_task(&hub, "bounds", "Bounds").await;

    let zero = hub.get_admin("/v1/tasks?limit=0").await;
    assert_eq!(zero.0, 400, "{}", zero.1);
    assert_eq!(zero.1["error"], "InvalidInput");
    assert_eq!(zero.1["param"], "limit");
    assert_eq!(zero.1["message"], "limit must be between 1 and 2000, got 0");

    let high = hub.get_admin("/v1/tasks?limit=999999").await;
    assert_eq!(high.0, 400, "{}", high.1);
    assert_eq!(
        high.1["message"],
        "limit must be between 1 and 2000, got 999999"
    );

    let depth = hub
        .get_admin(&format!("/v1/tasks/{task_id}/tree?maxDepth=0"))
        .await;
    assert_eq!(depth.0, 400, "{}", depth.1);
    assert_eq!(depth.1["param"], "maxDepth");
    assert_eq!(
        depth.1["message"],
        "maxDepth must be between 1 and 5, got 0"
    );

    let too_deep = hub
        .get_admin(&format!("/v1/tasks/{task_id}/tree?maxDepth=6"))
        .await;
    assert_eq!(too_deep.0, 400, "{}", too_deep.1);

    let activity = hub
        .get_admin(&format!("/v1/tasks/{task_id}/activity?limit=0"))
        .await;
    assert_eq!(activity.0, 400, "{}", activity.1);
    assert_eq!(
        activity.1["message"],
        "limit must be between 1 and 1000, got 0"
    );
}

#[tokio::test]
async fn method_not_allowed_advertises_the_exact_allow_per_registered_route() {
    let hub = start().await;
    let task_id = queued_task(&hub, "allow", "Allow").await;

    // Every registered route, with a method it does not accept, and the exact `Allow` value
    // its 405 must carry. Static routes (`tasks/drafts`, `workers/connect`, `workers/claim`)
    // must not be shadowed by their parameterized siblings.
    let cases = [
        ("POST", "/v1/health".to_string(), "GET, HEAD"),
        ("GET", "/v1/worker/pair".to_string(), "POST"),
        ("GET", "/v1/auth/web/login".to_string(), "POST"),
        ("GET", "/v1/auth/web/logout".to_string(), "POST"),
        ("DELETE", "/v1/schedules".to_string(), "GET, HEAD, POST"),
        (
            "POST",
            "/v1/schedules/ABCDEFGHJKMNPQRS".to_string(),
            "GET, HEAD, PATCH, DELETE",
        ),
        ("GET", "/v1/admin/credentials/adm_1".to_string(), "DELETE"),
        (
            "DELETE",
            "/v1/admin/credentials".to_string(),
            "GET, HEAD, POST",
        ),
        ("DELETE", "/v1/schedules".to_string(), "GET, HEAD, POST"),
        ("GET", "/v1/admin/web-token/rotate".to_string(), "POST"),
        ("POST", "/v1/snapshot".to_string(), "GET, HEAD"),
        ("POST", "/v1/stats".to_string(), "GET, HEAD"),
        ("POST", "/v1/events".to_string(), "GET, HEAD"),
        ("DELETE", "/v1/tasks".to_string(), "GET, HEAD, POST"),
        ("PATCH", "/v1/tasks/drafts".to_string(), "POST"),
        ("DELETE", format!("/v1/tasks/{task_id}"), "GET, HEAD, PATCH"),
        ("POST", format!("/v1/tasks/{task_id}/tree"), "GET, HEAD"),
        // Keep the empty ID segment: Axum matched the tree route, not the Task route.
        ("POST", "/v1/tasks//tree".to_string(), "GET, HEAD"),
        ("GET", format!("/v1/tasks/{task_id}/trigger"), "POST"),
        ("GET", format!("/v1/tasks/{task_id}/cancel"), "POST"),
        ("GET", format!("/v1/tasks/{task_id}/owner"), "POST"),
        ("PATCH", format!("/v1/tasks/{task_id}/control"), "POST"),
        (
            "POST",
            format!("/v1/tasks/{task_id}/eligibility"),
            "GET, HEAD",
        ),
        ("POST", format!("/v1/tasks/{task_id}/activity"), "GET, HEAD"),
        ("POST", format!("/v1/tasks/{task_id}/archive"), "GET, HEAD"),
        (
            "POST",
            format!("/v1/tasks/{task_id}/deliverable/artifacts/art_1"),
            "GET, HEAD",
        ),
        ("GET", "/v1/task-bundles/import".to_string(), "POST"),
        ("DELETE", "/v1/capabilities".to_string(), "GET, HEAD, POST"),
        ("GET", "/v1/capabilities/docker".to_string(), "DELETE"),
        ("POST", "/v1/prompts".to_string(), "GET, HEAD"),
        (
            "POST",
            "/v1/prompts/hub".to_string(),
            "GET, HEAD, PUT, DELETE",
        ),
        ("DELETE", "/v1/spaces".to_string(), "GET, HEAD, POST"),
        (
            "POST",
            "/v1/spaces/general".to_string(),
            "GET, HEAD, PATCH, DELETE",
        ),
        ("GET", "/v1/enrollment-codes".to_string(), "POST"),
        ("POST", "/v1/workers".to_string(), "GET, HEAD"),
        ("POST", "/v1/worker/connect".to_string(), "GET, HEAD"),
        ("GET", "/v1/worker/claim".to_string(), "POST"),
        (
            "DELETE",
            "/v1/workers/0000000000000000".to_string(),
            "GET, HEAD, PATCH",
        ),
        (
            "GET",
            "/v1/workers/0000000000000000/rotate".to_string(),
            "POST",
        ),
        (
            "GET",
            "/v1/workers/0000000000000000/revoke".to_string(),
            "POST",
        ),
        (
            "GET",
            "/v1/workers/0000000000000000/approve".to_string(),
            "POST",
        ),
        (
            "POST",
            "/v1/settings/security-trust".to_string(),
            "GET, HEAD, PATCH",
        ),
        (
            "GET",
            format!("/v1/worker/tasks/{task_id}/progress"),
            "POST",
        ),
        (
            "GET",
            format!("/v1/worker/tasks/{task_id}/lifecycle"),
            "POST",
        ),
        (
            "DELETE",
            format!("/v1/worker/tasks/{task_id}/result"),
            "GET, HEAD, POST",
        ),
        (
            "GET",
            format!("/v1/worker/tasks/{task_id}/activity"),
            "POST",
        ),
        ("GET", format!("/v1/worker/tasks/{task_id}/archive"), "PUT"),
        (
            "GET",
            format!("/v1/worker/tasks/{task_id}/deliverable/artifacts/art_1"),
            "PUT, DELETE",
        ),
        (
            "GET",
            format!("/v1/worker/tasks/{task_id}/deliverable/links/lnk_1"),
            "PUT, DELETE",
        ),
    ];

    let client = reqwest::Client::new();
    for (method, path, expected) in cases {
        let response = client
            .request(
                reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
                format!("{}{path}", hub.base),
            )
            .bearer_auth(common::ADMIN)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 405, "{method} {path}");
        let allow = response.headers()["allow"].to_str().unwrap();
        assert_eq!(allow, expected, "{method} {path}");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"], "MethodNotAllowed", "{method} {path}");
    }
}

#[tokio::test]
async fn authorization_header_failures_are_distinguishable() {
    let hub = start().await;
    let client = reqwest::Client::new();

    let missing = hub.request("GET", "/v1/snapshot", None, None, None).await;
    assert_eq!(missing.0, 401);
    assert_eq!(missing.1["message"], "missing Authorization header");

    let malformed = client
        .get(format!("{}/v1/snapshot", hub.base))
        .header("authorization", "Token not-a-bearer")
        .send()
        .await
        .unwrap();
    assert_eq!(malformed.status().as_u16(), 401);
    let body: Value = malformed.json().await.unwrap();
    assert_eq!(
        body["message"],
        "Authorization header must be \"Bearer <token>\""
    );

    let unknown = hub
        .request("GET", "/v1/snapshot", Some("not-a-token"), None, None)
        .await;
    assert_eq!(unknown.0, 401);
    assert_eq!(unknown.1["message"], "invalid or missing bearer token");
    assert!(unknown.1.get("requestId").is_none());
}

#[tokio::test]
async fn worker_writes_distinguish_missing_and_superseded_connection_tokens() {
    let hub = start().await;
    let (worker_id, credential, _socket, connection) = hub.enrolled().await;
    let path = "/v1/worker/tasks/task_x/progress";

    let missing = hub
        .request("POST", path, Some(&credential), None, Some("{}"))
        .await;
    assert_eq!(missing.0, 409, "{}", missing.1);
    assert_eq!(missing.1["error"], "StaleWrite");
    assert_eq!(missing.1["message"], "missing Myrlet-Connection-Id header");

    // A newer session supersedes the old one; the old token now reports its own cause.
    let (_socket, _newer) = hub.connect(&worker_id, &credential).await;
    let superseded = hub.post_worker(path, &credential, &connection, "{}").await;
    assert_eq!(superseded.0, 409, "{}", superseded.1);
    assert_eq!(
        superseded.1["message"],
        "the connection token was superseded"
    );
}

#[tokio::test]
async fn a_malformed_worker_frame_closes_with_1008() {
    let hub = start().await;
    let (_worker_id, _credential, mut socket, _connection) = hub.enrolled().await;

    socket
        .send(Message::Text("not json".to_string()))
        .await
        .unwrap();
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("the Hub closes the malformed session")
            .expect("the socket stays readable")
            .expect("a close frame arrives");
        if let Message::Close(Some(frame)) = message {
            assert_eq!(u16::from(frame.code), 1008);
            assert_eq!(&*frame.reason, "worker frame is not valid JSON");
            return;
        }
    }
}

#[tokio::test]
async fn a_worker_frame_with_an_obsolete_field_closes_with_a_shape_error() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, _connection) = hub.enrolled().await;

    let obsolete = serde_json::json!({
        "kind": "worker.heartbeat",
        "messageId": "msg_000000000000",
        "workerId": worker_id,
        "v": 1,
        "sentAtMs": 0,
        "payload": {},
    })
    .to_string();
    socket.send(Message::Text(obsolete)).await.unwrap();
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("the Hub closes the obsolete-field session")
            .expect("the socket stays readable")
            .expect("a close frame arrives");
        if let Message::Close(Some(frame)) = message {
            assert_eq!(u16::from(frame.code), 1008);
            assert_eq!(&*frame.reason, "worker frame contains an unknown field");
            return;
        }
    }
}

#[tokio::test]
async fn task_list_filters_are_validated_before_lookup() {
    let hub = start().await;

    for (path, param) in [
        ("/v1/tasks?parentTaskId=bad!id", "parentTaskId"),
        ("/v1/tasks?spaceId=bad%20id", "spaceId"),
        ("/v1/tasks?claimedWorkerId=not-canonical", "claimedWorkerId"),
        ("/v1/tasks?ownerWorkerId=not-canonical", "ownerWorkerId"),
        ("/v1/tasks?archived=bogus", "archived"),
        ("/v1/tasks?archived=include&archived=only", "archived"),
        ("/v1/tasks?limit=1&limit=2", "limit"),
    ] {
        let response = hub.get_admin(path).await;
        assert_eq!(response.0, 400, "{path}: {}", response.1);
        assert_eq!(
            response.1["error"], "InvalidInput",
            "{path}: {}",
            response.1
        );
        assert_eq!(response.1["param"], param, "{path}: {}", response.1);
    }
}
