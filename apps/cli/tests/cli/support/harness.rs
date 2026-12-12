//! In-process axum stub Hub used by the CLI integration tests.
#![allow(unused_imports)]

use std::collections::{HashMap, HashSet};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use futures::StreamExt;
use serde_json::{json, Value};

use crate::support::events::events_route;
use crate::support::fixtures::*;

/// How the stub answers `GET /v1/events`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum EventsMode {
    /// Replay two events and close, as a plain Hub would.
    #[default]
    Replay,
    /// Replay from `Last-Event-ID`, delivering one further event on each reconnect.
    Resume,
    /// Reject the first request with `410 CursorExpired`, then deliver one event.
    ExpireFirst,
    /// Never send a frame and keep the response open, as a quiet stream.
    Quiet,
    /// Send only an unrelated event first; later requests finish `targeted_task`.
    UnrelatedThenTerminal,
    /// Finish `targeted_task` when the first request arrives, then send its event.
    TerminalOnFirstEvent,
    /// Finish `targeted_task` when the first request arrives, then answer `410`.
    ExpireAfterTerminal,
    /// Deliver one unrelated event, finish `targeted_task`, then fail the stream body so
    /// the client sees a retryable transport error and reconnects from the delivered cursor.
    TransientFailure,
}

/// How the stub answers `POST /v1/tasks`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SubmitReply {
    /// A normal created Task.
    #[default]
    Ok,
    /// An ambiguous server failure: the request may already have committed.
    ServerError,
    /// A success status whose response body cannot be decoded.
    InvalidJson,
}

/// How the stub answers `POST /v1/tasks/{id}/cancel`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum CancelReply {
    /// A normal cancelled Task.
    #[default]
    Ok,
    /// A permission-tier denial.
    Forbidden,
    /// A validation failure carrying structured error details.
    InvalidInput,
}

/// How the stub answers `POST /v1/auth/device-token`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DeviceTokenReply {
    /// A normal one-time approval.
    #[default]
    Approved,
    /// The request expired before redemption.
    Expired,
    /// The request's credential was already redeemed.
    Consumed,
    /// An existing Admin denied the request.
    Denied,
}

#[derive(Clone, Default)]
pub(crate) struct Hub {
    pub(crate) log: Arc<Mutex<Vec<Recorded>>>,
    pub(crate) device_token_reply: Arc<Mutex<DeviceTokenReply>>,
    /// Structured `input` the stub reports on every full Task read.
    pub(crate) task_input: Arc<Mutex<Option<Value>>>,
    pub(crate) events_mode: Arc<Mutex<EventsMode>>,
    pub(crate) events_requests: Arc<Mutex<usize>>,
    pub(crate) submit_reply: Arc<Mutex<SubmitReply>>,
    pub(crate) cancel_reply: Arc<Mutex<CancelReply>>,
    /// Per-Task status this stub reports; absent IDs keep the default `R1DX502S605EFK24` record.
    pub(crate) task_statuses: Arc<Mutex<HashMap<String, String>>>,
    /// Task IDs this stub answers with `404 NotFound`.
    pub(crate) missing_tasks: Arc<Mutex<HashSet<String>>>,
    /// Task IDs this stub answers with `403 Forbidden`.
    pub(crate) forbidden_tasks: Arc<Mutex<HashSet<String>>>,
    /// Per-Task delay before a full Task read answers, used to exercise the deadline.
    pub(crate) task_read_delays: Arc<Mutex<HashMap<String, std::time::Duration>>>,
    /// Overrides the `eventCursor` every Task list returns.
    pub(crate) task_cursor: Arc<Mutex<Option<u64>>>,
    /// The `(id, status)` a targeted event mode finishes and reports.
    pub(crate) targeted_task: Arc<Mutex<Option<(String, String)>>>,
    /// One confirmed Artifact advertised on Task detail and served by its download route.
    pub(crate) artifact: Arc<Mutex<Option<ArtifactStub>>>,
}

/// A confirmed Artifact the stub advertises and serves.
#[derive(Clone)]
pub(crate) struct ArtifactStub {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) media_type: Option<String>,
    pub(crate) size_bytes: u64,
    pub(crate) sha256: String,
    /// The bytes the download route serves, which may deliberately differ from the metadata.
    pub(crate) bytes: Vec<u8>,
    /// End the response body with a transport error after serving `bytes`.
    pub(crate) interrupted: bool,
}

impl Hub {
    pub(crate) fn with_task_input(input: Value) -> Self {
        Self {
            task_input: Arc::new(Mutex::new(Some(input))),
            ..Self::default()
        }
    }

    pub(crate) fn with_cancel_reply(reply: CancelReply) -> Self {
        Self {
            cancel_reply: Arc::new(Mutex::new(reply)),
            ..Self::default()
        }
    }

    pub(crate) fn with_artifact(artifact: ArtifactStub) -> Self {
        Self {
            artifact: Arc::new(Mutex::new(Some(artifact))),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Recorded {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) key: Option<String>,
    pub(crate) authorization: Option<String>,
    pub(crate) body: Value,
    pub(crate) last_event_id: Option<String>,
}

impl Hub {
    pub(crate) fn push(&self, request: Recorded) {
        self.log.lock().unwrap().push(request);
    }
    pub(crate) fn all(&self) -> Vec<Recorded> {
        self.log.lock().unwrap().clone()
    }
}

pub(crate) async fn capture(
    State(hub): State<Hub>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let (parts, body) = request.into_parts();
    let header = |name: &str| {
        parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let key = header("idempotency-key");
    let authorization = header("authorization");
    let last_event_id = header("last-event-id");
    let bytes = axum::body::to_bytes(body, usize::MAX)
        .await
        .unwrap_or_default();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    hub.push(Recorded {
        method: parts.method.to_string(),
        path: parts
            .uri
            .path_and_query()
            .map(std::string::ToString::to_string)
            .unwrap_or_default(),
        key,
        authorization,
        body,
        last_event_id,
    });
    next.run(axum::extract::Request::from_parts(parts, Body::from(bytes)))
        .await
}

pub(crate) fn router(hub: Hub) -> Router {
    let task_input = Arc::clone(&hub.task_input);
    let submit_reply = Arc::clone(&hub.submit_reply);
    let cancel_reply = Arc::clone(&hub.cancel_reply);
    let event_hub = hub.clone();
    let task_statuses = Arc::clone(&hub.task_statuses);
    let missing_tasks = Arc::clone(&hub.missing_tasks);
    let forbidden_tasks = Arc::clone(&hub.forbidden_tasks);
    let task_read_delays = Arc::clone(&hub.task_read_delays);
    let task_cursor = Arc::clone(&hub.task_cursor);
    let device_token_reply = Arc::clone(&hub.device_token_reply);
    let task_read_artifact = Arc::clone(&hub.artifact);
    let download_artifact = Arc::clone(&hub.artifact);
    Router::new()
        .route(
            "/v1/health",
            get(|| async { Json(json!({ "status": "ok" })) }),
        )
        .route(
            "/v1/auth/device-requests",
            post(|| async {
                (
                    StatusCode::CREATED,
                    Json(json!({
                        "requestId": "req_login",
                        "deviceCode": "device-secret",
                        "userCode": "7K3M9QZX",
                        "verificationUrl": "http://127.0.0.1/approve",
                        "expiresAtMs": 3_000,
                        "pollIntervalSeconds": 1,
                    })),
                )
            }),
        )
        .route(
            "/v1/auth/device-token",
            post(move || {
                let device_token_reply = Arc::clone(&device_token_reply);
                async move {
                    match *device_token_reply.lock().unwrap() {
                        DeviceTokenReply::Approved => (
                            StatusCode::OK,
                            Json(json!({
                                "status": "approved",
                                "credentialId": "adm_login",
                                "credential": "new-admin-token",
                            })),
                        )
                            .into_response(),
                        DeviceTokenReply::Expired => (
                            StatusCode::GONE,
                            Json(json!({
                                "error": "DeviceAuthorizationExpired",
                                "message": "the device authorization request expired",
                            })),
                        )
                            .into_response(),
                        DeviceTokenReply::Consumed => (
                            StatusCode::GONE,
                            Json(json!({
                                "error": "DeviceAuthorizationConsumed",
                                "message": "the device authorization request was already redeemed",
                            })),
                        )
                            .into_response(),
                        DeviceTokenReply::Denied => (
                            StatusCode::FORBIDDEN,
                            Json(json!({
                                "error": "DeviceAuthorizationDenied",
                                "message": "the device authorization request was denied",
                            })),
                        )
                            .into_response(),
                    }
                }
            }),
        )
        .route(
            "/v1/admin/device-requests",
            get(|| async {
                Json(json!({ "requests": [{
                    "requestId": "req_1", "userCode": "7K3M9QZX",
                    "createdAtMs": 1, "expiresAtMs": 2
                }] }))
            }),
        )
        .route(
            "/v1/admin/credentials",
            get(|| async {
                Json(json!({ "credentials": [{
                    "credentialId": "adm_1", "createdAtMs": 1
                }] }))
            }),
        )
        .route(
            "/v1/admin/credentials/:id",
            axum::routing::delete(|axum::extract::Path(_id): axum::extract::Path<String>| async {
                StatusCode::NO_CONTENT
            }),
        )
        .route(
            "/v1/admin/device-requests/:id/approve",
            post(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            "/v1/admin/device-requests/:id/deny",
            post(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            "/v1/admin/web-token/rotate",
            post(|| async { Json(json!({ "webAdminToken": "tok_rotated" })) }),
        )
        .route(
            "/v1/snapshot",
            get(|| async { Json(snapshot_value()) }),
        )
        .route("/v1/stats", get(|| async { Json(stats_value()) }))
        .route(
            "/v1/prompts",
            get(|| async {
                Json(json!({ "prompts": [{
                    "id": "hub", "name": "myrlet",
                    "byteLength": protocol::DEFAULT_HUB_PROMPT.len(),
                    "isDefault": true,
                    "createdAtMs": 1, "updatedAtMs": 2
                }] }))
            }),
        )
        .route(
            "/v1/prompts/:id",
            get(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                let text = if id == "hub" {
                    protocol::DEFAULT_HUB_PROMPT
                } else {
                    "Review safely."
                };
                let name = id
                    .split_once(':')
                    .map_or_else(|| "myrlet".to_owned(), |(_, value)| value.to_owned());
                let is_default = protocol::is_default_prompt(&id, text);
                Json(json!({
                    "id": id, "name": name, "text": text,
                    "isDefault": is_default,
                    "createdAtMs": 1, "updatedAtMs": 2
                }))
            })
            .put(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 Json(body): Json<Value>| async move {
                    let name = id
                        .split_once(':')
                        .map_or_else(|| "myrlet".to_owned(), |(_, value)| value.to_owned());
                    let is_default = body["text"]
                        .as_str()
                        .is_some_and(|text| protocol::is_default_prompt(&id, text));
                    Json(json!({
                        "id": id, "name": name, "text": body["text"],
                        "isDefault": is_default,
                        "createdAtMs": 1, "updatedAtMs": 2
                    }))
                },
            )
            .delete(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    Json(json!({ "id": id, "removed": true }))
                },
            ),
        )
        .route(
            "/v1/spaces",
            get(|| async {
                Json(json!({ "spaces": [space_value("general", "General")] }))
            })
            .post(|| async { Json(space_value("ops", "Operations")) }),
        )
        .route(
            "/v1/spaces/:id",
            get(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                Json(space_value(&id, "Operations"))
            })
            .patch(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                Json(space_value(&id, "Operations"))
            })
            .delete(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                Json(json!({ "id": id, "removed": true }))
            }),
        )
        .route(
            "/v1/tasks/:id/control",
            axum::routing::post(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 Json(body): Json<Value>| async move {
                    let request_id = body["requestId"].as_str().unwrap_or_default().to_owned();
                    let operation = body["operation"].as_str().unwrap_or_default().to_owned();
                    // One message value (or a close for a named request) exercises a
                    // non-accepted outcome.
                    let rejected = body["message"] == "REJECT"
                        || (operation == "close" && request_id == "req_reject");
                    let (outcome, reason) = if rejected {
                        ("rejected", Some("closing"))
                    } else if operation == "close" {
                        ("accepted", None)
                    } else {
                        ("accepted", Some("heldByWorker"))
                    };
                    Json(control_reply(&id, &request_id, &operation, outcome, reason))
                },
            ),
        )
        .route(
            "/v1/tasks",
            get(move || {
                let task_cursor = Arc::clone(&task_cursor);
                async move {
                    let mut list = task_list();
                    if let Some(cursor) = *task_cursor.lock().unwrap() {
                        list["eventCursor"] = json!(cursor);
                    }
                    Json(list)
                }
            })
            .post(move || {
                let submit_reply = Arc::clone(&submit_reply);
                async move {
                    match *submit_reply.lock().unwrap() {
                        SubmitReply::Ok => Json(json!({
                            "task": task("queued", Value::Null),
                            "eligible": true,
                        }))
                        .into_response(),
                        SubmitReply::ServerError => (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({
                                "error": "InternalError",
                                "message": "the request failed",
                            })),
                        )
                            .into_response(),
                        SubmitReply::InvalidJson => (
                            StatusCode::CREATED,
                            [(axum::http::header::CONTENT_TYPE, "application/json")],
                            "not-json",
                        )
                            .into_response(),
                    }
                }
            }),
        )
        .route(
            "/v1/tasks/drafts",
            post(|| async { Json(task("draft", Value::Null)) }),
        )
        .route(
            "/v1/tasks/:id/trigger",
            post(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    Json(json!({ "taskId": id, "status": "queued", "nextDraftId": null }))
                },
            ),
        )
        .route(
            "/v1/tasks/:id",
            get(move |axum::extract::Path(id): axum::extract::Path<String>| {
                let task_statuses = Arc::clone(&task_statuses);
                let missing_tasks = Arc::clone(&missing_tasks);
                let forbidden_tasks = Arc::clone(&forbidden_tasks);
                let task_read_delays = Arc::clone(&task_read_delays);
                let task_input = Arc::clone(&task_input);
                let artifact = Arc::clone(&task_read_artifact);
                async move {
                    let delay = task_read_delays.lock().unwrap().get(&id).copied();
                    if let Some(delay) = delay {
                        tokio::time::sleep(delay).await;
                    }
                    if id == "QD4DP96DK78W5V6Z" {
                        return Json(summary_only_read(&id)).into_response();
                    }
                    if forbidden_tasks.lock().unwrap().contains(&id) {
                        return (
                            StatusCode::FORBIDDEN,
                            Json(json!({
                                "error": "Forbidden",
                                "message": "the owner or admin tier is required for coordination",
                                "requiredTier": "owner",
                                "currentTier": "worker",
                            })),
                        )
                            .into_response();
                    }
                    if missing_tasks.lock().unwrap().contains(&id) {
                        return (
                            StatusCode::NOT_FOUND,
                            Json(json!({
                                "error": "NotFound",
                                "message": "no such Task",
                            })),
                        )
                            .into_response();
                    }
                    let status = task_statuses
                        .lock()
                        .unwrap()
                        .get(&id)
                        .cloned()
                        .unwrap_or_else(|| "dispatched".to_string());
                    let mut read = task_read(&status, claim());
                    read["task"]["id"] = json!(id);
                    read["task"]["rootTaskId"] = json!(id);
                    if let Some(input) = task_input.lock().unwrap().clone() {
                        read["task"]["task"]["input"] = input;
                    }
                    if let Some(artifact) = artifact.lock().unwrap().clone() {
                        read["task"]["deliverable"]["artifacts"] = json!([{
                            "id": artifact.id,
                            "name": artifact.name,
                            "mediaType": artifact.media_type,
                            "sizeBytes": artifact.size_bytes,
                            "sha256": artifact.sha256,
                        }]);
                    }
                    Json(read).into_response()
                }
            })
            .post(|| async { Json(task("queued", Value::Null)) }),
        )
        .route(
            "/v1/tasks/:id/deliverable/artifacts/:artifact_id",
            get(
                move |axum::extract::Path((_id, artifact_id)): axum::extract::Path<(
                    String,
                    String,
                )>| {
                    let artifact = Arc::clone(&download_artifact);
                    async move {
                        let Some(artifact) = artifact.lock().unwrap().clone() else {
                            return StatusCode::NOT_FOUND.into_response();
                        };
                        if artifact.id != artifact_id {
                            return StatusCode::NOT_FOUND.into_response();
                        }
                        let body = if artifact.interrupted {
                            let chunk = artifact.bytes.clone();
                            let stream = futures::stream::once(async move {
                                Ok::<Vec<u8>, std::io::Error>(chunk)
                            })
                            .chain(futures::stream::once(async move {
                                Err::<Vec<u8>, std::io::Error>(std::io::Error::new(
                                    std::io::ErrorKind::UnexpectedEof,
                                    "simulated interruption",
                                ))
                            }));
                            Body::from_stream(stream)
                        } else {
                            Body::from(artifact.bytes)
                        };
                        let mut response = Response::new(body);
                        let headers = response.headers_mut();
                        headers.insert(
                            axum::http::header::CONTENT_TYPE,
                            axum::http::HeaderValue::from_static("application/octet-stream"),
                        );
                        headers.insert(
                            axum::http::header::CONTENT_DISPOSITION,
                            axum::http::HeaderValue::from_str(&format!(
                                "attachment; filename=\"{}\"",
                                artifact.name
                            ))
                            .unwrap(),
                        );
                        headers.insert(
                            axum::http::header::ETAG,
                            axum::http::HeaderValue::from_str(&format!(
                                "\"{}\"",
                                artifact.sha256
                            ))
                            .unwrap(),
                        );
                        response
                    }
                },
            ),
        )
        .route(
            "/v1/tasks/:id/eligibility",
            get(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    Json(json!({
                        "taskId": id,
                        "claimable": false,
                        "blockedBy": [{ "taskId": "6KGP7KHKSXMDPYD8", "status": "queued" }],
                    }))
                },
            ),
        )
        .route(
            "/v1/tasks/:id/activity",
            get(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>| async move {
                    Json(json!({
                        "taskId": id,
                        "items": [
                            { "seq": 0, "kind": "message",
                              "data": { "role": "assistant", "status": "completed", "text": "do the thing" } },
                            { "seq": 1, "kind": "toolCall",
                              "data": { "status": "completed", "name": "Read" } },
                            { "seq": 2, "kind": "command",
                              "data": { "status": "completed", "command": "cargo test", "exitCode": 1, "isError": true } },
                            { "seq": 3, "kind": "error", "data": { "text": "the model call failed" } },
                            { "seq": 4, "kind": "notification", "data": { "text": "background task completed" } }
                        ],
                        "nextSeq": query.get("after").map(|_| 2),
                        "truncated": query.contains_key("after"),
                    }))
                },
            ),
        )
        .route(
            "/v1/tasks/:id/owner",
            post(|| async { Json(task("queued", Value::Null)) }),
        )
        .route(
            "/v1/tasks/:id/cancel",
            post(move || {
                let cancel_reply = Arc::clone(&cancel_reply);
                async move {
                    match *cancel_reply.lock().unwrap() {
                        CancelReply::Ok => Json(task("cancelled", Value::Null)).into_response(),
                        CancelReply::Forbidden => (
                            StatusCode::FORBIDDEN,
                            Json(json!({
                                "error": "Forbidden",
                                "message": "the owner or admin tier is required for coordination",
                                "requiredTier": "owner",
                                "currentTier": "worker",
                            })),
                        )
                            .into_response(),
                        CancelReply::InvalidInput => (
                            StatusCode::BAD_REQUEST,
                            Json(json!({
                                "error": "InvalidInput",
                                "message": "the reason is too long",
                                "hint": "keep it under 2000 characters",
                                "field": "reason",
                                "param": "reason",
                            })),
                        )
                            .into_response(),
                    }
                }
            }),
        )
        .route(
            "/v1/tasks/:id/finish",
            post(|| async { Json(task("finished", Value::Null)) }),
        )
        .route(
            "/v1/task-bundles/import",
            post(|| async {
                Json(json!({
                    "clientRefToTaskId": { "a": "R1DX502S605EFK24" },
                    "tasks": [task("queued", Value::Null)],
                    "eligibleTaskIds": ["R1DX502S605EFK24"],
                }))
            }),
        )
        .route(
            "/v1/workers",
            get(|| async { Json(json!({ "workers": [worker_value()] })) }),
        )
        .route(
            "/v1/workers/:id",
            get(|| async { Json(worker_detail_value()) }).patch(
                |Json(body): Json<Value>| async move {
                    // The Hub stores the present fields and answers with all stored values.
                    let permission_tier = match body.get("permissionTier") {
                        Some(Value::String(tier)) => Value::String(tier.clone()),
                        _ => json!("worker"),
                    };
                    let roles = match body.get("roles") {
                        Some(Value::Array(roles)) => Value::Array(roles.clone()),
                        _ => json!([]),
                    };
                    Json(json!({
                        "workerId": "0000000000000000",
                        "permissionTier": permission_tier,
                        "name": body.get("name").cloned().unwrap_or(Value::Null),
                        "roles": roles,
                    }))
                },
            ),
        )
        .route(
            "/v1/enrollment-codes",
            post(|Json(body): Json<Value>| async move {
                Json(json!({
                    "enrollmentCode": "enroll_1",
                    "expiresAtMs": 300,
                    "suggestedWorkerId": body.get("suggestedWorkerId").cloned().unwrap_or(Value::Null),
                }))
            }),
        )
        .route(
            "/v1/workers/:id/approve",
            post(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            "/v1/workers/:id/rotate",
            post(|| async {
                Json(json!({
                    "workerId": "0000000000000000",
                    "credential": "rotated-credential",
                }))
            }),
        )
        .route(
            "/v1/workers/:id/revoke",
            post(|| async { StatusCode::NO_CONTENT }),
        )
        .route(
            "/v1/capabilities",
            get(|| async {
                Json(json!({
                    "capabilities": [
                        { "name": "docker", "description": "run containers", "createdAtMs": 1 }
                    ]
                }))
            })
            .post(|Json(body): Json<Value>| async move {
                Json(json!({ "capability": {
                    "name": body["name"].clone(),
                    "description": body["description"].clone(),
                    "createdAtMs": 2
                }}))
            }),
        )
        .route(
            "/v1/capabilities/:name",
            delete(
                |axum::extract::Path(name): axum::extract::Path<String>| async move {
                    Json(json!({ "name": name, "removed": true }))
                },
            ),
        )
        .route(
            "/v1/settings/security-trust",
            get(|| async { Json(json!({ "requireWorkerApproval": true })) }).patch(
                |Json(body): Json<Value>| async move {
                    Json(json!({
                        "requireWorkerApproval": body
                            .get("requireWorkerApproval")
                            .and_then(Value::as_bool)
                            .unwrap_or(true),
                    }))
                },
            ),
        )
        .route(
            "/v1/events",
            get(
                move |headers: axum::http::HeaderMap| {
                    let hub = event_hub.clone();
                    async move { events_route(hub, headers).await }
                },
            ),
        )
        .layer(axum::middleware::from_fn_with_state(hub, capture))
}

pub(crate) async fn start(hub: Hub) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    format!("http://{address}")
}

pub(crate) async fn run(
    args: &[&str],
    url: Option<&str>,
    token: Option<&str>,
) -> (ExitCode, String, String) {
    let mut env = HashMap::new();
    env.extend(url.map(|u| ("MYRLET_HUB_URL".to_string(), u.to_string())));
    env.extend(token.map(|t| ("MYRLET_ADMIN_TOKEN".to_string(), t.to_string())));
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = myrlet::run_with_io(&args, |k| env.get(k).cloned(), &mut stdout, &mut stderr).await;
    (
        code,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

pub(crate) async fn ok(args: &[&str], url: &str) -> (String, String) {
    let (code, out, err) = run(args, Some(url), Some("admin-token")).await;
    assert_eq!(code, ExitCode::SUCCESS, "stderr: {err}");
    (out, err)
}

pub(crate) async fn ok_err(args: &[&str], url: &str) -> (ExitCode, String, String) {
    run(args, Some(url), Some("admin-token")).await
}
