//! End-to-end CLI behavior against an in-process axum Hub stub.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use myrlet_protocol::inventory::ExecutorKind;
use myrlet_protocol::TaskDefinition;
use myrlet_worker::{build_startup_prompt, SubmitRequest};
use serde_json::{json, Value};

/// How the stub answers `GET /v1/events`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum EventsMode {
    /// Replay two events and close, as a plain Hub would.
    #[default]
    Replay,
    /// Replay from `Last-Event-ID`, delivering one further event on each reconnect.
    Resume,
    /// Reject the first request with `410 CursorExpired`, then deliver one event.
    ExpireFirst,
}

/// How the stub answers `POST /v1/tasks`.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SubmitReply {
    /// A normal created Task.
    #[default]
    Ok,
    /// An ambiguous server failure: the request may already have committed.
    ServerError,
    /// A success status whose response body cannot be decoded.
    InvalidJson,
}

#[derive(Clone, Default)]
struct Hub {
    log: Arc<Mutex<Vec<Recorded>>>,
    /// Structured `input` the stub reports on every full Task read.
    task_input: Arc<Mutex<Option<Value>>>,
    events_mode: Arc<Mutex<EventsMode>>,
    events_requests: Arc<Mutex<usize>>,
    submit_reply: Arc<Mutex<SubmitReply>>,
}

impl Hub {
    fn with_task_input(input: Value) -> Self {
        Self {
            task_input: Arc::new(Mutex::new(Some(input))),
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
struct Recorded {
    method: String,
    path: String,
    key: Option<String>,
    authorization: Option<String>,
    body: Value,
    last_event_id: Option<String>,
}

impl Hub {
    fn push(&self, request: Recorded) {
        self.log.lock().unwrap().push(request);
    }
    fn all(&self) -> Vec<Recorded> {
        self.log.lock().unwrap().clone()
    }
}
async fn capture(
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

fn router(hub: Hub) -> Router {
    let task_input = Arc::clone(&hub.task_input);
    let submit_reply = Arc::clone(&hub.submit_reply);
    let events_hub = hub.clone();
    Router::new()
        .route("/v1/snapshot", get(|| async { Json(snapshot_value()) }))
        .route("/v1/stats", get(|| async { Json(stats_value()) }))
        .route(
            "/v1/workspaces",
            get(|| async {
                Json(json!({ "workspaces": [workspace_value("general", "General", Value::Null)] }))
            })
            .post(|| async { Json(workspace_value("ops", "Operations", json!("context"))) }),
        )
        .route(
            "/v1/workspaces/:id",
            get(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                Json(workspace_value(&id, "Operations", Value::Null))
            })
            .patch(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                Json(workspace_value(&id, "Operations", Value::Null))
            })
            .delete(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                Json(json!({ "id": id, "removed": true }))
            }),
        )
        .route(
            "/v1/tasks",
            get(|| async { Json(task_list()) }).post(move || {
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
            "/v1/tasks/:id",
            get(move |axum::extract::Path(id): axum::extract::Path<String>| {
                let task_input = Arc::clone(&task_input);
                async move {
                    if id == "task_related" {
                        Json(summary_only_read(&id))
                    } else {
                        let mut read = task_read("dispatched", claim());
                        if let Some(input) = task_input.lock().unwrap().clone() {
                            read["task"]["task"]["input"] = input;
                        }
                        Json(read)
                    }
                }
            })
            .post(|| async { Json(task("queued", Value::Null)) }),
        )
        .route(
            "/v1/tasks/:id/eligibility",
            get(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    Json(json!({
                        "taskId": id,
                        "claimable": false,
                        "blockedBy": [{ "taskId": "task_blocker", "status": "queued" }],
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
                            { "seq": 0, "kind": "prompt", "text": "do the thing" },
                            { "seq": 1, "kind": "toolCall", "name": "Read", "status": "completed" },
                            { "seq": 2, "kind": "toolCall", "name": "Bash", "status": "completed", "isError": true }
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
            post(|| async { Json(task("cancelled", Value::Null)) }),
        )
        .route(
            "/v1/tasks/:id/finish",
            post(|| async { Json(task("finished", Value::Null)) }),
        )
        .route(
            "/v1/task-bundles/import",
            post(|| async {
                Json(json!({
                    "clientRefToTaskId": { "a": "task_01" },
                    "tasks": [task("queued", Value::Null)],
                    "eligibleTaskIds": ["task_01"],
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
                        "workerId": "wkr_000000000000",
                        "permissionTier": permission_tier,
                        "name": body.get("name").cloned().unwrap_or(Value::Null),
                        "roles": roles,
                    }))
                },
            ),
        )
        .route(
            "/v1/workers/:id/approve",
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
                    let hub = events_hub.clone();
                    async move { events_route(hub, headers).await }
                },
            ),
        )
        .layer(axum::middleware::from_fn_with_state(hub, capture))
}

async fn start(hub: Hub) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(hub)).await.unwrap() });
    format!("http://{address}")
}

async fn run(args: &[&str], url: Option<&str>, token: Option<&str>) -> (ExitCode, String, String) {
    let mut env = HashMap::new();
    env.extend(url.map(|u| ("MYRLET_HUB_URL".to_string(), u.to_string())));
    env.extend(token.map(|t| ("MYRLET_ADMIN_TOKEN".to_string(), t.to_string())));
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code =
        myrlet_cli::run_with_io(&args, |k| env.get(k).cloned(), &mut stdout, &mut stderr).await;
    (
        code,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

async fn ok(args: &[&str], url: &str) -> (String, String) {
    let (code, out, err) = run(args, Some(url), Some("admin-token")).await;
    assert_eq!(code, ExitCode::SUCCESS, "stderr: {err}");
    (out, err)
}

fn temp_json(name: &str, contents: &str) -> String {
    let path = std::env::temp_dir().join(format!("myrlet-cli-{name}-{}.json", std::process::id()));
    std::fs::write(&path, contents).unwrap();
    path.to_string_lossy().into_owned()
}

fn claim() -> Value {
    json!({
        "claimedWorkerId": "wkr_000000000000",
        "slotId": "slot-1",
        "executorKind": "claude",
        "claimedAtMs": 30,
        "cancelState": null,
        "cancelReason": null,
    })
}

fn workspace_value(id: &str, name: &str, prompt: Value) -> Value {
    json!({
        "id": id,
        "name": name,
        "prompt": prompt,
        "createdAtMs": 1,
        "updatedAtMs": 2,
    })
}

fn task(status: &str, claim: Value) -> Value {
    let mut record = json!({
        "id":"task_01","rootTaskId":"task_01","depth":1,"status":status,
        "ownerWorkerId":"wkr_000000000000",
        "createdAtMs":10,"updatedAtMs":20,"finishedAtMs":null,
        "task":{
            "title":"Verify the build","prompt":"Run the test suite.",
            "routing": routing_value(),
        },
        "blockedBy":[],
        "resultMarkdown":"# Findings\n\n- one","resultRecordedAtMs":45,
        "resultSha256":"abc123",
        "harnessSummary":"wrapped up",
        "progress":[
            {"index":1,"title":"Build Worker","status":"done","startedAtMs":1000,"endedAtMs":4000},
            {"index":2,"title":"Run tests","status":"running","detail":"Checking reconnect",
             "startedAtMs":4000,"estimatedEndAtMs":12000},
            {"index":3,"title":"Review results","status":"pending"}
        ],
        "activityCount":3,
        "run":{
            "executorKind":"claude","model":"claude-sonnet","sessionId":"sess_1",
            "startedAtMs":100,"endedAtMs":200,
            "usage":{"inputTokens":1200,"outputTokens":340,"cacheReadTokens":0,
                     "cacheWriteTokens":null,"reasoningTokens":null}
        },
        "subtree":{"total":1,"held":1,"queued":0,"dispatched":0,"finished":0,"cancelled":0}
    });
    if let Value::Object(object) = &mut record {
        match claim {
            Value::Object(fields) => object.extend(fields),
            _ => {
                for field in [
                    "claimedWorkerId",
                    "slotId",
                    "executorKind",
                    "claimedAtMs",
                    "cancelState",
                    "cancelReason",
                ] {
                    object.insert(field.into(), Value::Null);
                }
            }
        }
    }
    record
}

/// The stored routing a Task read returns; a routing edit merges onto this in the CLI.
fn routing_value() -> Value {
    json!({
        "requiredCapabilities": ["docker"],
        "preferredWorkerId": "wkr_00000000000A",
        "preferredRole": "builder",
        "preferredExecutorKind": "claude",
    })
}

fn task_read(status: &str, claim: Value) -> Value {
    json!({ "task": task(status, claim), "summary": null, "related": [] })
}

fn stats_value() -> Value {
    json!({
        "generatedAtMs":100,
        "workers":{"online":1,"offline":0,"pendingApproval":0},
        "tasks":{"held":0,"queued":1,"dispatched":0,"finished":0,"cancelled":0},
        "totals":{"tasks":1},
        "queued":{"count":1,"oldestQueuedForMs":100,"dependencyReady":1}
    })
}

fn task_list() -> Value {
    json!({
        "tasks":[{
            "id":"task_01","parentTaskId":null,"rootTaskId":"task_01","depth":1,
            "sourceTaskId":null,"dependencies":[],"blockedBy":[],"workspaceId":"general",
            "title":"Verify the build","status":"held","createdAtMs":10,
            "updatedAtMs":20,"finishedAtMs":null,
            "claimedWorkerId":null,"slotId":null,"executorKind":null,
            "progressSummary":{"resolvedSteps":1,"totalSteps":3,"percentage":33,
                               "estimatedRemainingMs":15000},"activityCount":2,
            "subtree":{"total":1,"held":1,"queued":0,"dispatched":0,"finished":0,"cancelled":0}
        }],
        "totalTasks":1,"truncated":false,"nextCursor":null,"eventCursor":41
    })
}

fn snapshot_value() -> Value {
    json!({
        "schemaVersion":"myrlet.snapshot/v1","generatedAtMs":100,"eventCursor":41,
        "tasksTruncated":false,"totalTasks":1,"workers":[],
        "tasks":[]
    })
}

fn worker_value() -> Value {
    json!({
        "workerId":"wkr_000000000000","online":true,"revoked":false,"approval":"approved",
        "permissionTier":"worker","lastSeenAtMs":null,"activeTasks":0,
        "inventory":{"slots":4,"capabilities":["docker"],"executorKinds":["claude"]},
        "unknownCapabilities":["gone"],
        "name":"builder","roles":["gpu"]
    })
}

fn worker_detail_value() -> Value {
    json!({
        "worker": worker_value(),
        "permissionTier": "worker",
        "createdAtMs": 5,
        "rotatedAtMs": 6,
        "claimableTaskIds": ["task_02"],
    })
}

async fn events_route(hub: Hub, headers: axum::http::HeaderMap) -> Response {
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let mode = *hub.events_mode.lock().unwrap();
    let request = {
        let mut count = hub.events_requests.lock().unwrap();
        *count += 1;
        *count
    };
    match mode {
        EventsMode::Replay => events_body(&[42, 43]),
        EventsMode::Resume => {
            if last_event_id == Some(43) {
                events_body(&[44])
            } else {
                events_body(&[42, 43])
            }
        }
        EventsMode::ExpireFirst => {
            if request == 1 {
                Response::builder()
                    .status(StatusCode::GONE)
                    .body(Body::empty())
                    .unwrap()
            } else {
                events_body(&[45])
            }
        }
    }
}

fn events_body(seqs: &[u64]) -> Response {
    let mut body = String::new();
    for seq in seqs {
        let event = json!({
            "seq": seq,
            "kind": "task.created",
            "createdAtMs": seq,
            "payload": {},
        });
        body.push_str(&format!("data: {event}\n\n"));
    }
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from(body.into_bytes()))
        .unwrap()
}

#[tokio::test]
async fn json_flag_anywhere_and_usage_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (before, _) = ok(&["--json", "tasks", "list"], &url).await;
    let before: Value = serde_json::from_str(&before).unwrap();
    assert_eq!(before["totalTasks"], 1);
    assert_eq!(before["eventCursor"], 41);
    let (after, _) = ok(&["tasks", "list", "--json"], &url).await;
    let after: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(after["tasks"][0]["id"], "task_01");
    let (code, out, _) = run(&["tasks", "list"], Some(url.as_str()), None).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(out.is_empty());
    let (code, _, err) = run(&["bogus"], Some(url.as_str()), Some("admin-token")).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("unknown command"), "{err}");
    // Execution-local commands do not need the Admin token, only `MYRLET_HOME`.
    let (code, _, err) = run(&["done", "task_01"], Some(url.as_str()), None).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("MYRLET_HOME"), "{err}");
}

/// Global flags are recognized only where a flag name is expected, so a flag value that
/// looks global stays a value and never changes the command that runs.
#[tokio::test]
async fn global_flags_parse_only_in_flag_position() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // `--reason` owns the next token, even when it looks like the global help flag.
    let (out, _) = ok(&["tasks", "cancel", "task_01", "--reason", "--help"], &url).await;
    assert!(out.starts_with("Task: task_01"), "{out}");
    assert!(!out.contains("USAGE:"), "{out}");
    let requests = hub.all();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/tasks/task_01/cancel");
    assert_eq!(requests[0].body["reason"], "--help");

    // The same holds for a value that looks like `--json`: the output stays human-readable.
    let (out, _) = ok(&["tasks", "cancel", "task_01", "--reason", "--json"], &url).await;
    assert!(out.starts_with("Task: task_01"), "{out}");
    assert!(serde_json::from_str::<Value>(&out).is_err(), "{out}");
    let requests = hub.all();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].body["reason"], "--json");

    // In flag position the globals still work before the group and before the subcommand.
    for args in [
        vec!["tasks", "--json", "list"],
        vec!["tasks", "list", "--json"],
    ] {
        let (out, _) = ok(&args, &url).await;
        let list: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(list["tasks"][0]["id"], "task_01", "{args:?}");
    }
    assert_eq!(hub.all().len(), 4, "global flags never reach the Hub");

    // Help in flag position still prints the reference, even without a command's arguments.
    for args in [
        vec!["--help"],
        vec!["-h"],
        vec!["tasks", "--help"],
        vec!["tasks", "show", "--help"],
        vec!["tasks", "show", "task_01", "--help"],
    ] {
        let (out, _) = ok(&args, &url).await;
        assert!(out.contains("USAGE:"), "{args:?}: {out}");
    }
    assert_eq!(hub.all().len(), 4, "help never reaches the Hub");

    // An unknown flag name is still a usage error, never a value.
    let (code, _, err) = ok_err(&["tasks", "list", "--nope"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--nope requires a value"), "{err}");
    let (code, _, err) = ok_err(&["tasks", "list", "--nope", "value"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("unexpected argument \"--nope\""), "{err}");
    assert_eq!(hub.all().len(), 4, "unknown flags never reach the Hub");
}

#[tokio::test]
async fn submit_show_and_update() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(
        &[
            "tasks",
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--idempotency-key",
            "k1",
            "--preferred-executor-kind",
            "codex",
        ],
        &url,
    )
    .await;
    assert!(human.contains("Status: queued"), "{human}");
    let create = hub.all().pop().unwrap();
    assert_eq!(create.method, "POST");
    assert_eq!(create.path, "/v1/tasks");
    assert_eq!(create.key.as_deref(), Some("k1"));
    assert_eq!(create.body["title"], "T");
    assert_eq!(create.body["routing"]["preferredExecutorKind"], "codex");

    // The removed `--preferred-executor-id` flag is refused, and an unknown kind is a usage error.
    let (code, _, err) = ok_err(
        &[
            "tasks",
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--preferred-executor-id",
            "exec_1",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    let (code, _, err) = ok_err(
        &[
            "tasks",
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--preferred-executor-kind",
            "bogus",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--preferred-executor-kind"), "{err}");

    let (human, _) = ok(&["tasks", "show", "task_01"], &url).await;
    assert!(human.contains("Root: task_01"), "{human}");
    assert!(human.contains("Owner: wkr_000000000000"), "{human}");
    assert!(human.contains("  Worker: wkr_000000000000"), "{human}");
    assert!(human.contains("  Slot: slot-1"), "{human}");
    assert!(human.contains("  ExecutorKind: claude"), "{human}");
    assert!(human.contains("Result:"), "{human}");
    assert!(human.contains("  # Findings"), "{human}");
    assert!(human.contains("HarnessSummary: wrapped up"), "{human}");
    assert!(human.contains("Progress:"), "{human}");
    // Steps keep their own status, index order, and reported times.
    assert!(human.contains("  1 Build Worker [done]"), "{human}");
    assert!(human.contains("  2 Run tests [running]"), "{human}");
    assert!(human.contains("  3 Review results [pending]"), "{human}");
    assert!(human.contains("detail: Checking reconnect"), "{human}");
    assert!(
        human.contains("StartedAtMs: 4000  EndedAtMs: none  EstimatedEndAtMs: 12000"),
        "{human}"
    );
    assert!(human.contains("ActivityCount: 3"), "{human}");
    assert!(human.contains("Run:"), "{human}");
    assert!(human.contains("  Model: claude-sonnet"), "{human}");
    assert!(human.contains("  Usage: input=1200 output=340"), "{human}");
    let (json_out, _) = ok(&["--json", "tasks", "show", "task_01"], &url).await;
    let show: Value = serde_json::from_str(&json_out).unwrap();
    assert_eq!(show["task"]["claimedWorkerId"], "wkr_000000000000");
    assert_eq!(show["task"]["slotId"], "slot-1");
    assert_eq!(show["task"]["executorKind"], "claude");
    assert_eq!(show["task"]["harnessSummary"], "wrapped up");
    assert_eq!(show["task"]["progress"][1]["status"], "running");
    assert_eq!(show["task"]["progress"][1]["estimatedEndAtMs"], 12000);
    assert_eq!(show["task"]["activityCount"], 3);
    assert_eq!(show["task"]["run"]["executorKind"], "claude");
    assert_eq!(show["task"]["resultSha256"], "abc123");

    let _ = ok(
        &[
            "tasks",
            "update",
            "task_01",
            "--depends-on",
            "task_a",
            "--idempotency-key",
            "u1",
        ],
        &url,
    )
    .await;
    let update = hub.all().pop().unwrap();
    assert_eq!(update.method, "POST");
    assert_eq!(update.path, "/v1/tasks/task_01");
    assert_eq!(update.body["dependencies"], json!(["task_a"]));
    assert!(update.body.get("expectedTaskVersion").is_none());

    // Every `--expected-version` flag is gone.
    let (code, _, err) = ok_err(
        &["tasks", "update", "task_01", "--expected-version", "3"],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--expected-version"), "{err}");

    let file = temp_json("submit-file", r#"{"title":"From file","prompt":"Do it"}"#);
    let _ = ok(
        &[
            "tasks",
            "submit",
            "--file",
            file.as_str(),
            "--idempotency-key",
            "s1",
        ],
        &url,
    )
    .await;
    let from_file = hub.all().pop().unwrap();
    assert_eq!(from_file.body["title"], "From file");
}

#[tokio::test]
async fn ambiguous_submit_errors_preserve_the_generated_idempotency_key() {
    let hub = Hub::default();
    *hub.submit_reply.lock().unwrap() = SubmitReply::ServerError;
    let url = start(hub.clone()).await;
    let (code, _, err) = run(
        &["tasks", "submit", "--title", "T", "--prompt", "P"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let key = hub
        .all()
        .pop()
        .expect("the submit request was sent")
        .key
        .expect("submit always sends an idempotency key");
    assert!(
        err.contains(&format!("retry with --idempotency-key {key}")),
        "an ambiguous submit must report the exact key it used: {err}"
    );
}

#[tokio::test]
async fn undecodable_successful_submit_reports_the_exact_idempotency_key() {
    let hub = Hub::default();
    *hub.submit_reply.lock().unwrap() = SubmitReply::InvalidJson;
    let url = start(hub).await;
    let (code, _, err) = run(
        &[
            "tasks",
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--idempotency-key",
            "fixed-key-1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("could not decode a Hub response"), "{err}");
    assert!(
        err.contains("retry with --idempotency-key fixed-key-1"),
        "a success whose body cannot be decoded must keep the key: {err}"
    );
}

/// Run one `tasks update` against the stub and return the recorded update request body.
///
/// A routing edit reads the Task first, so the body is the last of the recorded calls.
async fn update_body(hub: &Hub, url: &str, args: &[&str]) -> Value {
    let mut full = vec!["tasks", "update", "task_01"];
    full.extend_from_slice(args);
    let _ = ok(&full, url).await;
    hub.all().pop().unwrap().body
}

#[tokio::test]
async fn update_sets_each_routing_field_and_preserves_the_others() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // Replacing requiredCapabilities keeps every other stored routing field.
    let body = update_body(
        &hub,
        &url,
        &["--capability", "gpu", "--capability", "docker"],
    )
    .await;
    assert_eq!(
        body["routing"]["requiredCapabilities"],
        json!(["gpu", "docker"])
    );
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000A");
    assert_eq!(body["routing"]["preferredRole"], "builder");
    assert_eq!(body["routing"]["preferredExecutorKind"], "claude");
    assert!(body.get("title").is_none(), "unrelated fields stay omitted");

    // Each soft preference can be set on its own without touching the rest.
    let body = update_body(&hub, &url, &["--preferred-worker-id", "wkr_00000000000B"]).await;
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000B");
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["docker"]));
    assert_eq!(body["routing"]["preferredRole"], "builder");
    assert_eq!(body["routing"]["preferredExecutorKind"], "claude");

    let body = update_body(&hub, &url, &["--preferred-role", "gpu"]).await;
    assert_eq!(body["routing"]["preferredRole"], "gpu");
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000A");

    let body = update_body(&hub, &url, &["--preferred-executor-kind", "codex"]).await;
    assert_eq!(body["routing"]["preferredExecutorKind"], "codex");
    assert_eq!(body["routing"]["preferredRole"], "builder");

    // Several routing fields in one update land together.
    let body = update_body(
        &hub,
        &url,
        &[
            "--capability",
            "gpu",
            "--preferred-worker-id",
            "wkr_00000000000C",
            "--preferred-role",
            "reviewer",
            "--preferred-executor-kind",
            "pi",
        ],
    )
    .await;
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["gpu"]));
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000C");
    assert_eq!(body["routing"]["preferredRole"], "reviewer");
    assert_eq!(body["routing"]["preferredExecutorKind"], "pi");
}

#[tokio::test]
async fn update_clears_each_optional_routing_field() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // An explicit clear sends `null` for only that preference.
    let body = update_body(&hub, &url, &["--clear-preferred-worker"]).await;
    assert!(body["routing"]["preferredWorkerId"].is_null());
    assert_eq!(body["routing"]["preferredRole"], "builder");
    assert_eq!(body["routing"]["preferredExecutorKind"], "claude");
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["docker"]));

    let body = update_body(&hub, &url, &["--clear-preferred-role"]).await;
    assert!(body["routing"]["preferredRole"].is_null());
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000A");

    let body = update_body(&hub, &url, &["--clear-preferred-executor-kind"]).await;
    assert!(body["routing"]["preferredExecutorKind"].is_null());
    assert_eq!(body["routing"]["preferredRole"], "builder");

    // Clearing requiredCapabilities sends an empty list, not `null`.
    let body = update_body(&hub, &url, &["--clear-capabilities"]).await;
    assert_eq!(body["routing"]["requiredCapabilities"], json!([]));
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000A");
}

#[tokio::test]
async fn update_routing_preserves_content_edits_and_the_file_source() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // A routing flag alongside a content edit sends both.
    let body = update_body(
        &hub,
        &url,
        &["--title", "Renamed", "--preferred-role", "gpu"],
    )
    .await;
    assert_eq!(body["title"], "Renamed");
    assert_eq!(body["routing"]["preferredRole"], "gpu");
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000A");

    // `--file` supplies the base routing; a routing flag overrides one field of it.
    let file = temp_json(
        "update-routing",
        r#"{"routing":{"requiredCapabilities":["shell"],"preferredRole":"from-file"}}"#,
    );
    let body = update_body(
        &hub,
        &url,
        &[
            "--file",
            file.as_str(),
            "--preferred-worker-id",
            "wkr_00000000000D",
        ],
    )
    .await;
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["shell"]));
    assert_eq!(body["routing"]["preferredRole"], "from-file");
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000D");

    // With no routing flag, a content-only edit never reads or rewrites routing.
    let _ = ok(&["tasks", "update", "task_01", "--title", "Only"], &url).await;
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "POST");
    assert!(request.body.get("routing").is_none(), "{}", request.body);
}

#[tokio::test]
async fn update_rejects_invalid_routing_flags_and_conflicts() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    for (args, needle) in [
        (
            vec![
                "tasks",
                "update",
                "task_01",
                "--preferred-executor-kind",
                "bogus",
            ],
            "--preferred-executor-kind",
        ),
        (
            vec![
                "tasks",
                "update",
                "task_01",
                "--preferred-worker-id",
                "not-a-worker",
            ],
            "--preferred-worker-id",
        ),
        (
            vec!["tasks", "update", "task_01", "--capability", "Bad_Name"],
            "--capability",
        ),
        (
            vec!["tasks", "update", "task_01", "--preferred-role", ""],
            "--preferred-role",
        ),
        (
            vec![
                "tasks",
                "update",
                "task_01",
                "--preferred-role",
                "gpu",
                "--clear-preferred-role",
            ],
            "cannot be combined",
        ),
        (
            vec![
                "tasks",
                "update",
                "task_01",
                "--capability",
                "gpu",
                "--clear-capabilities",
            ],
            "cannot be combined",
        ),
        (
            vec![
                "tasks",
                "update",
                "task_01",
                "--preferred-worker-id",
                "wkr_00000000000A",
                "--clear-preferred-worker",
            ],
            "cannot be combined",
        ),
        (vec!["tasks", "update", "task_01"], "at least one"),
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains(needle), "{args:?}: {err}");
    }
    assert!(
        hub.all().is_empty(),
        "invalid routing flags never reach the Hub"
    );
}

#[tokio::test]
async fn cancel_finish_and_take_write_without_a_version_fetch() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let _ = ok(
        &["tasks", "cancel", "task_01", "--reason", "no longer needed"],
        &url,
    )
    .await;
    let requests = hub.all();
    assert_eq!(requests.len(), 1, "cancel no longer pre-reads the Task");
    assert_eq!(requests[0].path, "/v1/tasks/task_01/cancel");
    assert!(requests[0].body.get("expectedTaskVersion").is_none());
    assert_eq!(requests[0].body["reason"], "no longer needed");
    assert!(
        requests[0]
            .key
            .as_deref()
            .is_some_and(|key| key.starts_with("myrlet-")),
        "a generated key is sent"
    );

    let _ = ok(
        &["tasks", "finish", "task_01", "--idempotency-key", "f1"],
        &url,
    )
    .await;
    let requests = hub.all();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].path, "/v1/tasks/task_01/finish");
    assert_eq!(requests[1].body, json!({}));
    assert_eq!(requests[1].key.as_deref(), Some("f1"));

    let (human, _) = ok(
        &["tasks", "take", "task_01", "--idempotency-key", "t1"],
        &url,
    )
    .await;
    assert!(human.contains("Owner: wkr_000000000000"), "{human}");
    let requests = hub.all();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].method, "POST");
    assert_eq!(requests[2].path, "/v1/tasks/task_01/owner");
    assert_eq!(requests[2].key.as_deref(), Some("t1"));
}

#[tokio::test]
async fn activity_reads_the_task_scoped_timeline() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["tasks", "activity", "task_01"], &url).await;
    assert!(human.contains("Task: task_01"), "{human}");
    assert!(human.contains("[0] prompt do the thing"), "{human}");
    assert!(human.contains("[1] toolCall Read"), "{human}");
    assert!(
        human.contains("[1] toolCall Read status=completed error=unknown"),
        "a missing isError must not render as false: {human}"
    );
    assert!(
        human.contains("[2] toolCall Bash status=completed error=true"),
        "a reported error must stay true: {human}"
    );
    assert_eq!(hub.all().pop().unwrap().path, "/v1/tasks/task_01/activity");

    let (paged, _) = ok(
        &[
            "--json", "tasks", "activity", "task_01", "--after", "4", "--limit", "10",
        ],
        &url,
    )
    .await;
    let paged: Value = serde_json::from_str(&paged).unwrap();
    assert_eq!(paged["nextSeq"], 2);
    assert_eq!(paged["items"][0]["kind"], "prompt");
}

#[tokio::test]
async fn retry_resubmits_the_source_definition_as_a_new_linked_task() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(
        &["tasks", "retry", "task_01", "--idempotency-key", "retry-1"],
        &url,
    )
    .await;
    assert!(human.contains("Status: queued"), "{human}");

    let requests = hub.all();
    assert_eq!(requests.len(), 2, "one read, one submit");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1/tasks/task_01");
    let submit = &requests[1];
    assert_eq!(submit.method, "POST");
    assert_eq!(submit.path, "/v1/tasks", "a retry uses the submit route");
    assert_eq!(submit.key.as_deref(), Some("retry-1"));
    assert_eq!(submit.body["title"], "Verify the build");
    assert_eq!(submit.body["prompt"], "Run the test suite.");
    assert_eq!(submit.body["sourceTaskId"], "task_01");
    assert!(submit.body["clientRef"].is_null());
    assert!(
        !requests
            .iter()
            .any(|request| request.path.ends_with("/cancel") || request.path.ends_with("/finish")),
        "a retry never cancels or replaces the source"
    );

    // A related-Task summary carries no definition, so the retry refuses locally.
    let (code, _, err) = ok_err(&["tasks", "retry", "task_related"], &url).await;
    assert_eq!(code, ExitCode::from(1u8));
    assert!(err.contains("not readable in full"), "{err}");
}

async fn ok_err(args: &[&str], url: &str) -> (ExitCode, String, String) {
    run(args, Some(url), Some("admin-token")).await
}

#[tokio::test]
async fn list_import_workers_show_and_events_watch() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (list, _) = ok(&["tasks", "list", "--json"], &url).await;
    let list: Value = serde_json::from_str(&list).unwrap();
    assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(list["tasks"][0]["progressSummary"]["resolvedSteps"], 1);
    // The human list states the reported counts and estimate, never a prediction.
    let (list, _) = ok(&["tasks", "list"], &url).await;
    assert!(list.contains("steps 1/3 33% eta 15000ms"), "{list}");

    let file = temp_json("bundle", r#"{"tasks":[{"title":"A","prompt":"P"}]}"#);
    let (bundle_out, _) = ok(
        &[
            "tasks",
            "import",
            "--file",
            file.as_str(),
            "--idempotency-key",
            "b1",
        ],
        &url,
    )
    .await;
    assert!(bundle_out.contains("Imported 1 task"), "{bundle_out}");
    assert!(bundle_out.contains("Eligible now: task_01"), "{bundle_out}");
    let import = hub.all().pop().unwrap();
    assert_eq!(import.path, "/v1/task-bundles/import");

    let (workers, _) = ok(&["--json", "workers", "list"], &url).await;
    let workers: Value = serde_json::from_str(&workers).unwrap();
    assert_eq!(workers["workers"][0]["workerId"], "wkr_000000000000");
    assert_eq!(workers["workers"][0]["name"], "builder");

    let (detail, _) = ok(&["workers", "show", "wkr_000000000000"], &url).await;
    assert!(detail.contains("Approval: approved"), "{detail}");
    assert!(detail.contains("ClaimableTasks: task_02"), "{detail}");
    assert!(detail.contains("Name: builder"), "{detail}");
    assert!(detail.contains("Roles: gpu"), "{detail}");
    assert!(detail.contains("UnknownCapabilities: gone"), "{detail}");
    assert!(
        detail.contains("Inventory: slots=4 capabilities=docker executorKinds=claude"),
        "{detail}"
    );

    let _ = ok(&["workers", "approve", "wkr_000000000000"], &url).await;
    let approve = hub.all().pop().unwrap();
    assert_eq!(approve.method, "POST");
    assert_eq!(approve.path, "/v1/workers/wkr_000000000000/approve");

    // The removed `workers config` and `workers permission` groups are usage errors.
    for args in [
        vec!["workers", "config", "show", "wkr_000000000000"],
        vec!["workers", "config", "apply", "wkr_000000000000"],
        vec![
            "workers",
            "permission",
            "set",
            "wkr_000000000000",
            "--tier",
            "owner",
        ],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains("unknown workers command"), "{args:?}: {err}");
    }

    let (policies, _) = ok(&["--json", "policy", "show"], &url).await;
    let policies: Value = serde_json::from_str(&policies).unwrap();
    assert_eq!(policies["requireWorkerApproval"], true);

    let (changed, _) = ok(&["--json", "policy", "set", "--auto-approve", "true"], &url).await;
    let changed: Value = serde_json::from_str(&changed).unwrap();
    assert_eq!(changed["requireWorkerApproval"], false);
    let patch = hub.all().pop().unwrap();
    assert_eq!(patch.method, "PATCH");
    assert_eq!(patch.path, "/v1/settings/security-trust");
    assert_eq!(patch.body["requireWorkerApproval"], false);
    assert!(patch.body.get("requireConfigurationApply").is_none());

    let (code, _, err) = run(&["policy", "set"], Some(url.as_str()), Some("admin-token")).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--auto-approve"), "{err}");

    let (code, _, err) = ok_err(&["policy", "set", "--auto-apply", "true"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--auto-apply"), "{err}");

    let (events, _) = ok(&["events", "watch", "--limit", "1", "--json"], &url).await;
    let lines: Vec<&str> = events.lines().collect();
    assert_eq!(lines.len(), 2, "{events}");
    let snapshot: Value = serde_json::from_str(lines[0]).unwrap();
    let event: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(event["type"], "event");
    assert_eq!(event["event"]["seq"], 42);
}

fn json_lines(output: &str) -> Vec<Value> {
    output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// A clean EOF must reopen the stream at the last delivered `seq`, not re-anchor.
#[tokio::test]
async fn events_watch_resumes_after_clean_eof_at_last_delivered_cursor() {
    let hub = Hub::default();
    *hub.events_mode.lock().unwrap() = EventsMode::Resume;
    let url = start(hub.clone()).await;

    let (events, _) = ok(&["events", "watch", "--limit", "3", "--json"], &url).await;
    let lines = json_lines(&events);
    assert_eq!(lines.len(), 4, "{events}");
    assert_eq!(lines[0]["type"], "snapshot");
    assert_eq!(lines[1]["event"]["seq"], 42);
    assert_eq!(lines[2]["event"]["seq"], 43);
    assert_eq!(lines[3]["event"]["seq"], 44);
    // Reconnecting is not cursor expiration: only the initial snapshot is emitted.
    assert_eq!(
        lines
            .iter()
            .filter(|line| line["type"] == "snapshot")
            .count(),
        1,
        "{events}"
    );

    let requests = hub.all();
    let event_requests: Vec<&Recorded> = requests
        .iter()
        .filter(|request| request.path == "/v1/events")
        .collect();
    assert_eq!(event_requests.len(), 2, "{requests:?}");
    assert_eq!(event_requests[0].last_event_id.as_deref(), Some("41"));
    assert_eq!(event_requests[1].last_event_id.as_deref(), Some("43"));
}

/// Only `410 CursorExpired` re-anchors; the reopen uses the fresh snapshot cursor.
#[tokio::test]
async fn events_watch_reloads_snapshot_only_when_the_cursor_expires() {
    let hub = Hub::default();
    *hub.events_mode.lock().unwrap() = EventsMode::ExpireFirst;
    let url = start(hub.clone()).await;

    let (events, _) = ok(&["events", "watch", "--limit", "1", "--json"], &url).await;
    let lines = json_lines(&events);
    assert_eq!(lines.len(), 3, "{events}");
    assert_eq!(lines[0]["type"], "snapshot");
    assert_eq!(lines[1]["type"], "snapshot");
    assert_eq!(lines[2]["event"]["seq"], 45);

    let requests = hub.all();
    let event_requests: Vec<&Recorded> = requests
        .iter()
        .filter(|request| request.path == "/v1/events")
        .collect();
    assert_eq!(event_requests.len(), 2, "{requests:?}");
    assert_eq!(event_requests[0].last_event_id.as_deref(), Some("41"));
    assert_eq!(event_requests[1].last_event_id.as_deref(), Some("41"));
}

#[tokio::test]
async fn workers_update_sets_each_present_attribute() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(
        &[
            "workers",
            "update",
            "wkr_000000000000",
            "--permission-tier",
            "owner",
            "--name",
            "Builder",
            "--role",
            "gpu",
            "--role",
            "coding",
        ],
        &url,
    )
    .await;
    assert!(human.contains("PermissionTier: owner"), "{human}");
    assert!(human.contains("Name: Builder"), "{human}");
    assert!(human.contains("Roles: gpu, coding"), "{human}");
    let patch = hub.all().pop().unwrap();
    assert_eq!(patch.method, "PATCH");
    assert_eq!(patch.path, "/v1/workers/wkr_000000000000");
    assert_eq!(patch.body["permissionTier"], "owner");
    assert_eq!(patch.body["name"], "Builder");
    assert_eq!(patch.body["roles"], json!(["gpu", "coding"]));

    // `--name` alone leaves the tier and roles untouched (absent, not null).
    let _ = ok(
        &["workers", "update", "wkr_000000000000", "--name", "Rename"],
        &url,
    )
    .await;
    let patch = hub.all().pop().unwrap();
    assert_eq!(patch.body["name"], "Rename");
    assert!(patch.body["permissionTier"].is_null());
    assert!(patch.body["roles"].is_null());

    // An update with no attribute, or an invalid tier, is a usage error.
    let (code, _, err) = ok_err(&["workers", "update", "wkr_000000000000"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--permission-tier"), "{err}");
    let (code, _, err) = ok_err(
        &[
            "workers",
            "update",
            "wkr_000000000000",
            "--permission-tier",
            "admin",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("worker or owner"), "{err}");
}

#[tokio::test]
async fn capabilities_list_add_and_remove() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(&["capabilities", "list"], &url).await;
    assert!(human.contains("docker"), "{human}");
    assert!(human.contains("run containers"), "{human}");

    let (added, _) = ok(
        &[
            "capabilities",
            "add",
            "xcode",
            "--description",
            "macOS Xcode tooling",
        ],
        &url,
    )
    .await;
    assert!(added.contains("Added capability xcode"), "{added}");
    let create = hub.all().pop().unwrap();
    assert_eq!(create.method, "POST");
    assert_eq!(create.path, "/v1/capabilities");
    assert_eq!(create.body["name"], "xcode");
    assert_eq!(create.body["description"], "macOS Xcode tooling");

    let (removed, _) = ok(&["capabilities", "remove", "xcode"], &url).await;
    assert!(removed.contains("Removed capability xcode"), "{removed}");
    let remove = hub.all().pop().unwrap();
    assert_eq!(remove.method, "DELETE");
    assert_eq!(remove.path, "/v1/capabilities/xcode");

    let (code, _, err) = ok_err(&["capabilities", "add", "xcode"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--description"), "{err}");
}

#[tokio::test]
async fn execution_local_commands_require_a_worker_socket() {
    let url = "http://127.0.0.1:1";
    for args in [
        vec!["context", "show", "task_01"],
        vec!["progress", "sync", "task_01"],
        vec!["result", "check", "task_01"],
        vec!["result", "sync", "task_01"],
        vec!["result", "status", "task_01"],
    ] {
        let (code, _, err) = run(&args, Some(url), Some("admin-token")).await;
        assert_eq!(code, ExitCode::from(2u8), "result {args:?}");
        assert!(err.contains("MYRLET_HOME"), "result {args:?}: {err}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn context_show_reads_the_claim_snapshot_from_the_worker_socket() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    let home = format!(
        "/tmp/myrlet-context-{}-{}",
        std::process::id(),
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let worker_dir = PathBuf::from(&home).join("worker");
    std::fs::create_dir_all(&worker_dir).unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&worker_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = PathBuf::from(&home).join("worker/control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut request)
            .unwrap();
        let request: Value = serde_json::from_str(request.trim()).unwrap();
        assert_eq!(request["operation"], "context_show");
        assert_eq!(request["taskId"], "task_01");
        stream
            .write_all(
                json!({
                    "operation": "context.show",
                    "taskId": "task_01",
                    "localReceipt": true,
                    "hubConfirmed": null,
                    "outcome": "claim-captured prompt context",
                    "warnings": [],
                    "context": {
                        "workspaceId": "ops",
                        "workspacePrompt": "workspace snapshot",
                        "workerPrompt": "worker snapshot"
                    }
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        stream.write_all(b"\n").unwrap();
    });

    let (code, stdout, stderr) = run_with_home(
        &["--json", "context", "show", "task_01"],
        "http://127.0.0.1:1",
        None,
        &home,
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{stderr}");
    let reply: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(reply["context"]["workspaceId"], "ops");
    assert_eq!(reply["context"]["workspacePrompt"], "workspace snapshot");
    assert_eq!(reply["context"]["workerPrompt"], "worker snapshot");
    server.join().unwrap();
    std::fs::remove_dir_all(home).unwrap();
}

/// Run one command against a fixed home directory, so a Worker credential is available.
async fn run_with_home(
    args: &[&str],
    url: &str,
    admin_token: Option<&str>,
    home: &str,
) -> (ExitCode, String, String) {
    let mut env = HashMap::new();
    env.insert("MYRLET_HUB_URL".to_string(), url.to_string());
    env.insert("MYRLET_HOME".to_string(), home.to_string());
    env.extend(admin_token.map(|t| ("MYRLET_ADMIN_TOKEN".to_string(), t.to_string())));
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code =
        myrlet_cli::run_with_io(&args, |k| env.get(k).cloned(), &mut stdout, &mut stderr).await;
    (
        code,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

/// Write a Worker credential document under a private temp home.
fn worker_home(credential: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let home = std::env::temp_dir().join(format!(
        "myrlet-cli-home-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let worker_dir = home.join("worker");
    std::fs::create_dir_all(&worker_dir).unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&worker_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let document = json!({
        "hubId": "hub_test",
        "workerId": "wkr_000000000000",
        "credential": credential,
    })
    .to_string();
    let path = worker_dir.join("credentials.json");
    std::fs::write(&path, document).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    home.to_string_lossy().into_owned()
}

/// Serve exactly one control-socket request and answer with `reply`.
///
/// Returns the request line the CLI wrote, read without a Hub call, so a test can
/// assert the local wire shape the Worker decodes.
fn serve_one_local_request(
    home: &str,
    reply: Value,
) -> (std::thread::JoinHandle<String>, std::path::PathBuf) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let path = std::path::Path::new(home).join("worker/control.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let request_path = path.clone();
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut writer = stream;
        writer.write_all(format!("{reply}\n").as_bytes()).unwrap();
        line.trim().to_string()
    });
    (handle, request_path)
}

/// Write a minimal paired Worker home under a short private temp path.
///
/// A Unix socket path must stay under `SUN_LEN` (~104 bytes), so this home is
/// deliberately short rather than reusing `worker_home`.
fn short_worker_home() -> String {
    use std::os::unix::fs::PermissionsExt;
    let home = std::path::Path::new("/tmp").join(format!("mrl-{}", uuid::Uuid::new_v4().simple()));
    let worker_dir = home.join("worker");
    std::fs::create_dir_all(&worker_dir).unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&worker_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = worker_dir.join("credentials.json");
    std::fs::write(
        &path,
        json!({
            "hubId": "hub_test",
            "workerId": "wkr_000000000000",
            "credential": "worker-bearer",
        })
        .to_string(),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    home.to_string_lossy().into_owned()
}

#[tokio::test]
async fn progress_sync_uses_only_the_local_control_socket() {
    let home = short_worker_home();
    let (server, _socket) = serve_one_local_request(
        &home,
        json!({
            "operation": "progress.sync",
            "taskId": "task_01",
            "localReceipt": true,
            "hubConfirmed": true,
            "outcome": "the Hub holds the current progress",
        }),
    );

    // A Hub URL that cannot answer proves the command never reaches the Hub.
    let (code, out, err) = run_with_home(
        &["--json", "progress", "sync", "task_01"],
        "http://127.0.0.1:1",
        Some("admin-token"),
        &home,
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request = server.join().unwrap();
    let request: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["operation"], "progress_sync");
    assert_eq!(request["taskId"], "task_01");
    // The CLI supplies neither a path nor a report body.
    assert_eq!(request.as_object().map(serde_json::Map::len), Some(2));

    let reply: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(reply["operation"], "progress.sync");
    assert_eq!(reply["localReceipt"], true);
    assert_eq!(reply["hubConfirmed"], true);

    // The human rendering names the operation, the Task, and both observations.
    let home = short_worker_home();
    let (server, _socket) = serve_one_local_request(
        &home,
        json!({
            "operation": "progress.sync",
            "taskId": "task_01",
            "localReceipt": true,
            "hubConfirmed": false,
            "outcome": "valid report; delivery pending",
        }),
    );
    let (code, out, err) = run_with_home(
        &["progress", "sync", "task_01"],
        "http://127.0.0.1:1",
        None,
        &home,
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    server.join().unwrap();
    assert!(out.contains("Operation: progress.sync"), "{out}");
    assert!(out.contains("HubConfirmed: false"), "{out}");
    assert!(
        out.contains("Outcome: valid report; delivery pending"),
        "{out}"
    );
}

#[tokio::test]
async fn progress_sync_rejects_an_unknown_shape_without_a_worker() {
    let url = "http://127.0.0.1:1";
    // A missing Task ID, an unknown operation, and extra arguments are usage errors.
    for args in [
        vec!["progress", "sync"],
        vec!["progress", "pull", "task_01"],
        vec!["progress", "sync", "task_01", "extra"],
    ] {
        let (code, _, err) = run(&args, Some(url), Some("admin-token")).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
    }
}

#[tokio::test]
async fn worker_tier_commands_use_the_worker_credential_and_admin_commands_do_not() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = worker_home("worker-bearer");

    // A read/coordination command with no Admin token falls back to the Worker credential.
    let (code, _, err) = run_with_home(&["tasks", "list"], &url, None, &home).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert_eq!(
        hub.all().pop().unwrap().authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
    // Capability listing is any authenticated tier, so the Worker credential is enough.
    let (code, _, err) = run_with_home(&["capabilities", "list"], &url, None, &home).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");

    // An Admin-only command never downgrades to the Worker credential.
    let (code, _, err) = run_with_home(
        &[
            "workers",
            "update",
            "wkr_000000000000",
            "--permission-tier",
            "owner",
        ],
        &url,
        None,
        &home,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("MYRLET_ADMIN_TOKEN"), "{err}");

    // With the Admin token present the same command is allowed.
    let (code, out, err) = run_with_home(
        &[
            "--json",
            "workers",
            "update",
            "wkr_000000000000",
            "--permission-tier",
            "owner",
        ],
        &url,
        Some("admin-token"),
        &home,
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let response: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(response["permissionTier"], "owner");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PATCH");
    assert_eq!(recorded.path, "/v1/workers/wkr_000000000000");
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer admin-token")
    );
    assert_eq!(recorded.body["permissionTier"], "owner");
}

#[tokio::test]
async fn worker_commands_fail_closed_without_any_credential() {
    let url = start(Hub::default()).await;
    let (code, _, err) = run(&["tasks", "list"], Some(&url), None).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("MYRLET_HOME"), "{err}");
    // A missing credential file is a runtime failure, never a silent anonymous request.
    let home = std::env::temp_dir().join(format!("myrlet-cli-empty-{}", uuid::Uuid::new_v4()));
    myrlet_protocol::ensure_private_dir(&home).unwrap();
    myrlet_protocol::ensure_private_dir(&home.join("worker")).unwrap();
    let (code, _, err) =
        run_with_home(&["tasks", "list"], &url, None, home.to_str().unwrap()).await;
    assert_eq!(code, ExitCode::from(1u8));
    assert!(err.contains("credential"), "{err}");
}

fn summary_only_read(id: &str) -> Value {
    json!({
        "task": null,
        "summary": {
            "id": id,
            "parentTaskId": null,
            "depth": 1,
            "dependencies": [],
            "blockedBy": [],
            "title": "Related work",
            "status": "queued",
        },
        "related": []
    })
}

#[tokio::test]
async fn a_worker_coordination_command_reaches_the_hub_with_the_summary_read() {
    // A Worker may read a directly related Task only as a summary; a coordination command
    // must still reach the Hub and surface its 403.
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = worker_home("worker-bearer");

    let (code, _, err) =
        run_with_home(&["tasks", "cancel", "task_related"], &url, None, &home).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let requests = hub.all();
    assert_eq!(requests.len(), 1, "a cancel no longer pre-reads the Task");
    assert_eq!(requests[0].path, "/v1/tasks/task_related/cancel");
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
}

/// Every `<group> <command>` pair in `myrlet --help` must appear in the documented CLI
/// reference, and every documented command must exist in `--help`.
#[tokio::test]
async fn help_and_cli_reference_agree() {
    let (help, _) = ok(&["--help"], "http://127.0.0.1:1").await;
    let help_commands = help_commands(&help);
    assert!(!help_commands.is_empty(), "{help}");

    let reference = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../skills/myrlet/references/cli.md"),
    )
    .unwrap();
    let documented = reference_commands(&reference);
    assert!(!documented.is_empty(), "{reference}");

    for command in &help_commands {
        assert!(
            documented.contains(command),
            "`{command}` is in --help but missing from cli.md"
        );
    }
    for command in &documented {
        assert!(
            help_commands.contains(command),
            "`{command}` is in cli.md but missing from --help"
        );
    }
}

/// The `<group> <command>` pair a command line names, ignoring option and placeholder
/// tokens such as `[--json]` and `<id>`.
fn command_pair(line: &str) -> Option<String> {
    let mut tokens = line.split_whitespace().filter(|token| {
        !token.starts_with('-') && !token.starts_with('[') && !token.starts_with('<')
    });
    let group = tokens.next()?;
    match tokens.next() {
        Some(subcommand) if subcommand.chars().all(|c| c.is_ascii_lowercase()) => {
            Some(format!("{group} {subcommand}"))
        }
        _ => Some(group.to_string()),
    }
}

/// The `<group> <command>` prefix of each entry in the `--help` usage block.
///
/// Entries are indented by exactly two spaces; continuation lines and description-only
/// lines are indented further, and credential/env lines start with `MYRLET_`.
fn help_commands(help: &str) -> std::collections::BTreeSet<String> {
    help.lines()
        .filter_map(|line| {
            let line = line.strip_prefix("  ")?;
            if line.starts_with(' ') || line.starts_with("MYRLET_") {
                return None;
            }
            command_pair(line)
        })
        .collect()
}

/// The `<group> <command>` pairs documented in the `cli.md` command table.
///
/// Each row's Command cell may contain two alternatives separated by `/` (for example
/// `workers rotate <id>` / `workers revoke <id>`); both are documented commands.
fn reference_commands(reference: &str) -> std::collections::BTreeSet<String> {
    let mut commands = std::collections::BTreeSet::new();
    for row in reference
        .lines()
        .filter(|line| line.starts_with("| `myrlet "))
    {
        let cell = row.split('|').nth(1).unwrap_or_default().replace('`', "");
        for alternative in cell.split('/') {
            let alternative = alternative.trim();
            let alternative = alternative.strip_prefix("myrlet ").unwrap_or(alternative);
            if let Some(command) = command_pair(alternative) {
                commands.insert(command);
            }
        }
    }
    commands
}

#[tokio::test]
async fn tasks_eligibility_reads_claimability_and_blockers() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["tasks", "eligibility", "task_01"], &url).await;
    assert!(human.contains("Claimable: false"), "{human}");
    assert!(human.contains("task_blocker (queued)"), "{human}");

    let (raw, _) = ok(&["tasks", "eligibility", "task_01", "--json"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["taskId"], "task_01");
    assert_eq!(value["claimable"], false);
    assert_eq!(value["blockedBy"][0]["taskId"], "task_blocker");

    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert_eq!(recorded.path, "/v1/tasks/task_01/eligibility");
}

#[tokio::test]
async fn tasks_list_filters_and_stats_render() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (raw, _) = ok(
        &[
            "--json",
            "tasks",
            "list",
            "--status",
            "queued",
            "--workspace",
            "build",
            "--limit",
            "5",
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["tasks"][0]["id"], "task_01");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert!(recorded.path.starts_with("/v1/tasks?"), "{}", recorded.path);
    assert!(recorded.path.contains("status=queued"), "{}", recorded.path);
    assert!(
        recorded.path.contains("workspaceId=build"),
        "{}",
        recorded.path
    );
    assert!(recorded.path.contains("limit=5"), "{}", recorded.path);

    // An unknown status is a usage error, before any Hub call.
    let (code, _, err) = run(
        &["tasks", "list", "--status", "bogus"],
        Some(&url),
        Some("t"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--status"), "{err}");

    let (human, _) = ok(&["stats"], &url).await;
    assert!(human.contains("Workers: 1 online"), "{human}");
    assert!(human.contains("dependency-ready 1"), "{human}");
}

#[tokio::test]
async fn tasks_submit_passes_structured_context_flags() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (_, _) = ok(
        &[
            "tasks",
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--input",
            r#"{"path":"src/lib.rs"}"#,
            "--expected-output",
            r#"{"ok":true}"#,
            "--ref",
            "https://example.test/spec",
            "--ref",
            "https://example.test/other",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.path, "/v1/tasks");
    assert_eq!(recorded.body["input"], json!({ "path": "src/lib.rs" }));
    assert_eq!(recorded.body["expectedOutput"], json!({ "ok": true }));
    assert_eq!(
        recorded.body["externalReferences"],
        json!(["https://example.test/spec", "https://example.test/other"])
    );

    // A non-JSON --input is a usage error rather than a silent string coercion.
    let (code, _, err) = run(
        &[
            "tasks", "submit", "--title", "T", "--prompt", "P", "--input", "not-json",
        ],
        Some(&url),
        Some("t"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--input"), "{err}");
}

/// Run the built `myrlet` binary against the stub Hub.
async fn run_binary(args: &[&str], url: &str) -> std::process::Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_myrlet"))
        .args(args)
        .env("MYRLET_HUB_URL", url)
        .env("MYRLET_ADMIN_TOKEN", "admin-token")
        .env_remove("MYRLET_HOME")
        .output()
        .await
        .expect("run the built CLI binary")
}

/// The startup prompt's structured-context command must expose `input`/`expectedOutput`/
/// `externalReferences`, which the human-readable default omits. This executes the exact
/// command string the prompt names, with the built binary, against a Task carrying a unique
/// marker in `input`.
#[tokio::test(flavor = "multi_thread")]
async fn the_prompt_structured_context_command_reads_the_stored_input() {
    const TASK_ID: &str = "task_structured";
    let marker = format!("structured-marker-{}", std::process::id());
    let input = json!({ "marker": marker });
    let hub = Hub::with_task_input(input.clone());
    let url = start(hub.clone()).await;

    // Submit a Task carrying the unique marker in structured input.
    let input_arg = input.to_string();
    let submitted = run_binary(
        &[
            "tasks",
            "submit",
            "--title",
            "Structured",
            "--prompt",
            "Read the context.",
            "--input",
            input_arg.as_str(),
        ],
        &url,
    )
    .await;
    assert!(
        submitted.status.success(),
        "{}",
        String::from_utf8_lossy(&submitted.stderr)
    );
    let recorded = hub.all().pop().expect("the submit reached the stub Hub");
    assert_eq!(recorded.body["input"]["marker"], marker);

    // Build the real startup prompt and take the exact command line it tells the Harness to
    // run, rather than a hand-written variant.
    let task: TaskDefinition = serde_json::from_value(json!({
        "title": "Structured",
        "prompt": "Read the context.",
        "input": input,
    }))
    .expect("task definition");
    let request = SubmitRequest {
        task_id: myrlet_protocol::TaskId::new(TASK_ID),
        task,
        task_dir: PathBuf::from("/tmp/myrlet-structured-context"),
        executor_kind: ExecutorKind::Process,
        startup_prompt: String::new(),
    };
    let prompt = build_startup_prompt(&request).expect("startup prompt");
    let command = prompt
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("myrlet --json tasks show"))
        .expect("the prompt names the structured-context command");
    let args: Vec<&str> = command.split_whitespace().skip(1).collect();
    assert_eq!(args, ["--json", "tasks", "show", TASK_ID]);

    let shown = run_binary(&args, &url).await;
    assert!(
        shown.status.success(),
        "{}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let stdout = String::from_utf8(shown.stdout).expect("utf8 stdout");
    assert!(
        stdout.contains(&marker),
        "the stored structured input is printed: {stdout}"
    );
    let parsed: Value = serde_json::from_str(&stdout).expect("--json output");
    assert_eq!(parsed["task"]["task"]["input"]["marker"], marker);
}

#[tokio::test]
async fn workspaces_manage_the_catalog_and_tasks_filter_by_workspace() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (raw, _) = ok(&["--json", "workspaces", "list"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["workspaces"][0]["id"], "general");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert_eq!(recorded.path, "/v1/workspaces");

    let (raw, _) = ok(
        &[
            "--json",
            "workspaces",
            "add",
            "ops",
            "--name",
            "Operations",
            "--prompt",
            "run the runbook",
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["id"], "ops");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.path, "/v1/workspaces");
    assert_eq!(recorded.body["id"], "ops");
    assert_eq!(recorded.body["name"], "Operations");
    assert_eq!(recorded.body["prompt"], "run the runbook");

    let (_raw, _) = ok(
        &["--json", "workspaces", "update", "ops", "--clear-prompt"],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PATCH");
    assert_eq!(recorded.path, "/v1/workspaces/ops");
    assert_eq!(recorded.body["prompt"], Value::Null);

    let (raw, _) = ok(&["--json", "workspaces", "remove", "ops"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["removed"], true);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "DELETE");
    assert_eq!(recorded.path, "/v1/workspaces/ops");
}
