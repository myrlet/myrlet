//! `Client` behavior verified against an in-process axum Hub stub.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use client::{Client, ClientError};
use futures::StreamExt;
use protocol::{PermissionTier, SpaceId, TaskDefinition, TaskId, WorkerId, WorkerUpdateRequest};
use serde_json::{json, Value};

async fn spawn(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{address}")
}

fn snapshot() -> Value {
    json!({
        "generatedAtMs": 1_764_070_000_500i64,
        "tasksTruncated": false,
        "totalTasks": 0,
        "workers": [],
        "tasks": []
    })
}

fn task_receipt() -> Value {
    json!({"id": "ABCDEFGHJKMNPQRS", "status":"queued", "ownerWorkerId":null})
}

fn task_record() -> Value {
    json!({
        "id": "ABCDEFGHJKMNPQRS",
        "rootTaskId": "ABCDEFGHJKMNPQRS",
        "depth": 1,
        "kind":"execution", "status": "held",
        "ownerWorkerId": null,
        "createdAtMs": 10,
        "updatedAtMs": 10,
        "finishedAtMs": null,
        "task": { "title": "Verify the build", "prompt": "Run the test suite." },
        "blockedBy": [],
        "claimedWorkerId": null,
        "slotId": null,
        "executorKind": null,
        "claimedAtMs": null,
        "cancelState": null,
        "cancelReason": null,
        "deliverable": { "result": null, "artifacts": [], "links": [] },
        "rounds": { "current": null, "observed": 0, "settled": 0,
                    "completedSteps": 0, "knownSteps": 0, "activeMs": 0, "usage": null },
        "workerOnline": false,
        "controlAvailable": false,
        "activityCount": 0,
        "run": null,
        "subtree": { "total": 1, "draft": 0, "held": 1, "queued": 0, "starting": 0, "running": 0,
                     "idle": 0, "closing": 0, "finished": 0, "failed":0, "cancelled": 0 }
    })
}

#[tokio::test]
async fn health_and_snapshot_match_the_contract() {
    let app = Router::new()
        .route(
            "/v1/health",
            get(|| async { Json(json!({ "status": "ok" })) }),
        )
        .route("/v1/snapshot", get(|| async { Json(snapshot()) }));
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let health = client.health().await.unwrap();
    assert_eq!(health.status, "ok");

    let snapshot = client.snapshot().await.unwrap();
    assert_eq!(snapshot.total_tasks, 0);
}

#[tokio::test]
async fn health_probe_reports_latency_and_the_hub_date_header() {
    let app = Router::new().route(
        "/v1/health",
        get(|| async {
            (
                [(axum::http::header::DATE, "Sat, 19 Dec 2026 14:28:17 GMT")],
                Json(json!({ "status": "ok" })),
            )
        }),
    );
    let client = Client::new(spawn(app).await, "").unwrap();
    let probe = client.health_probe().await.unwrap();
    assert_eq!(probe.status, "ok");
    assert_eq!(probe.server_time_ms, Some(1_797_690_497_000));
    assert!(probe.latency_ms < 10_000, "{}", probe.latency_ms);
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<(String, String)>>>);

async fn create_task(State(captured): State<Captured>, headers: HeaderMap) -> impl IntoResponse {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    captured
        .0
        .lock()
        .unwrap()
        .push((header("authorization"), header("idempotency-key")));
    Json(json!({ "task": task_receipt(), "eligible": true }))
}

#[tokio::test]
async fn create_task_sends_bearer_and_idempotency_key() {
    let captured = Captured::default();
    let app = Router::new()
        .route("/v1/tasks", post(create_task))
        .with_state(captured.clone());
    let client = Client::new(spawn(app).await, "admin-token").unwrap();
    let def: TaskDefinition =
        serde_json::from_str(r#"{"title":"Verify the build","prompt":"Run the test suite."}"#)
            .unwrap();

    let record = client.create_task("key-1", &def).await.unwrap();
    assert_eq!(record.id, TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
    assert_eq!(
        *captured.0.lock().unwrap(),
        vec![("Bearer admin-token".to_string(), "key-1".to_string())]
    );
}

#[tokio::test]
async fn hub_errors_map_to_typed_client_errors() {
    let app = Router::new()
        .route(
            "/v1/snapshot",
            get(|| async {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "Unauthorized", "message": "invalid token" })),
                )
            }),
        )
        .route(
            "/v1/tasks/:id",
            get(|| async {
                (
                    StatusCode::GONE,
                    Json(json!({ "error": "Gone", "message": "resource gone" })),
                )
            }),
        );
    let client = Client::new(spawn(app).await, "stale-token").unwrap();

    let error = client.snapshot().await.unwrap_err();
    // The Hub's structured 401 body survives so the caller keeps its message.
    let ClientError::Unauthorized(Some(detail)) = &error else {
        panic!("expected a structured unauthorized error: {error:?}");
    };
    assert_eq!(detail.code, "Unauthorized");
    assert_eq!(detail.message, "invalid token");
    assert!(!error.is_retryable());

    let error = client
        .get_task(&TaskId::new("ABCDEFGHJKMNPQRS").unwrap())
        .await
        .unwrap_err();
    assert!(matches!(error, ClientError::Http { status: 410, .. }));
}

#[tokio::test]
async fn http_error_details_are_parsed() {
    let app = Router::new().route(
        "/v1/stats",
        get(|| async {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "InvalidInput",
                    "message": "limit must be between 1 and 2000, got 0",
                    "hint": "use 1..=2000",
                    "field": "limit",
                    "param": "limit",
                })),
            )
        }),
    );
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let error = client.stats().await.unwrap_err();
    let detail = error.http_detail().expect("expected an HTTP detail");
    assert_eq!(detail.hint.as_deref(), Some("use 1..=2000"));
    assert_eq!(detail.field.as_deref(), Some("limit"));
    assert_eq!(detail.param.as_deref(), Some("limit"));
    assert!(
        error
            .to_string()
            .contains("limit must be between 1 and 2000"),
        "{error}"
    );
}

#[test]
fn debug_output_redacts_the_bearer() {
    let client = Client::new("http://127.0.0.1:1", "super-secret-token").unwrap();
    let rendered = format!("{client:?}");
    assert!(!rendered.contains("super-secret-token"), "{rendered}");
    assert!(rendered.contains("redacted"), "{rendered}");
}

#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Option<String>>>);

async fn events(State(seen): State<Seen>, headers: HeaderMap) -> Response {
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    *seen.0.lock().unwrap() = last_event_id;

    let data = r#"{"kind":"task.status_changed","createdAtMs":123,"payload":{"title":"héllo ✓"},"eventSeq":7,"epochId":"epoch-1"}"#;
    let body = format!("id: 43\nevent: task.status_changed\ndata: {data}\n\n").into_bytes();
    // Split inside a multi-byte UTF-8 character so chunks never align to char boundaries.
    let split = body.iter().position(|byte| *byte == 0xc3).unwrap() + 1;
    let chunks = vec![
        body[..split].to_vec(),
        body[split..split + 3].to_vec(),
        body[split + 3..].to_vec(),
    ];
    let stream = futures::stream::iter(chunks).then(|chunk| async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        Ok::<Vec<u8>, std::io::Error>(chunk)
    });

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from_stream(stream))
        .unwrap()
}

#[tokio::test]
async fn open_events_streams_fragmented_utf8_without_a_cursor() {
    let seen = Seen::default();
    let app = Router::new()
        .route("/v1/events", get(events))
        .with_state(seen.clone());
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let mut stream = client.open_events(None, None).await.unwrap();
    let event = stream.next().await.unwrap().unwrap();
    assert_eq!(event.kind, "task.status_changed");
    assert_eq!(event.payload["title"], "héllo ✓");
    assert!(stream.next().await.is_none());
    assert_eq!(seen.0.lock().unwrap().as_deref(), None);
}

#[tokio::test]
async fn a_single_chunk_with_many_events_is_not_rejected() {
    let app = Router::new().route(
        "/v1/events",
        get(|| async {
            let mut body = String::new();
            for seq in 1..=300u64 {
                let data = format!(
                    r#"{{"kind":"task.status_changed","createdAtMs":{seq},"payload":{{}},"eventSeq":{seq},"epochId":"epoch-1"}}"#
                );
                body.push_str(&format!(
                    "id: {seq}\nevent: task.status_changed\ndata: {data}\n\n"
                ));
            }
            // One transport chunk carrying every frame; chunking must not bound the page.
            let stream =
                futures::stream::iter(vec![Ok::<Vec<u8>, std::io::Error>(body.into_bytes())]);
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap()
        }),
    );
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let mut stream = client.open_events(None, None).await.unwrap();
    let mut count = 0;
    while let Some(item) = stream.next().await {
        item.expect("a large single chunk must stream without a frame-count cap");
        count += 1;
    }
    assert_eq!(count, 300);
}

#[test]
fn invalid_base_urls_are_rejected() {
    assert!(matches!(
        Client::new("not-a-url", "token"),
        Err(ClientError::InvalidUrl(_))
    ));
    assert!(matches!(
        Client::new("ftp://hub.example", "token"),
        Err(ClientError::InvalidUrl(_))
    ));
}

/// Rejection is shared by every ID route: the value must be one protocol path segment,
/// so dot segments, the percent-encoded dot segments a URL parser would collapse,
/// separators, query/fragment delimiters, non-ASCII, and over-long values never reach a
/// request. The error message states the rule without echoing the rejected value.
#[tokio::test]
async fn path_segments_that_could_escape_the_route_are_rejected_client_side() {
    let client = Client::new("http://127.0.0.1:1", "token").unwrap();
    let mut bad = [
        "",
        ".",
        "..",
        "%2e",
        "%2e%2e",
        "%2E%2E",
        ".%2e",
        "..%2fworkers",
        "tasks/../workers",
        "a/b",
        "a\\b",
        "a?x=1",
        "a#fragment",
        "a b",
        "wkr_Ünicode",
    ]
    .map(str::to_string)
    .to_vec();
    bad.push("a".repeat(129));

    for raw in bad {
        assert!(TaskId::new(raw.as_str()).is_err(), "Task ID {raw:?}");
        assert!(WorkerId::new(raw.as_str()).is_err(), "Worker ID {raw:?}");
        let rejected = || {
            Err(ClientError::InvalidArgument(
                "the value is not a canonical identifier for its kind".to_string(),
            ))
        };
        assert_eq!(
            client
                .get_space(&SpaceId::new(raw.as_str()))
                .await
                .map(|_| ()),
            rejected(),
            "Space ID {raw:?}"
        );
        assert_eq!(
            client.remove_capability(raw.as_str()).await.map(|_| ()),
            rejected(),
            "capability name {raw:?}"
        );
    }
}

fn prompt_value(id: &str) -> Value {
    json!({
        "id": id,
        "name": "myrlet",
        "text": "Review safely.",
        "isDefault": true,
        "createdAtMs": 1,
        "updatedAtMs": 2
    })
}

/// Prompt operations validate the Prompt ID against the scope rule before building a URL,
/// so a malformed scope never sends a request that could target a different resource.
#[tokio::test]
async fn prompt_ids_are_validated_before_any_request() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route("/v1/prompts/:id", any(record_prompt_request))
        .with_state(seen.clone());
    let client = Client::new(spawn(app).await, "admin-token").unwrap();
    let invalid = || {
        Err(ClientError::InvalidArgument(
            protocol::PROMPT_ID_RULE.to_string(),
        ))
    };
    let long_key = "k".repeat(protocol::MAX_PROMPT_KEY_CHARS + 1);

    for id in [
        "review?x",
        "review#fragment",
        "review/x",
        "review:x",
        "Review",
        "-review",
        "space",
        "worker",
        long_key.as_str(),
        "a/b",
        "..",
        "%2e%2e",
        "hub?x=1",
        "space:",
        "space:..",
        "worker:not-a-worker",
        "prompt:hub",
    ] {
        assert_eq!(
            client.get_prompt(id).await.map(|_| ()),
            invalid(),
            "prompt read {id:?}"
        );
        assert_eq!(
            client
                .put_prompt(id, &protocol::PutPromptRequest { text: "ok".into() })
                .await
                .map(|_| ()),
            invalid(),
            "prompt write {id:?}"
        );
        assert_eq!(
            client.delete_prompt(id).await.map(|_| ()),
            invalid(),
            "prompt delete {id:?}"
        );
    }

    assert!(
        seen.0.lock().unwrap().is_empty(),
        "validation must reject before any request is sent"
    );
}

async fn record_prompt_request(
    State(seen): State<SeenPaths>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    body: Option<axum::Json<Value>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let body = body.map(|axum::Json(value)| value.to_string());
    seen.0
        .lock()
        .unwrap()
        .push((method.to_string(), uri.to_string(), body));
    if method == axum::http::Method::DELETE {
        Json(json!({ "id": "hub", "removed": true })).into_response()
    } else {
        Json(prompt_value("hub")).into_response()
    }
}

/// Prompt CRUD uses the canonical id path and sends the exact request body.
#[tokio::test]
async fn prompt_crud_uses_the_canonical_routes() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/prompts",
            get(|| async {
                Json(json!({ "prompts": [{
                    "id": "hub", "name": "myrlet", "byteLength": 14,
                    "isDefault": true,
                    "createdAtMs": 1, "updatedAtMs": 2
                }] }))
            }),
        )
        .route(
            "/v1/prompts/:id",
            get(record_prompt_request)
                .put(record_prompt_request)
                .delete(record_prompt_request),
        )
        .with_state(seen.clone());
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let list = client.list_prompts().await.unwrap();
    assert_eq!(list.prompts[0].id, "hub");
    assert_eq!(list.prompts[0].byte_length, 14);
    assert!(list.prompts[0].is_default);

    let prompt = client.get_prompt("space:build+ops:prod").await.unwrap();
    assert_eq!(prompt.id, "hub");
    assert!(prompt.is_default);
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "GET");
    assert_eq!(recorded.1, "/v1/prompts/space:build+ops:prod");

    let _ = client
        .put_prompt(
            "hub",
            &protocol::PutPromptRequest {
                text: "# Hub\n".into(),
            },
        )
        .await
        .unwrap();
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "PUT");
    assert_eq!(recorded.1, "/v1/prompts/hub");
    let body: Value = serde_json::from_str(recorded.2.as_deref().unwrap()).unwrap();
    assert_eq!(body["text"], "# Hub\n");

    let removed = client
        .delete_prompt("worker:0000000000000000")
        .await
        .unwrap();
    assert_eq!(removed.id, "hub");
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "DELETE");
    assert_eq!(recorded.1, "/v1/prompts/worker:0000000000000000");

    // A named key uses the same routes with the key as the path segment.
    let _ = client.get_prompt("review").await.unwrap();
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "GET");
    assert_eq!(recorded.1, "/v1/prompts/review");
    let _ = client
        .put_prompt(
            "review",
            &protocol::PutPromptRequest {
                text: "# Review\n".into(),
            },
        )
        .await
        .unwrap();
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "PUT");
    assert_eq!(recorded.1, "/v1/prompts/review");
    let body: Value = serde_json::from_str(recorded.2.as_deref().unwrap()).unwrap();
    assert_eq!(body["text"], "# Review\n");
    let _ = client.delete_prompt("review").await.unwrap();
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "DELETE");
    assert_eq!(recorded.1, "/v1/prompts/review");
}

/// Valid IDs and capability names still reach the Hub unchanged, including Space IDs
/// with the `+` and `:` characters their own identifier rule allows.
#[tokio::test]
async fn valid_ids_and_capability_names_still_reach_the_hub() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/tasks/:id",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({ "task": task_record() }))
                },
            ),
        )
        .route(
            "/v1/workers/:id",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({ "worker": {
                        "workerId": "0000000000000000",
                        "online": true,
                        "revoked": false,
                        "approval": "approved",
                        "permissionTier": "owner",
                        "draining": false,
                        "lastSeenAtMs": 1,
                        "activeTasks": 0,
                        "inventory": null,
                        "name": null
                    }}))
                },
            ),
        )
        .route(
            "/v1/spaces/:id",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({
                        "id": "build+ops:prod",
                        "name": "Build ops",
                        "createdAtMs": 1,
                        "updatedAtMs": 2
                    }))
                },
            ),
        )
        .route(
            "/v1/capabilities/:name",
            axum::routing::delete(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("DELETE".to_string(), uri.to_string(), None));
                    Json(json!({ "name": "docker-build", "removed": true }))
                },
            ),
        )
        .with_state(seen.clone());
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let read = client
        .get_task(&TaskId::new("ABCDEFGHJKMNPQRT").unwrap())
        .await
        .unwrap();
    let protocol::TaskReadResponse::Full { task, .. } = read else {
        panic!("the stub returns a full Task");
    };
    assert_eq!(task.id, TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
    let worker = client
        .get_worker(&WorkerId::new("0000000000000000").unwrap())
        .await
        .unwrap();
    assert_eq!(
        worker.worker.worker_id,
        WorkerId::new("0000000000000000").unwrap()
    );
    let space = client
        .get_space(&SpaceId::new("build+ops:prod"))
        .await
        .unwrap();
    assert_eq!(space.id, SpaceId::new("build+ops:prod"));
    let removed = client.remove_capability("docker-build").await.unwrap();
    assert!(removed.removed);

    let paths: Vec<(String, String)> = seen
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|request| (request.0.clone(), request.1.clone()))
        .collect();
    assert_eq!(
        paths,
        vec![
            ("GET".to_string(), "/v1/tasks/ABCDEFGHJKMNPQRT".to_string()),
            (
                "GET".to_string(),
                "/v1/workers/0000000000000000".to_string()
            ),
            ("GET".to_string(), "/v1/spaces/build+ops:prod".to_string()),
            (
                "DELETE".to_string(),
                "/v1/capabilities/docker-build".to_string()
            ),
        ]
    );
}

/// One recorded request: method, path, and an optional key or body payload.
type RecordedRequest = (String, String, Option<String>);

#[derive(Clone, Default)]
struct SeenPaths(Arc<Mutex<Vec<RecordedRequest>>>);

#[tokio::test]
async fn ownership_and_activity_use_the_task_scoped_routes() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/tasks/:id/owner",
            post(
                |State(seen): State<SeenPaths>, headers: HeaderMap| async move {
                    let key = headers
                        .get("idempotency-key")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    seen.0.lock().unwrap().push((
                        "POST".to_string(),
                        "/v1/tasks/ABCDEFGHJKMNPQRS/owner".to_string(),
                        key,
                    ));
                    Json(task_receipt())
                },
            ),
        )
        .route(
            "/v1/tasks/:id/activity",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({
                        "taskId": "ABCDEFGHJKMNPQRS",
                        "items": [
                            { "seq": 0, "kind": "message",
                              "data": { "role": "assistant", "status": "completed", "text": "do it" } },
                            { "seq": 1, "kind": "toolCall",
                              "data": { "status": "completed", "name": "Read" } }
                        ],
                        "nextSeq": 2,
                        "truncated": true
                    }))
                },
            ),
        )
        .with_state(seen.clone());
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let taken = client
        .take_ownership("owner-key", &TaskId::new("ABCDEFGHJKMNPQRS").unwrap())
        .await
        .unwrap();
    assert_eq!(taken.id, TaskId::new("ABCDEFGHJKMNPQRS").unwrap());

    let page = client
        .get_task_activity(&TaskId::new("ABCDEFGHJKMNPQRS").unwrap(), Some(4), Some(10))
        .await
        .unwrap();
    assert_eq!(page.task_id, TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.next_seq, Some(2));
    assert!(page.truncated);

    let requests = seen.0.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].0, "POST");
    assert_eq!(requests[0].2.as_deref(), Some("owner-key"));
    assert_eq!(requests[1].0, "GET");
    assert_eq!(
        requests[1].1,
        "/v1/tasks/ABCDEFGHJKMNPQRS/activity?after=4&limit=10"
    );
}

#[tokio::test]
async fn worker_update_and_capabilities_use_the_contract_routes() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/workers/:id",
            axum::routing::patch(
                |State(seen): State<SeenPaths>, axum::Json(body): axum::Json<Value>| async move {
                    seen.0.lock().unwrap().push((
                        "PATCH".to_string(),
                        "/v1/workers/0000000000000000".to_string(),
                        Some(body.to_string()),
                    ));
                    Json(json!({
                        "workerId": "0000000000000000",
                        "permissionTier": "owner",
                        "name": "builder",
                        "draining": false
                    }))
                },
            ),
        )
        .route(
            "/v1/capabilities",
            get(|| async {
                Json(json!({
                    "capabilities": [
                        { "name": "docker", "description": "containers", "createdAtMs": 1 }
                    ]
                }))
            })
            .post(|axum::Json(body): axum::Json<Value>| async move {
                Json(json!({ "capability": {
                    "name": body["name"].clone(),
                    "description": body["description"].clone(),
                    "createdAtMs": 2
                }}))
            }),
        )
        .route(
            "/v1/capabilities/:name",
            axum::routing::delete(
                |axum::extract::Path(name): axum::extract::Path<String>| async move {
                    Json(json!({ "name": name, "removed": true }))
                },
            ),
        )
        .with_state(seen.clone());
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let updated = client
        .update_worker(
            &WorkerId::new("0000000000000000").unwrap(),
            &WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                name: Some("builder".into()),
                draining: Some(true),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.permission_tier, PermissionTier::Owner);
    assert_eq!(updated.name.as_deref(), Some("builder"));
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "PATCH");
    assert_eq!(recorded.1, "/v1/workers/0000000000000000");
    let body: Value = serde_json::from_str(recorded.2.as_deref().unwrap()).unwrap();
    assert_eq!(body["permissionTier"], "owner");
    assert_eq!(body["name"], "builder");
    assert_eq!(body["draining"], true);
    assert!(body.get("roles").is_none());

    let list = client.list_capabilities().await.unwrap();
    assert_eq!(list.capabilities[0].name, "docker");
    let added = client
        .create_capability(&protocol::CreateCapabilityRequest {
            name: "xcode".into(),
            description: "macOS Xcode".into(),
        })
        .await
        .unwrap();
    assert_eq!(added.capability.name, "xcode");
    let removed = client.remove_capability("xcode").await.unwrap();
    assert_eq!(removed.name, "xcode");
    assert!(removed.removed);
}

#[tokio::test]
async fn list_tasks_applies_the_hub_path_prefix_once() {
    let app = Router::new().route(
        "/broker/v1/tasks",
        get(|| async {
            Json(json!({"tasks": [], "totalTasks": 0, "truncated": false, "nextCursor": null}))
        }),
    );
    let client = Client::new(format!("{}/broker/", spawn(app).await), "test-token").unwrap();
    let page = client
        .list_tasks(&protocol::TaskListQuery::default())
        .await
        .unwrap();
    assert!(page.tasks.is_empty());
}

#[tokio::test]
async fn list_tasks_builds_a_filtered_cursor_query_and_reads_stats() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/tasks",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({
                        "tasks": [],
                        "totalTasks": 0,
                        "truncated": false,
                        "nextCursor": null
                    }))
                },
            ),
        )
        .route(
            "/v1/stats",
            get(|| async {
                Json(json!({
                    "generatedAtMs": 1,
                    "workers": { "online": 1, "offline": 0, "pendingApproval": 0 },
                    "tasks": { "draft": 0, "held": 0, "queued": 1, "starting": 0, "running": 0,
                               "idle": 0, "closing": 0, "finished": 0, "failed":0, "cancelled": 0 },
                    "totals": { "tasks": 1 },
                    "queued": { "count": 1, "oldestQueuedForMs": 100, "dependencyReady": 1 }
                }))
            }),
        )
        .with_state(seen.clone());
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let query = protocol::TaskListQuery {
        status: Some(protocol::TaskStatus::Queued),
        space_id: Some(protocol::SpaceId::new("build+ops:prod")),
        claimed_worker_id: Some(WorkerId::new("0000000000000000").unwrap()),
        limit: Some(25),
        cursor: Some("1764070000000:ABCDEFGHJKMNPQRS".into()),
        ..Default::default()
    };
    let page = client.list_tasks(&query).await.unwrap();
    assert!(page.next_cursor.is_none());
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "GET");
    assert!(recorded.1.starts_with("/v1/tasks?"), "{}", recorded.1);
    assert!(recorded.1.contains("status=queued"), "{}", recorded.1);
    assert!(
        recorded.1.contains("spaceId=build%2Bops%3Aprod"),
        "`+` and `:` are percent-encoded and stay one filter value: {}",
        recorded.1
    );
    assert!(recorded.1.contains("claimedWorkerId=0000000000000000"));
    assert!(recorded
        .1
        .contains("cursor=1764070000000%3AABCDEFGHJKMNPQRS"));
    assert!(recorded.1.contains("limit=25"));

    let overview = client.stats().await.unwrap();
    assert_eq!(overview.workers.online, 1);
    assert_eq!(overview.tasks.queued, 1);
    assert_eq!(overview.queued.dependency_ready, 1);
}

/// A sink that rejects every write, modelling a full or unwritable output file.
struct FailingWriter;

impl tokio::io::AsyncWrite for FailingWriter {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        _buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::task::Poll::Ready(Err(std::io::Error::other("disk full")))
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn a_download_writer_failure_is_local_not_transport() {
    let app = Router::new().route(
        "/v1/tasks/:task_id/deliverable/artifacts/:artifact_id",
        get(|| async { b"payload".to_vec() }),
    );
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let error = client
        .download_artifact(
            &TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            "art_1",
            &mut FailingWriter,
        )
        .await
        .expect_err("the sink rejects the bytes");

    assert!(matches!(error, ClientError::Write(_)), "{error:?}");
    assert!(
        !error.is_retryable(),
        "a local sink failure must not be retried as a transport blip"
    );
}

#[tokio::test]
async fn authenticated_reads_refuse_redirects_and_bound_unstructured_errors() {
    let app = Router::new()
        .route(
            "/v1/snapshot",
            get(|| async { axum::response::Redirect::temporary("/target") }),
        )
        .route("/target", get(|| async { Json(snapshot()) }))
        .route(
            "/v1/stats",
            get(|| async { (StatusCode::SERVICE_UNAVAILABLE, "x".repeat(64 * 1024)) }),
        );
    let client = Client::new(spawn(app).await, "admin-token").unwrap();
    assert!(matches!(
        client.snapshot().await,
        Err(ClientError::Http { status: 307, .. })
    ));
    let error = client.stats().await.unwrap_err();
    assert!(error.is_retryable());
    assert!(error.to_string().len() < 200);
}

#[tokio::test]
async fn transport_ignores_environment_proxies_for_hub_credentials() {
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind proxy listener");
    let proxy_addr = proxy.local_addr().expect("proxy address");
    let proxy_hits = Arc::new(AtomicUsize::new(0));
    let proxy_hits_task = Arc::clone(&proxy_hits);
    let proxy_task = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut stream, _peer)) = proxy.accept().await {
            proxy_hits_task.fetch_add(1, Ordering::SeqCst);
            let mut buffer = [0_u8; 512];
            let _ = stream.read(&mut buffer).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        }
    });
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind temporary port");
    let closed_addr = closed.local_addr().expect("closed address");
    drop(closed);

    let proxy_value = format!("http://{proxy_addr}");
    let keys = ["HTTP_PROXY", "ALL_PROXY", "http_proxy", "all_proxy"];
    let bypass = ["NO_PROXY", "no_proxy"];
    let saved: Vec<_> = keys
        .iter()
        .chain(bypass.iter())
        .map(|key| (*key, std::env::var_os(key)))
        .collect();
    for key in keys {
        std::env::set_var(key, &proxy_value);
    }
    for key in bypass {
        std::env::remove_var(key);
    }
    let client = Client::new(format!("http://{closed_addr}"), "secret-token")
        .expect("closed loopback port is a valid origin");
    let error = client
        .snapshot()
        .await
        .expect_err("the closed direct target must fail");
    for (key, value) in saved {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
    proxy_task.abort();

    assert!(
        matches!(error, ClientError::Transport(_)),
        "the client must connect directly, not via the proxy: {error:?}"
    );
    assert_eq!(
        proxy_hits.load(Ordering::SeqCst),
        0,
        "the environment proxy must never receive the credential"
    );
}

#[tokio::test]
async fn sse_stream_transport_errors_never_echo_the_request_url() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind raw SSE listener");
    let address = listener.local_addr().expect("SSE address");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept SSE client");
        let mut request = [0_u8; 512];
        let _ = stream.read(&mut request).await;
        let _ = stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 100\r\nConnection: close\r\n\r\ndata: partial\n",
            )
            .await;
        let _ = stream.shutdown().await;
    });
    let client = Client::new(format!("http://{address}"), "secret-token").unwrap();
    let mut stream = client
        .open_events(None, None)
        .await
        .expect("SSE handshake succeeds");
    let error = stream
        .next()
        .await
        .expect("the truncated stream yields an error")
        .expect_err("the body cannot complete cleanly");
    assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
    let text = error.to_string();
    assert!(!text.contains("http://"), "{text}");
    assert!(!text.contains(&address.to_string()), "{text}");
    server.abort();
}

#[tokio::test]
async fn task_archive_download_streams_bytes_and_returns_the_response_metadata() {
    let body = b"raw stdout\n\xff".to_vec();
    let sha256 = protocol::sha256_hex(&body);
    let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let seen = SeenPaths::default();
    let response_body = body.clone();
    let response_sha256 = sha256.clone();
    let app = Router::new()
        .route(
            "/v1/tasks/:id/archive",
            get(
                move |State(seen): State<SeenPaths>, headers: HeaderMap, uri: axum::http::Uri| {
                    let body = response_body.clone();
                    let sha256 = response_sha256.clone();
                    async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_owned);
                        seen.0
                            .lock()
                            .unwrap()
                            .push(("GET".to_string(), uri.to_string(), auth));
                        let mut response = Response::new(Body::from(body.clone()));
                        let headers = response.headers_mut();
                        headers.insert(
                            axum::http::header::CONTENT_LENGTH,
                            axum::http::HeaderValue::from_str(&body.len().to_string()).unwrap(),
                        );
                        headers.insert(
                            axum::http::header::ETAG,
                            axum::http::HeaderValue::from_str(&format!("\"{sha256}\"")).unwrap(),
                        );
                        response
                    }
                },
            ),
        )
        .with_state(seen.clone());
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let mut output = Vec::new();
    let metadata = client
        .download_task_archive(&task_id, &mut output)
        .await
        .unwrap();
    assert_eq!(metadata.raw_length, body.len() as u64);
    assert_eq!(metadata.raw_sha256, sha256);
    assert_eq!(output, body);
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "GET");
    assert_eq!(recorded.1, format!("/v1/tasks/{task_id}/archive"));
    assert_eq!(recorded.2.as_deref(), Some("Bearer admin-token"));
}

#[tokio::test]
async fn task_archive_download_requires_bounded_length_and_sha256_etag() {
    let valid_sha256 = protocol::sha256_hex(b"raw");
    let app = Router::new().route(
        "/v1/tasks/:id/archive",
        get(
            |axum::extract::Path(id): axum::extract::Path<String>| async move {
                match id.as_str() {
                    "AAAAAAAAAAAAAAAA" => Response::builder()
                        .status(StatusCode::OK)
                        .header(axum::http::header::ETAG, format!("\"{valid_sha256}\""))
                        .body(Body::from_stream(futures::stream::once(async {
                            Ok::<_, std::io::Error>(b"raw".to_vec())
                        })))
                        .unwrap(),
                    "BBBBBBBBBBBBBBBB" => Response::builder()
                        .status(StatusCode::OK)
                        .header(axum::http::header::ETAG, "\"not-a-sha256\"")
                        .body(Body::from("raw"))
                        .unwrap(),
                    "CCCCCCCCCCCCCCCC" => Response::builder()
                        .status(StatusCode::OK)
                        .header(
                            axum::http::header::CONTENT_LENGTH,
                            (protocol::MAX_ARCHIVE_UNCOMPRESSED_BYTES + 1).to_string(),
                        )
                        .header(axum::http::header::ETAG, format!("\"{valid_sha256}\""))
                        .body(Body::from_stream(futures::stream::pending::<
                            Result<Vec<u8>, std::io::Error>,
                        >()))
                        .unwrap(),
                    _ => StatusCode::NOT_FOUND.into_response(),
                }
            },
        ),
    );
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    for (id, needle) in [
        ("AAAAAAAAAAAAAAAA", "Content-Length"),
        ("BBBBBBBBBBBBBBBB", "ETag"),
        ("CCCCCCCCCCCCCCCC", "maximum size"),
    ] {
        let mut output = Vec::new();
        let error = client
            .download_task_archive(&TaskId::new(id).unwrap(), &mut output)
            .await
            .unwrap_err();
        assert!(matches!(error, ClientError::Decode(_)), "{id}: {error:?}");
        assert!(error.to_string().contains(needle), "{id}: {error}");
        assert!(!error.is_retryable());
    }
}

#[tokio::test]
async fn task_archive_download_writer_failure_is_local_not_transport() {
    let body = b"payload".to_vec();
    let sha256 = protocol::sha256_hex(&body);
    let response_body = body.clone();
    let app = Router::new().route(
        "/v1/tasks/:id/archive",
        get(move || {
            let body = response_body.clone();
            let sha256 = sha256.clone();
            async move {
                Response::builder()
                    .status(StatusCode::OK)
                    .header(axum::http::header::CONTENT_LENGTH, body.len().to_string())
                    .header(axum::http::header::ETAG, format!("\"{sha256}\""))
                    .body(Body::from(body))
                    .unwrap()
            }
        }),
    );
    let client = Client::new(spawn(app).await, "admin-token").unwrap();
    let error = client
        .download_task_archive(
            &TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            &mut FailingWriter,
        )
        .await
        .expect_err("the sink rejects the bytes");
    assert!(matches!(error, ClientError::Write(_)), "{error:?}");
    assert!(!error.is_retryable());
}

#[tokio::test]
async fn document_revision_reads_use_canonical_routes_and_validate_ids() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/documents/:id/revisions",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    if uri.path().contains("space:empty:memory") {
                        return Json(json!({ "revisions": [] })).into_response();
                    }
                    if uri.query() == Some("revision=2") {
                        return Json(json!({ "revisions": [{
                            "revision": 2,
                            "markdown": "# Board v2\n",
                            "updatedBy": { "kind": "admin" },
                            "savedAtMs": 20
                        }] }))
                        .into_response();
                    }
                    Json(json!({ "revisions": [
                        {
                            "revision": 2,
                            "markdown": "# Board v2\n",
                            "updatedBy": { "kind": "admin" },
                            "savedAtMs": 20
                        },
                        {
                            "revision": 1,
                            "markdown": "# Board v1\n",
                            "updatedBy": { "kind": "worker", "workerId": "0000000000000000" },
                            "savedAtMs": 10
                        }
                    ] }))
                    .into_response()
                },
            ),
        )
        .with_state(seen.clone());
    let client = Client::new(spawn(app).await, "admin-token").unwrap();

    let list = client
        .list_document_revisions("space:myrlet:board")
        .await
        .unwrap();
    assert_eq!(list.revisions.len(), 2);
    assert_eq!(list.revisions[0].revision, 2);
    assert_eq!(list.revisions[1].markdown, "# Board v1\n");
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "GET");
    assert_eq!(recorded.1, "/v1/documents/space:myrlet:board/revisions");

    let revision = client.get_document_revision("hub:memory", 2).await.unwrap();
    assert_eq!(revision.revision, 2);
    assert_eq!(revision.markdown, "# Board v2\n");
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.1, "/v1/documents/hub:memory/revisions?revision=2");

    let missing = client
        .get_document_revision("space:empty:memory", 1)
        .await
        .unwrap_err();
    assert!(matches!(missing, ClientError::Decode(_)), "{missing:?}");
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(
        recorded.1,
        "/v1/documents/space:empty:memory/revisions?revision=1"
    );

    let invalid = client.list_document_revisions("doc:hub").await.unwrap_err();
    assert!(
        matches!(invalid, ClientError::InvalidArgument(_)),
        "{invalid:?}"
    );
    assert_eq!(
        seen.0.lock().unwrap().len(),
        0,
        "invalid IDs never reach the Hub"
    );
}
