//! In-process axum stub Hub used by the CLI integration tests.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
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

use crate::support::events::events_response;
use crate::support::fixtures::*;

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

#[derive(Clone)]
struct ScriptedHttpError {
    status: u16,
    body: Value,
}

#[derive(Clone, Default)]
pub(crate) struct Hub {
    pub(crate) log: Arc<Mutex<Vec<Recorded>>>,
    /// Structured `input` the stub reports on every full Task read.
    pub(crate) task_input: Arc<Mutex<Option<Value>>>,
    /// Global Snapshot returned by `GET /v1/snapshot` when set; otherwise the static fixture.
    pub(crate) snapshot: Arc<Mutex<Option<Value>>>,
    pub(crate) submit_reply: Arc<Mutex<SubmitReply>>,
    pub(crate) cancel_reply: Arc<Mutex<CancelReply>>,
    /// Per-Task status this stub reports; absent IDs keep the default `R1DX502S605EFK24` record.
    pub(crate) task_statuses: Arc<Mutex<HashMap<String, String>>>,
    /// Fleet Task summaries returned by `GET /v1/tasks` when set; otherwise the static list.
    pub(crate) fleet_tasks: Arc<Mutex<Option<Vec<Value>>>>,
    /// Per-Task `rounds.settled` override reported by full Task reads.
    pub(crate) task_settled: Arc<Mutex<HashMap<String, u32>>>,
    /// Per-Task `terminalAtMs` reported by full Task reads.
    pub(crate) task_terminal_at_ms: Arc<Mutex<HashMap<String, i64>>>,
    /// Per-Task `archivedAtMs` reported by full Task reads.
    pub(crate) task_archived_at_ms: Arc<Mutex<HashMap<String, i64>>>,
    /// Inbox messages returned by `GET /v1/inbox`, newest first.
    pub(crate) inbox_messages: Arc<Mutex<Vec<Value>>>,
    /// Space Chat messages returned by `GET /v1/spaces/:id/messages` when set.
    pub(crate) chat_messages: Arc<Mutex<Option<Vec<Value>>>>,
    /// Space catalog returned by `GET /v1/spaces` when set.
    pub(crate) spaces: Arc<Mutex<Option<Vec<Value>>>>,
    /// Override page size for `GET /v1/spaces/:id/messages`.
    pub(crate) chat_page_size: Arc<Mutex<Option<usize>>>,
    /// Upcoming retryable `503` replies for Space Chat cursor (later-page) reads.
    pub(crate) chat_page_failures: Arc<Mutex<usize>>,
    /// Delay Space Chat cursor (later-page) reads to exercise deadlines.
    pub(crate) chat_page_delay: Arc<Mutex<Option<std::time::Duration>>>,
    /// Delay every Space Chat read to exercise slow multi-Space polling.
    pub(crate) chat_delay: Arc<Mutex<Option<std::time::Duration>>>,
    /// Workers returned by `GET /v1/workers` when set.
    pub(crate) workers: Arc<Mutex<Option<Vec<Value>>>>,
    /// Override page size for `GET /v1/inbox` to simulate byte-shortened pages.
    pub(crate) inbox_page_size: Arc<Mutex<Option<usize>>>,
    /// Delay `GET /v1/inbox` cursor (later-page) responses to exercise deadlines.
    pub(crate) inbox_page_delay: Arc<Mutex<Option<std::time::Duration>>>,
    /// Per-Task rows returned by `GET /v1/inbox/summary`.
    pub(crate) inbox_summary: Arc<Mutex<Vec<Value>>>,
    /// Deliverable links returned by a full Task read when set.
    pub(crate) task_links: Arc<Mutex<Option<Vec<Value>>>>,
    /// Usage injected into each Round returned by `GET /v1/tasks/:id/rounds` when set.
    pub(crate) round_usage: Arc<Mutex<Option<Value>>>,
    /// Explicit Round rows returned by `GET /v1/tasks/:id/rounds` when set.
    pub(crate) round_items: Arc<Mutex<Option<Vec<Value>>>>,
    /// Override page size for `GET /v1/tasks/:id/rounds` when `round_items` is set.
    pub(crate) round_page_size: Arc<Mutex<Option<usize>>>,
    /// Upcoming retryable `503` replies for `GET /v1/inbox` cursor (later-page) reads.
    pub(crate) inbox_page_failures: Arc<Mutex<usize>>,

    /// Override page size for `GET /v1/tasks` to exercise multi-page fleet scans.
    pub(crate) fleet_page_size: Arc<Mutex<Option<usize>>>,
    /// Delay `GET /v1/tasks` cursor (later-page) responses to interleave state changes.
    pub(crate) fleet_page_delay: Arc<Mutex<Option<std::time::Duration>>>,
    /// Upcoming retryable `503` replies for `GET /v1/tasks` cursor (later-page) reads.
    pub(crate) fleet_page_failures: Arc<Mutex<usize>>,
    /// When set, later `GET /v1/tasks` pages probe this directory for an export temp file.
    pub(crate) export_write_probe: Arc<Mutex<Option<ExportWriteProbe>>>,
    /// Scripted SSE frames returned by `GET /v1/events`; absent serves the default pair.
    pub(crate) event_frames: Arc<Mutex<Option<Vec<Value>>>>,
    /// Optional delay before the stub answers `GET /v1/events`.
    pub(crate) event_delay_ms: Arc<Mutex<Option<u64>>>,
    /// Optional HTTP status override for `GET /v1/events`.
    pub(crate) event_status: Arc<Mutex<Option<u16>>>,
    /// Override `generatedAtMs` on `GET /v1/stats` for watermark tests.
    pub(crate) stats_generated_at_ms: Arc<Mutex<Option<i64>>>,
    /// Delay `GET /v1/stats` responses to exercise independent Inbox polling.
    pub(crate) stats_delay: Arc<Mutex<Option<std::time::Duration>>>,
    /// Upcoming retryable `503` replies for `GET /v1/stats`.
    pub(crate) stats_failures: Arc<Mutex<usize>>,
    /// Remaining retryable 503 replies per Task for `GET /v1/tasks/{id}/rounds/{number}`.
    pub(crate) round_failures: Arc<Mutex<HashMap<String, usize>>>,
    /// Per-Task delay before a Round detail answers.
    pub(crate) round_delays: Arc<Mutex<HashMap<String, std::time::Duration>>>,
    /// Per-Task Round `endedAtMs` override for watermark checks.
    pub(crate) round_ended_at_ms: Arc<Mutex<HashMap<String, i64>>>,
    /// Per-Task Round `settledReceivedAtMs` override for Hub receipt checks.
    pub(crate) round_settled_received_at_ms: Arc<Mutex<HashMap<String, i64>>>,
    /// Task IDs this stub answers with `404 NotFound`.
    pub(crate) missing_tasks: Arc<Mutex<HashSet<String>>>,
    /// Task IDs this stub answers with `403 Forbidden`.
    pub(crate) forbidden_tasks: Arc<Mutex<HashSet<String>>>,
    pub(crate) unavailable_tasks: Arc<Mutex<HashSet<String>>>,
    /// Per-Task delay before a full Task read answers, used to exercise the deadline.
    pub(crate) task_read_delays: Arc<Mutex<HashMap<String, std::time::Duration>>>,
    /// Full Task reads currently awaiting a response in the stub.
    pub(crate) task_reads_in_flight: Arc<Mutex<usize>>,
    /// Peak concurrent full Task reads observed by the stub.
    pub(crate) task_reads_max_in_flight: Arc<Mutex<usize>>,
    /// One confirmed Artifact advertised on Task detail and served by its download route.
    pub(crate) artifact: Arc<Mutex<Option<ArtifactStub>>>,
    /// One confirmed raw stdout archive served by `GET /v1/tasks/:id/archive`.
    pub(crate) archive: Arc<Mutex<Option<ArchiveStub>>>,
    /// Number of upcoming `GET /v1/snapshot` reads to answer with a retryable `503`.
    pub(crate) snapshot_failures: Arc<Mutex<usize>>,
    /// Round numbers per Task that the stub still reports open (`endedAtMs: null`).
    pub(crate) open_rounds: Arc<Mutex<HashMap<String, HashSet<u32>>>>,
    /// The `requestId` a Task's Round 3 carries, after an accepted idle input.
    pub(crate) round_request_ids: Arc<Mutex<HashMap<String, String>>>,
    /// The durable `lastRejectedRequestId` a Task reports on its full read.
    pub(crate) rejected_request_ids: Arc<Mutex<HashMap<String, String>>>,
    /// Task IDs whose protected claim the stub reports as released.
    pub(crate) released_claims: Arc<Mutex<HashSet<String>>>,
    /// Remaining scripted failures per control scenario keyword (message substring).
    pub(crate) control_failures: Arc<Mutex<HashMap<String, usize>>>,
    /// Remaining scripted server failures keyed by `METHOD /path`.
    pub(crate) scripted_server_errors: Arc<Mutex<HashMap<String, usize>>>,
    /// Remaining scripted retryable `503` replies keyed by `METHOD /path`.
    pub(crate) scripted_retryable_errors: Arc<Mutex<HashMap<String, usize>>>,
    /// One-shot structured HTTP errors keyed by `METHOD /path`.
    scripted_http_errors: Arc<Mutex<HashMap<String, ScriptedHttpError>>>,
}

/// Records whether a later export page is requested after a temp file write began.
#[derive(Clone)]
pub(crate) struct ExportWriteProbe {
    pub(crate) directory: PathBuf,
    pub(crate) observed: Arc<Mutex<bool>>,
}

/// Tracks concurrent full Task reads in the stub and the peak observed.
struct ReadInFlight(Arc<Mutex<usize>>);

impl ReadInFlight {
    fn enter(current: Arc<Mutex<usize>>, peak: Arc<Mutex<usize>>) -> Self {
        let mut active = current.lock().unwrap();
        *active += 1;
        let mut highest = peak.lock().unwrap();
        *highest = (*highest).max(*active);
        drop(highest);
        drop(active);
        Self(current)
    }
}

impl Drop for ReadInFlight {
    fn drop(&mut self) {
        *self.0.lock().unwrap() -= 1;
    }
}

fn take_failure(failures: &Arc<Mutex<usize>>) -> bool {
    let mut remaining = failures.lock().unwrap();
    if *remaining > 0 {
        *remaining -= 1;
        true
    } else {
        false
    }
}

async fn sleep_if_set(delay: Option<std::time::Duration>) {
    if let Some(delay) = delay {
        tokio::time::sleep(delay).await;
    }
}

/// Answer a paginated later-page request: fail first if scripted, otherwise delay.
async fn later_page_gate(
    failures: &Arc<Mutex<usize>>,
    delay: &Arc<Mutex<Option<std::time::Duration>>>,
) -> bool {
    if take_failure(failures) {
        return true;
    }
    let delay = *delay.lock().unwrap();
    sleep_if_set(delay).await;
    false
}

/// Slice a cursor page of JSON records by their `createdAtMs:id` cursor.
fn page_items(
    items: &[Value],
    cursor: Option<&str>,
    request_limit: Option<usize>,
    page_size_override: Option<usize>,
    default_size: usize,
) -> (Vec<Value>, Option<String>) {
    let start = cursor
        .and_then(|cursor| cursor.split_once(':'))
        .and_then(|(_, id)| {
            items
                .iter()
                .position(|item| item["id"].as_str() == Some(id))
        })
        .map_or(0, |index| index + 1);
    let page_size = page_size_override
        .or(request_limit)
        .unwrap_or(default_size)
        .max(1);
    let end = (start + page_size).min(items.len());
    let page = if start >= items.len() {
        Vec::new()
    } else {
        items[start..end].to_vec()
    };
    let next_cursor = if end < items.len() {
        page.last().map(|item| {
            format!(
                "{}:{}",
                item["createdAtMs"].as_i64().unwrap_or_default(),
                item["id"].as_str().unwrap_or_default()
            )
        })
    } else {
        None
    };
    (page, next_cursor)
}

fn interrupted_body(bytes: Vec<u8>, interrupted: bool) -> Body {
    if interrupted {
        let stream = futures::stream::once(async move { Ok::<Vec<u8>, std::io::Error>(bytes) })
            .chain(futures::stream::once(async move {
                Err::<Vec<u8>, std::io::Error>(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "simulated interruption",
                ))
            }));
        Body::from_stream(stream)
    } else {
        Body::from(bytes)
    }
}

/// A confirmed raw stdout archive the stub serves.
#[derive(Clone)]
pub(crate) struct ArchiveStub {
    pub(crate) bytes: Vec<u8>,
    /// Quoted ETag value; when absent the response omits the ETag header.
    pub(crate) etag: Option<String>,
    /// Content-Length override; `None` advertises `bytes.len()`.
    pub(crate) content_length: Option<u64>,
    /// End the response body with a transport error after serving `bytes`.
    pub(crate) interrupted: bool,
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

    pub(crate) fn script_http_error(&self, method: &str, path: &str, status: u16, body: Value) {
        self.scripted_http_errors.lock().unwrap().insert(
            format!("{method} {path}"),
            ScriptedHttpError { status, body },
        );
    }

    pub(crate) fn with_artifact(artifact: ArtifactStub) -> Self {
        Self {
            artifact: Arc::new(Mutex::new(Some(artifact))),
            ..Self::default()
        }
    }

    pub(crate) fn with_archive(archive: ArchiveStub) -> Self {
        Self {
            archive: Arc::new(Mutex::new(Some(archive))),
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
    let method = parts.method.to_string();
    let request_path = parts.uri.path().to_owned();
    hub.push(Recorded {
        method: method.clone(),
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
    let failure_key = format!("{method} {request_path}");
    if let Some(error) = hub
        .scripted_http_errors
        .lock()
        .unwrap()
        .remove(&failure_key)
    {
        let status = StatusCode::from_u16(error.status).expect("valid scripted HTTP status");
        return (status, Json(error.body)).into_response();
    }
    if let Some(remaining) = hub
        .scripted_server_errors
        .lock()
        .unwrap()
        .get_mut(&failure_key)
    {
        if *remaining > 0 {
            *remaining -= 1;
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    if let Some(remaining) = hub
        .scripted_retryable_errors
        .lock()
        .unwrap()
        .get_mut(&failure_key)
    {
        if *remaining > 0 {
            *remaining -= 1;
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    }
    next.run(axum::extract::Request::from_parts(parts, Body::from(bytes)))
        .await
}

fn runtime_settings_stub() -> Value {
    json!({
        "archiveRetentionDays": {"value": null, "default": null, "source": "default"},
        "mcpMode": {"value": "read_only", "default": "read_only", "source": "default"},
        "mcpAllowAdminToken": {"value": false, "default": false, "source": "default"},
        "mcpOAuthAllowedSubjects": {"value": [], "default": [], "source": "default"},
        "mcpOAuthAllowedEmails": {"value": [], "default": [], "source": "default"}
    })
}

pub(crate) fn router(hub: Hub) -> Router {
    let task_input = Arc::clone(&hub.task_input);
    let submit_reply = Arc::clone(&hub.submit_reply);
    let cancel_reply = Arc::clone(&hub.cancel_reply);
    let task_statuses = Arc::clone(&hub.task_statuses);
    let fleet_tasks = Arc::clone(&hub.fleet_tasks);
    let task_read_fleet_tasks = Arc::clone(&hub.fleet_tasks);
    let task_settled = Arc::clone(&hub.task_settled);
    let task_terminal_at_ms = Arc::clone(&hub.task_terminal_at_ms);
    let task_archived_at_ms = Arc::clone(&hub.task_archived_at_ms);
    let inbox_messages = Arc::clone(&hub.inbox_messages);
    let inbox_messages_by_id = Arc::clone(&hub.inbox_messages);
    let chat_messages = Arc::clone(&hub.chat_messages);
    let spaces = Arc::clone(&hub.spaces);
    let chat_page_size = Arc::clone(&hub.chat_page_size);
    let chat_page_failures = Arc::clone(&hub.chat_page_failures);
    let chat_page_delay = Arc::clone(&hub.chat_page_delay);
    let chat_delay = Arc::clone(&hub.chat_delay);
    let workers = Arc::clone(&hub.workers);
    let inbox_page_size = Arc::clone(&hub.inbox_page_size);
    let inbox_page_delay = Arc::clone(&hub.inbox_page_delay);
    let inbox_summary = Arc::clone(&hub.inbox_summary);
    let task_links = Arc::clone(&hub.task_links);
    let round_usage = Arc::clone(&hub.round_usage);
    let round_items = Arc::clone(&hub.round_items);
    let round_page_size = Arc::clone(&hub.round_page_size);
    let inbox_page_failures = Arc::clone(&hub.inbox_page_failures);
    let fleet_page_size = Arc::clone(&hub.fleet_page_size);
    let fleet_page_delay = Arc::clone(&hub.fleet_page_delay);
    let fleet_page_failures = Arc::clone(&hub.fleet_page_failures);
    let export_write_probe = Arc::clone(&hub.export_write_probe);
    let stats_generated_at_ms = Arc::clone(&hub.stats_generated_at_ms);
    let stats_delay = Arc::clone(&hub.stats_delay);
    let stats_failures = Arc::clone(&hub.stats_failures);
    let missing_tasks = Arc::clone(&hub.missing_tasks);
    let unavailable_tasks = Arc::clone(&hub.unavailable_tasks);
    let forbidden_tasks = Arc::clone(&hub.forbidden_tasks);
    let task_read_delays = Arc::clone(&hub.task_read_delays);
    let task_reads_in_flight = Arc::clone(&hub.task_reads_in_flight);
    let task_reads_max_in_flight = Arc::clone(&hub.task_reads_max_in_flight);
    let task_read_artifact = Arc::clone(&hub.artifact);
    let download_artifact = Arc::clone(&hub.artifact);
    let download_archive = Arc::clone(&hub.archive);
    let archive_missing_tasks = Arc::clone(&hub.missing_tasks);
    let archive_forbidden_tasks = Arc::clone(&hub.forbidden_tasks);
    let snapshot_failures = Arc::clone(&hub.snapshot_failures);
    let snapshot = Arc::clone(&hub.snapshot);
    let rejected_request_ids = Arc::clone(&hub.rejected_request_ids);
    let released_claims = Arc::clone(&hub.released_claims);
    let control_failures = Arc::clone(&hub.control_failures);
    let round_open = Arc::clone(&hub.open_rounds);
    let round_requests = Arc::clone(&hub.round_request_ids);
    let round_failures = Arc::clone(&hub.round_failures);
    let round_delays = Arc::clone(&hub.round_delays);
    let round_ended_at_ms = Arc::clone(&hub.round_ended_at_ms);
    let round_settled_received_at_ms = Arc::clone(&hub.round_settled_received_at_ms);
    Router::new()
        .route(
            "/v1/health",
            get(|| async { Json(json!({ "status": "ok" })) }),
        )
        .route(
            "/v1/admin/credentials",
            get(|headers: axum::http::HeaderMap| async move {
                let bearer = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("");
                let denied = |tier: &str| {
                    (
                        StatusCode::FORBIDDEN,
                        Json(json!({
                            "error": "Forbidden",
                            "message": "the admin tier is required",
                            "requiredTier": "admin",
                            "currentTier": tier
                        })),
                    )
                        .into_response()
                };
                match bearer {
                    "Bearer adm_owner.owner-api-secret" => denied("owner"),
                    "Bearer adm_ro.readonly-api-secret" => denied("readonly"),
                    "Bearer owner-worker-secret" => denied("owner"),
                    "Bearer adm_worker.owner-worker-secret" | "Bearer owner-api-secret" => (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({ "error": "Unauthorized", "message": "unknown credential" })),
                    )
                        .into_response(),
                    _ => Json(json!({
                        "credentials": [{ "credentialId": "adm_1", "createdAtMs": 1 }],
                        "currentCredentialId": "adm_1"
                    }))
                    .into_response(),
                }
            })
            .post(|| async {
                (
                    StatusCode::CREATED,
                    Json(json!({
                        "credentialId": "adm_issued",
                        "credential": "issued-admin-token"
                    })),
                )
            }),
        )
        .route(
            "/v1/admin/credentials/:id",
            axum::routing::delete(|axum::extract::Path(_id): axum::extract::Path<String>| async {
                StatusCode::NO_CONTENT
            }),
        )
        .route(
            "/v1/admin/web-token/rotate",
            post(|| async { Json(json!({ "webAdminToken": "tok_rotated" })) }),
        )
        .route(
            "/v1/snapshot",
            get(move || {
                let snapshot_failures = Arc::clone(&snapshot_failures);
                let snapshot = Arc::clone(&snapshot);
                async move {
                    if take_failure(&snapshot_failures) {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    if let Some(value) = snapshot.lock().unwrap().clone() {
                        return Json(value).into_response();
                    }
                    Json(snapshot_value()).into_response()
                }
            }),
        )
        .route(
            "/v1/stats",
            get(move || {
                let stats_generated_at_ms = Arc::clone(&stats_generated_at_ms);
                let stats_delay = Arc::clone(&stats_delay);
                let stats_failures = Arc::clone(&stats_failures);
                async move {
                    let delay = *stats_delay.lock().unwrap();
                    sleep_if_set(delay).await;
                    if take_failure(&stats_failures) {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    let mut value = stats_value();
                    if let Some(generated_at_ms) = *stats_generated_at_ms.lock().unwrap() {
                        value["generatedAtMs"] = json!(generated_at_ms);
                    }
                    Json(value).into_response()
                }
            }),
        )
        .route(
            "/v1/stats/usage",
            get(|| async { Json(usage_stats_value()).into_response() }),
        )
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
                let name = prompt_name(&id);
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
                    let name = prompt_name(&id);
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
            "/v1/documents/:id/revisions",
            get(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>| async move {
                    let revisions = vec![
                        json!({
                            "revision": 2, "markdown": format!("# {id} v2\n"),
                            "updatedBy": {"kind": "admin"}, "savedAtMs": 20
                        }),
                        json!({
                            "revision": 1, "markdown": format!("# {id} v1\n"),
                            "updatedBy": {"kind": "worker", "workerId": "0000000000000000"},
                            "savedAtMs": 10
                        }),
                    ];
                    if let Some(revision) = query.get("revision") {
                        if let Some(found) = revisions
                            .iter()
                            .find(|item| item["revision"].as_u64().map(|n| n.to_string()).as_deref() == Some(revision.as_str()))
                        {
                            return Json(json!({ "revisions": [found] })).into_response();
                        }
                        return StatusCode::NOT_FOUND.into_response();
                    }
                    Json(json!({ "revisions": revisions })).into_response()
                },
            ),
        )
        .route(
            "/v1/documents/:id",
            get(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>|
                 async move {
                let markdown = if id == "hub:memory" {
                    "# Hub memory\n"
                } else {
                    "# Board memory\n"
                };
                let space_id = id
                    .strip_prefix("space:")
                    .and_then(|rest| rest.strip_suffix(":board").or_else(|| rest.strip_suffix(":memory")));
                    let mut value = json!({
                        "id": id, "spaceId": space_id, "markdown": markdown,
                        "revision": 2, "updatedBy": {"kind": "admin"}, "updatedAtMs": 20
                    });
                    if query.get("metadataOnly").is_some_and(|value| value == "true") {
                        value.as_object_mut().unwrap().remove("markdown");
                    }
                    Json(value)
                },
            )
            .put(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 Json(body): Json<Value>| async move {
                    let space_id = id
                        .strip_prefix("space:")
                        .and_then(|rest| rest.strip_suffix(":board").or_else(|| rest.strip_suffix(":memory")));
                    Json(json!({
                        "id": id, "spaceId": space_id, "markdown": body["markdown"],
                        "revision": body["expectedRevision"].as_u64().unwrap_or(0) + 1,
                        "updatedBy": {"kind": "admin"}, "updatedAtMs": 30
                    }))
                },
            ),
        )
        .route(
            "/v1/roles",
            get(|| async {
                Json(json!({ "roles": [role_value("reviewer")] }))
            }),
        )
        .route(
            "/v1/roles/:name",
            get(|axum::extract::Path(name): axum::extract::Path<String>| async move {
                Json(role_value(&name))
            })
            .put(
                |axum::extract::Path(name): axum::extract::Path<String>,
                 Json(body): Json<Value>| async move {
                    Json(json!({
                        "name": name,
                        "description": body.get("description").cloned().unwrap_or_else(|| json!("")),
                        "promptKey": body.get("promptKey").cloned().unwrap_or(Value::Null),
                        "spaceId": body.get("spaceId").cloned().unwrap_or(Value::Null),
                        "tags": body.get("tags").cloned().unwrap_or_else(|| json!([])),
                        "routing": body.get("routing").cloned().unwrap_or_else(|| json!({})),
                        "execution": body.get("execution").cloned().unwrap_or_else(|| json!({})),
                        "createdAtMs": 1,
                        "updatedAtMs": 2
                    }))
                },
            )
            .delete(
                |axum::extract::Path(name): axum::extract::Path<String>| async move {
                    Json(json!({ "name": name, "removed": true }))
                },
            ),
        )
        .route(
            "/v1/spaces",
            get(move || {
                let spaces = Arc::clone(&spaces);
                async move {
                    match spaces.lock().unwrap().clone() {
                        Some(spaces) => Json(json!({ "spaces": spaces })),
                        None => Json(json!({ "spaces": [space_value("general", "General")] })),
                    }
                }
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
            "/v1/spaces/:id/messages",
            get(
                move |axum::extract::Path(id): axum::extract::Path<String>,
                      axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>| {
                    let chat_messages = Arc::clone(&chat_messages);
                    let chat_page_size = Arc::clone(&chat_page_size);
                    let chat_page_failures = Arc::clone(&chat_page_failures);
                    let chat_page_delay = Arc::clone(&chat_page_delay);
                    let chat_delay = Arc::clone(&chat_delay);
                    async move {
                        let delay = *chat_delay.lock().unwrap();
                        sleep_if_set(delay).await;
                        if query.contains_key("before")
                            && later_page_gate(&chat_page_failures, &chat_page_delay).await
                        {
                            return StatusCode::SERVICE_UNAVAILABLE.into_response();
                        }
                        if let Some(messages) = chat_messages.lock().unwrap().clone() {
                            let filtered: Vec<Value> = messages
                                .into_iter()
                                .filter(|message| message["spaceId"].as_str() == Some(id.as_str()))
                                .collect();
                            let (page, next_cursor) = page_items(
                                &filtered,
                                query.get("before").map(String::as_str),
                                query.get("limit").and_then(|limit| limit.parse::<usize>().ok()),
                                *chat_page_size.lock().unwrap(),
                                50,
                            );
                            return Json(json!({
                                "messages": page,
                                "nextCursor": next_cursor
                            }))
                            .into_response();
                        }
                        Json(json!({
                            "messages": [{
                                "id": "msg_0123456789abcdef0123456789abcdef",
                                "spaceId": id,
                                "senderKind": "task",
                                "senderWorkerId": "0000000000000000",
                                "taskId": "VDEF9MW1430B91M0",
                                "markdown": "hello @owner",
                                "createdAtMs": 100,
                                "mentions": ["owner"],
                                "deliveries": [{"target": "owner", "outcome": "inbox"}],
                                "inInbox": true,
                                "visibility": "space"
                            }],
                            "nextCursor": null
                        }))
                        .into_response()
                    }
                },
            )
            .post(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 Json(body): Json<Value>| async move {
                    let mut value = json!({
                        "id": "msg_0123456789abcdef0123456789abcdef",
                        "spaceId": id,
                        "senderKind": if body.get("fromTaskId").is_some() { "task" } else { "admin" },
                        "markdown": body.get("markdown").cloned().unwrap_or(Value::Null),
                        "createdAtMs": 100,
                        "mentions": ["owner"],
                        "deliveries": [{"target": "owner", "outcome": "inbox"}],
                        "inInbox": body.get("fromTaskId").is_some(),
                        "visibility": "space"
                    });
                    if let Some(task_id) = body.get("fromTaskId") {
                        value["taskId"] = task_id.clone();
                        value["senderWorkerId"] = json!("0000000000000000");
                    }
                    if let Some(decision) = body.get("decision") {
                        value["decision"] = decision.clone();
                    }
                    (StatusCode::CREATED, Json(value))
                },
            ),
        )
        .route(
            "/v1/spaces/:id/grants",
            get(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                Json(json!({ "spaceId": id, "grants": [{
                    "spaceId": id, "workerId": "0000000000000000", "level": "read",
                    "createdAtMs": 1, "updatedAtMs": 2
                }] }))
            }),
        )
        .route(
            "/v1/spaces/:id/grants/:worker_id",
            put(|axum::extract::Path((id, worker_id)): axum::extract::Path<(String, String)>,
                 Json(body): Json<Value>| async move {
                Json(json!({
                    "spaceId": id, "workerId": worker_id,
                    "level": body["level"], "createdAtMs": 1, "updatedAtMs": 2
                }))
            })
            .delete(
                |axum::extract::Path((id, worker_id)): axum::extract::Path<(String, String)>| async move {
                    Json(json!({ "spaceId": id, "workerId": worker_id, "removed": true }))
                },
            ),
        )
        .route(
            "/v1/tasks/:id/control",
            axum::routing::post(
                move |axum::extract::Path(id): axum::extract::Path<String>,
                      Json(body): Json<Value>| {
                    let control_failures = Arc::clone(&control_failures);
                    async move {
                        let request_id = body["requestId"].as_str().unwrap_or_default().to_owned();
                        let operation = body["operation"].as_str().unwrap_or_default().to_owned();
                        let message_text = body["message"].as_str().unwrap_or_default();
                        for keyword in [
                            "BUSY_ONCE",
                            "OFFLINE_ONCE",
                            "HTTP503_ONCE",
                            "PROXY503_ONCE",
                            "EMPTY503_ONCE",
                        ] {
                            if message_text.contains(keyword) {
                                let mut failures = control_failures.lock().unwrap();
                                let remaining = failures.entry(keyword.to_string()).or_insert(1);
                                if *remaining > 0 {
                                    *remaining -= 1;
                                    drop(failures);
                                    return match keyword {
                                        "BUSY_ONCE" => Json(control_reply(
                                            &id, &request_id, &operation, "rejected", Some("controlBusy"),
                                        ))
                                        .into_response(),
                                        "OFFLINE_ONCE" => Json(control_reply(
                                            &id, &request_id, &operation, "unavailable", Some("workerOffline"),
                                        ))
                                        .into_response(),
                                        "HTTP503_ONCE" => (
                                            StatusCode::SERVICE_UNAVAILABLE,
                                            Json(json!({
                                                "error": "ServiceUnavailable",
                                                "message": "hub is not accepting new commands"
                                            })),
                                        )
                                            .into_response(),
                                        "PROXY503_ONCE" => (
                                            StatusCode::SERVICE_UNAVAILABLE,
                                            Json(json!({
                                                "error": "ProxyUnavailable",
                                                "message": "the proxy could not confirm forwarding"
                                            })),
                                        )
                                            .into_response(),
                                        _ => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                                    };
                                }
                            }
                        }
                        if message_text.contains("UNCERTAIN") {
                            return Json(control_reply(
                                &id, &request_id, &operation, "uncertain", Some("replyTimeout"),
                            ))
                            .into_response();
                        }
                        if message_text.contains("SUPERSEDED") {
                            return Json(control_reply(
                                &id, &request_id, &operation, "rejected", Some("supersededByInterrupt"),
                            ))
                            .into_response();
                        }
                        // A proven non-delivery transient rejection may be retried with the
                        // exact same requestId; record the attempts in the hub log.
                        if body["message"] == "BUSY_ONCE" {
                            let busy_key = format!("busy-seen-{request_id}");
                            let seen = body.get("__ignore").is_some();
                            let _ = (busy_key, seen);
                        }
                        // A guarded append whose after-round is stale is a Round mismatch.
                        if body["afterRound"] == 1 {
                            let reply = control_reply(
                                &id,
                                &request_id,
                                &operation,
                                "rejected",
                                Some("roundMismatch"),
                            );
                            return Json(reply).into_response();
                        }
                        // An accepted idle input that anticipates a new Round 3.
                        if body["message"] == "START_ROUND" {
                            return Json(control_reply_anticipating_round(&id, &request_id, 3)).into_response();
                        }
                        // An accepted running input whose active Round 2 is already open.
                        if body["message"] == "RUNNING_APPEND" {
                            return Json(control_reply_running_round(&id, &request_id, 2)).into_response();
                        }
                        // One message value (or a close for a named request) exercises a
                        // non-accepted outcome.
                        let rejected = body["message"] == "REJECT"
                            || (operation == "close" && request_id == "req_reject");
                        let (outcome, reason) = if rejected {
                            ("rejected", Some("closing"))
                        } else {
                            ("accepted", None)
                        };
                        Json(control_reply(&id, &request_id, &operation, outcome, reason))
                            .into_response()
                    }
                },
            ),
        )
        .route(
            "/v1/tasks/:id/rounds",
            get({
                let round_usage = Arc::clone(&round_usage);
                let round_items = Arc::clone(&round_items);
                let round_page_size = Arc::clone(&round_page_size);
                move |axum::extract::Path(id): axum::extract::Path<String>,
                      axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>| {
                    let round_usage = Arc::clone(&round_usage);
                    let round_items = Arc::clone(&round_items);
                    let round_page_size = Arc::clone(&round_page_size);
                    async move {
                        if let Some(items) = round_items.lock().unwrap().clone() {
                            let after = query
                                .get("after")
                                .and_then(|value| value.parse::<u64>().ok())
                                .unwrap_or(0);
                            let since = query
                                .get("sinceMs")
                                .and_then(|value| value.parse::<i64>().ok());
                            let rounds: Vec<Value> = items
                                .into_iter()
                                .filter(|round| {
                                    round["number"].as_u64().unwrap_or(0) > after
                                        && since.is_none_or(|since| {
                                            round["startedAtMs"].as_i64().unwrap_or_default() >= since
                                        })
                                })
                                .collect();
                            let size = round_page_size
                                .lock()
                                .unwrap()
                                .or_else(|| {
                                    query
                                        .get("limit")
                                        .and_then(|value| value.parse::<usize>().ok())
                                })
                                .unwrap_or(rounds.len().max(1));
                            let end = size.max(1).min(rounds.len());
                            let page = rounds[..end].to_vec();
                            let next_after = (end < rounds.len())
                                .then(|| page.last().map(|round| round["number"].clone()))
                                .flatten();
                            return Json(json!({
                                "rounds": page,
                                "nextAfter": next_after,
                            }));
                        }
                        let mut page = round_page();
                        page["rounds"][0]["taskId"] = json!(id);
                        page["rounds"][1]["taskId"] = json!(id);
                        if let Some(usage) = round_usage.lock().unwrap().clone() {
                            if let Some(rounds) = page["rounds"].as_array_mut() {
                                for round in rounds {
                                    round["usage"] = usage.clone();
                                }
                            }
                        }
                        if query.contains_key("after") {
                            page["rounds"] = json!([]);
                            page["nextAfter"] = Value::Null;
                        }
                        Json(page)
                    }
                }
            }),
        )
        .route(
            "/v1/tasks/:id/rounds/:number",
            get(
                move |axum::extract::Path((id, number)): axum::extract::Path<(String, u32)>| {
                    let round_open = Arc::clone(&round_open);
                    let round_requests = Arc::clone(&round_requests);
                    let round_failures = Arc::clone(&round_failures);
                    let round_delays = Arc::clone(&round_delays);
                    let round_ended_at_ms = Arc::clone(&round_ended_at_ms);
                    let round_settled_received_at_ms = Arc::clone(&round_settled_received_at_ms);
                    async move {
                        let delay = round_delays.lock().unwrap().get(&id).copied();
                        sleep_if_set(delay).await;
                        let mut failures = round_failures.lock().unwrap();
                        if let Some(remaining) = failures.get_mut(&id) {
                            if *remaining > 0 {
                                *remaining -= 1;
                                return StatusCode::SERVICE_UNAVAILABLE.into_response();
                            }
                        }
                        drop(failures);
                        if number > 3 {
                            // Rounds beyond the stub's three are not yet observed.
                            return StatusCode::NOT_FOUND.into_response();
                        }
                        let observed_request = round_requests.lock().unwrap().get(&id).cloned();
                        if number == 3 && observed_request.is_none() {
                            // The anticipated Round 3 has not started yet.
                            return StatusCode::NOT_FOUND.into_response();
                        }
                        let mut detail = round_detail();
                        detail["taskId"] = json!(id);
                        detail["number"] = json!(number);
                        if let Some(ended_at_ms) = round_ended_at_ms.lock().unwrap().get(&id).copied() {
                            detail["endedAtMs"] = json!(ended_at_ms);
                        }
                        if let Some(received_at_ms) =
                            round_settled_received_at_ms.lock().unwrap().get(&id).copied()
                        {
                            detail["settledReceivedAtMs"] = json!(received_at_ms);
                        }
                        if number == 2 || round_open.lock().unwrap().get(&id).is_some_and(|set| set.contains(&number)) {
                            detail["endedAtMs"] = Value::Null;
                            detail["reason"] = Value::Null;
                            detail["result"] = Value::Null;
                            detail["settledReceivedAtMs"] = Value::Null;
                        }
                        if number == 3 {
                            detail["requestId"] = json!(observed_request.unwrap_or_default());
                        }
                        Json(detail).into_response()
                    }
                },
            ),
        )
        .route(
            "/v1/inbox",
            get(
                move |axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>| {
                    let inbox_messages = Arc::clone(&inbox_messages);
                    let inbox_page_size = Arc::clone(&inbox_page_size);
                    let inbox_page_delay = Arc::clone(&inbox_page_delay);
                    let inbox_page_failures = Arc::clone(&inbox_page_failures);
                    async move {
                        if query.contains_key("cursor")
                            && later_page_gate(&inbox_page_failures, &inbox_page_delay).await
                        {
                            return StatusCode::SERVICE_UNAVAILABLE.into_response();
                        }
                        let all = inbox_messages.lock().unwrap().clone();
                        let (messages, next_cursor) = page_items(
                            &all,
                            query.get("cursor").map(String::as_str),
                            query.get("limit").and_then(|limit| limit.parse::<usize>().ok()),
                            *inbox_page_size.lock().unwrap(),
                            20,
                        );
                        Json(json!({ "messages": messages, "nextCursor": next_cursor })).into_response()
                    }
                },
            )
            .post(|Json(body): Json<Value>| async move {
                Json(json!({
                    "id": "msg_0123456789abcdef0123456789abcdef",
                    "senderWorkerId": "0000000000000000",
                    "taskId": body.get("taskId").cloned().unwrap_or(Value::Null),
                    "markdown": body.get("markdown").cloned().unwrap_or(Value::Null),
                    "createdAtMs": 500,
                    "readAtMs": null,
                }))
            }),
        )
        .route(
            "/v1/inbox/summary",
            get(
                move |axum::extract::Query(_query): axum::extract::Query<HashMap<String, String>>| {
                    let inbox_summary = Arc::clone(&inbox_summary);
                    async move {
                        Json(json!({
                            "tasks": inbox_summary.lock().unwrap().clone(),
                            "nextCursor": null,
                        }))
                    }
                },
            ),
        )
        .route(
            "/v1/inbox/:id/answer",
            post(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 Json(body): Json<Value>| async move {
                    let mut answer = json!({
                        "answeredBy": {"kind": "admin"},
                        "answeredAtMs": 700,
                        "appendResult": {
                            "taskId": "R1DX502S605EFK24",
                            "requestId": format!("inbox_{id}"),
                            "operation": "append",
                            "outcome": "accepted",
                            "startsRound": false,
                        },
                    });
                    if let Some(choice) = body.get("choiceId") {
                        answer["choiceId"] = choice.clone();
                    }
                    if let Some(text) = body.get("text") {
                        answer["text"] = text.clone();
                    }
                    Json(json!({
                        "id": id,
                        "senderWorkerId": "0000000000000000",
                        "taskId": "R1DX502S605EFK24",
                        "markdown": "Which build?",
                        "createdAtMs": 100,
                        "readAtMs": null,
                        "decision": {"choices": [{"id": "publish", "label": "Publish now"}]},
                        "answer": answer,
                    }))
                },
            ),
        )
        .route(
            "/v1/inbox/:id",
            get(move |axum::extract::Path(id): axum::extract::Path<String>| {
                let inbox_messages = Arc::clone(&inbox_messages_by_id);
                async move {
                    let messages = inbox_messages.lock().unwrap().clone();
                    match messages.into_iter().find(|message| message["id"] == id) {
                        Some(message) => Json(message).into_response(),
                        None => StatusCode::NOT_FOUND.into_response(),
                    }
                }
            })
            .patch(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 Json(body): Json<Value>| async move {
                    let withdrawn = body["withdraw"].as_bool().unwrap_or(false);
                    Json(json!({
                        "id": id,
                        "senderWorkerId": "0000000000000000",
                        "taskId": "VDEF9MW1430B91M0",
                        "markdown": "note",
                        "createdAtMs": 100,
                        "readAtMs": body["read"].as_bool().unwrap_or(false).then_some(400),
                        "withdrawnAtMs": withdrawn.then_some(500),
                    }))
                },
            ),
        )
        .route(
            "/v1/tasks",
            get(
                move |axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>| {
                    let fleet_tasks = Arc::clone(&fleet_tasks);
                    let fleet_page_size = Arc::clone(&fleet_page_size);
                    let fleet_page_delay = Arc::clone(&fleet_page_delay);
                    let fleet_page_failures = Arc::clone(&fleet_page_failures);
                    let export_write_probe = Arc::clone(&export_write_probe);
                    async move {
                        if query.contains_key("cursor") {
                            if let Some(probe) = export_write_probe.lock().unwrap().clone() {
                                let observed = std::fs::read_dir(&probe.directory)
                                    .map(|entries| {
                                        entries.filter_map(Result::ok).any(|entry| {
                                            entry
                                                .file_name()
                                                .to_string_lossy()
                                                .starts_with(".myrlet-export-")
                                                && entry
                                                    .metadata()
                                                    .is_ok_and(|metadata| metadata.len() > 0)
                                        })
                                    })
                                    .unwrap_or(false);
                                if observed {
                                    *probe.observed.lock().unwrap() = true;
                                }
                            }
                        }
                        if query.contains_key("cursor")
                            && later_page_gate(&fleet_page_failures, &fleet_page_delay).await
                        {
                            return StatusCode::SERVICE_UNAVAILABLE.into_response();
                        }
                        let Some(all) = fleet_tasks.lock().unwrap().clone() else {
                            return Json(task_list()).into_response();
                        };
                        let all: Vec<Value> = match query.get("spaceId") {
                            Some(space_id) => all
                                .into_iter()
                                .filter(|task| task["spaceId"].as_str() == Some(space_id.as_str()))
                                .collect(),
                            None => all,
                        };
                        let (tasks, next_cursor) = page_items(
                            &all,
                            query.get("cursor").map(String::as_str),
                            query.get("limit").and_then(|limit| limit.parse::<usize>().ok()),
                            *fleet_page_size.lock().unwrap(),
                            500,
                        );
                        Json(json!({
                            "tasks": tasks,
                            "totalTasks": all.len(),
                            "truncated": next_cursor.is_some(),
                            "nextCursor": next_cursor
                        })).into_response()
                    }
                },
            )
            .post(move || {
                let submit_reply = Arc::clone(&submit_reply);
                async move {
                    match *submit_reply.lock().unwrap() {
                        SubmitReply::Ok => Json(json!({
                            "task": receipt("queued"),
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
            post(|| async { Json(receipt("draft")) }),
        )
        .route(
            "/v1/tasks/:id/trigger",
            post(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    Json(json!({ "taskId": id, "status": "queued" }))
                },
            ),
        )
        .route(
            "/v1/tasks/:id",
            get(move |axum::extract::Path(id): axum::extract::Path<String>| {
                let task_statuses = Arc::clone(&task_statuses);
                let missing_tasks = Arc::clone(&missing_tasks);
                let unavailable_tasks = Arc::clone(&unavailable_tasks);
                let forbidden_tasks = Arc::clone(&forbidden_tasks);
                let task_read_delays = Arc::clone(&task_read_delays);
                let task_reads_in_flight = Arc::clone(&task_reads_in_flight);
                let task_reads_max_in_flight = Arc::clone(&task_reads_max_in_flight);
                let task_input = Arc::clone(&task_input);
                let artifact = Arc::clone(&task_read_artifact);
                let rejected_request_ids = Arc::clone(&rejected_request_ids);
                let released_claims = Arc::clone(&released_claims);
                let task_settled = Arc::clone(&task_settled);
                let task_links = Arc::clone(&task_links);
                let task_terminal_at_ms = Arc::clone(&task_terminal_at_ms);
                let task_archived_at_ms = Arc::clone(&task_archived_at_ms);
                let fleet_tasks = Arc::clone(&task_read_fleet_tasks);
                async move {
                    let _in_flight =
                        ReadInFlight::enter(task_reads_in_flight, task_reads_max_in_flight);
                    let delay = task_read_delays.lock().unwrap().get(&id).copied();
                    sleep_if_set(delay).await;
                    if forbidden_tasks.lock().unwrap().contains(&id) {
                        return (
                            StatusCode::FORBIDDEN,
                            Json(json!({
                                "error": "Forbidden",
                                "message": "the owner or admin tier is required for Task management",
                                "requiredTier": "owner",
                                "currentTier": "worker",
                            })),
                        )
                            .into_response();
                    }
                    if unavailable_tasks.lock().unwrap().contains(&id) {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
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
                        .unwrap_or_else(|| "running".to_string());
                    let mut read = task_read(&status, claim());
                    read["task"]["id"] = json!(id);
                    read["task"]["rootTaskId"] = json!(id);
                    if let Some(summary) = fleet_tasks
                        .lock()
                        .unwrap()
                        .as_ref()
                        .and_then(|tasks| {
                            tasks
                                .iter()
                                .find(|task| task["id"].as_str() == Some(id.as_str()))
                        })
                    {
                        read["task"]["task"]["spaceId"] = summary["spaceId"].clone();
                        read["task"]["updatedAtMs"] = summary["updatedAtMs"].clone();
                    }
                    // An idle Task in this stub always has a usable live control channel.
                    read["task"]["controlAvailable"] = json!(status == "idle");
                    if let Some(request_id) = rejected_request_ids.lock().unwrap().get(&id) {
                        read["task"]["lastRejectedRequestId"] = json!(request_id);
                    }
                    if released_claims.lock().unwrap().contains(&id) {
                        read["task"]["claimReleasedAtMs"] = json!(999);
                    }
                    if let Some(settled) = task_settled.lock().unwrap().get(&id).copied() {
                        read["task"]["rounds"]["settled"] = json!(settled);
                        read["task"]["rounds"]["observed"] = json!(settled.max(2));
                    }
                    if let Some(terminal) = task_terminal_at_ms.lock().unwrap().get(&id).copied() {
                        read["task"]["terminalAtMs"] = json!(terminal);
                    }
                    if let Some(archived) = task_archived_at_ms.lock().unwrap().get(&id).copied() {
                        read["task"]["archivedAtMs"] = json!(archived);
                    }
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
                    if let Some(links) = task_links.lock().unwrap().clone() {
                        read["task"]["deliverable"]["links"] = json!(links);
                    }
                    Json(read).into_response()
                }
            })
            .patch(|| async { Json(receipt("queued")) }),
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
                        let body = interrupted_body(artifact.bytes.clone(), artifact.interrupted);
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
            "/v1/tasks/:id/archive",
            get(
                move |axum::extract::Path(id): axum::extract::Path<String>| {
                    let archive = Arc::clone(&download_archive);
                    let missing_tasks = Arc::clone(&archive_missing_tasks);
                    let forbidden_tasks = Arc::clone(&archive_forbidden_tasks);
                    async move {
                        if missing_tasks.lock().unwrap().contains(&id)
                            || forbidden_tasks.lock().unwrap().contains(&id)
                        {
                            return StatusCode::NOT_FOUND.into_response();
                        }
                        let Some(archive) = archive.lock().unwrap().clone() else {
                            return StatusCode::NOT_FOUND.into_response();
                        };
                        let body = interrupted_body(archive.bytes.clone(), archive.interrupted);
                        let mut response = Response::new(body);
                        let headers = response.headers_mut();
                        headers.insert(
                            axum::http::header::CONTENT_TYPE,
                            axum::http::HeaderValue::from_static("application/octet-stream"),
                        );
                        let length = archive
                            .content_length
                            .unwrap_or(archive.bytes.len() as u64);
                        headers.insert(
                            axum::http::header::CONTENT_LENGTH,
                            axum::http::HeaderValue::from_str(&length.to_string()).unwrap(),
                        );
                        if let Some(etag) = archive.etag {
                            headers.insert(
                                axum::http::header::ETAG,
                                axum::http::HeaderValue::from_str(&etag).unwrap(),
                            );
                        }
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
                            { "seq": 2, "kind": "toolCall",
                              "data": { "status": "completed", "name": "Bash", "input": { "command": "cargo test" }, "isError": true } },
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
            post(|| async { Json(receipt("queued")) }),
        )
        .route(
            "/v1/tasks/:id/cancel",
            post(move || {
                let cancel_reply = Arc::clone(&cancel_reply);
                async move {
                    match *cancel_reply.lock().unwrap() {
                        CancelReply::Ok => Json(receipt("cancelled")).into_response(),
                        CancelReply::Forbidden => (
                            StatusCode::FORBIDDEN,
                            Json(json!({
                                "error": "Forbidden",
                                "message": "the owner or admin tier is required for Task management",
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
            "/v1/task-bundles/import",
            post(|| async {
                Json(json!({
                    "clientRefToTaskId": { "a": "R1DX502S605EFK24" },
                    "tasks": [receipt("queued")],
                    "eligibleTaskIds": ["R1DX502S605EFK24"],
                }))
            }),
        )
        .route(
            "/v1/workers",
            get(move || {
                let workers = Arc::clone(&workers);
                async move {
                    match workers.lock().unwrap().clone() {
                        Some(workers) => Json(json!({ "workers": workers })),
                        None => Json(json!({ "workers": [worker_value()] })),
                    }
                }
            }),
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
                    Json(json!({
                        "workerId": "0000000000000000",
                        "permissionTier": permission_tier,
                        "name": body.get("name").cloned().unwrap_or(Value::Null),
                        "draining": body.get("draining").cloned().unwrap_or(Value::Bool(false)),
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
                    "autoApprove": body.get("autoApprove").and_then(Value::as_bool).unwrap_or(false),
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
            "/v1/schedules",
            get(|| async {
                Json(json!({
                    "schedules": [schedule_value("ABCDEFGHJKMNPQRS", "Nightly")]
                }))
            })
            .post(|Json(body): Json<Value>| async move {
                let name = body["name"].as_str().unwrap_or("Nightly");
                Json(schedule_value("ABCDEFGHJKMNPQRS", name))
            }),
        )
        .route(
            "/v1/schedules/:id",
            get(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                Json(schedule_value(&id, "Nightly"))
            })
            .patch(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 Json(body): Json<Value>| async move {
                    let name = body["name"].as_str().unwrap_or("Nightly");
                    Json(schedule_value(&id, name))
                },
            )
            .delete(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    Json(json!({ "id": id, "removed": true }))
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
            "/v1/settings/runtime",
            get(|| async { Json(runtime_settings_stub()) }).patch(
                |Json(body): Json<Value>| async move {
                    let mut settings = runtime_settings_stub();
                    for (field, value) in [
                        ("archiveRetentionDays", body.get("archiveRetentionDays")),
                        ("mcpMode", body.get("mcpMode")),
                        ("mcpAllowAdminToken", body.get("mcpAllowAdminToken")),
                        ("mcpOAuthAllowedSubjects", body.get("mcpOAuthAllowedSubjects")),
                        ("mcpOAuthAllowedEmails", body.get("mcpOAuthAllowedEmails")),
                    ] {
                        let Some(value) = value else { continue };
                        if value.is_null() {
                            settings[field]["value"] = settings[field]["default"].clone();
                            settings[field]["source"] = json!("default");
                        } else {
                            settings[field]["value"] = value.clone();
                            settings[field]["source"] = json!("override");
                        }
                    }
                    Json(settings)
                },
            ),
        )
        .route(
            "/v1/webhook-deliveries",
            get(|| async {
                Json(json!({
                    "deliveries": [{
                        "eventId": "evt_0123456789abcdef0123456789abcdef",
                        "webhookId": "ops-alerts",
                        "eventType": "task.failed",
                        "statusCode": 200,
                        "attempts": 2,
                        "latencyMs": 15,
                        "timestampMs": 1_700_000_000_000_i64,
                        "error": null
                    }, {
                        "eventId": "evt_0123456789abcdef0123456789abcde0",
                        "webhookId": "ops-alerts",
                        "eventType": "webhook.test",
                        "statusCode": 503,
                        "attempts": 1,
                        "latencyMs": 12,
                        "timestampMs": 1_699_999_999_000_i64,
                        "error": "non-2xx response"
                    }, {
                        "eventId": "evt_0123456789abcdef0123456789abcde1",
                        "webhookId": "ops-alerts",
                        "eventType": "webhook.test",
                        "statusCode": null,
                        "attempts": 1,
                        "latencyMs": 10000,
                        "timestampMs": 1_699_999_998_000_i64,
                        "error": "timed out"
                    }]
                }))
            }),
        )
        .route(
            "/v1/webhooks/:id/test",
            post(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    Json(json!({
                        "webhookId": id,
                        "eventId": "evt_0123456789abcdef0123456789abcdef",
                        "statusCode": 500,
                        "latencyMs": 12,
                        "error": "non-2xx response"
                    }))
                },
            ),
        )
        .route(
            "/v1/webhooks",
            get(|| async {
                Json(json!({
                    "webhooks": [
                        {
                            "id": "dynamic-hook",
                            "url": "https://hooks.example.test/dynamic",
                            "events": ["task.failed"],
                            "spaceId": "general",
                            "taskId": null,
                            "workerId": null,
                            "enabled": true,
                            "hasSecret": true,
                            "hasBearerToken": false,
                            "headerNames": ["X-API-Key"],
                            "source": "dynamic",
                            "createdAtMs": 10,
                            "updatedAtMs": 20
                        },
                        {
                            "id": "ops-alerts",
                            "url": "http://127.0.0.1:9000/hook",
                            "events": ["task.failed"],
                            "spaceId": null,
                            "taskId": null,
                            "workerId": null,
                            "enabled": false,
                            "hasSecret": false,
                            "hasBearerToken": true,
                            "headerNames": [],
                            "source": "static",
                            "createdAtMs": null,
                            "updatedAtMs": null
                        }
                    ]
                }))
            })
            .post(|Json(body): Json<Value>| async move {
                let has_secret = body.get("secret").is_some_and(|value| !value.is_null());
                let has_bearer = body
                    .get("bearerToken")
                    .is_some_and(|value| !value.is_null());
                let header_names = webhook_header_names(&body);
                (
                    StatusCode::CREATED,
                    Json(json!({
                        "id": body["id"],
                        "url": body["url"],
                        "events": body["events"],
                        "spaceId": body.get("spaceId").cloned().unwrap_or(Value::Null),
                        "taskId": body.get("taskId").cloned().unwrap_or(Value::Null),
                        "workerId": body.get("workerId").cloned().unwrap_or(Value::Null),
                        "enabled": body["enabled"],
                        "hasSecret": has_secret,
                        "hasBearerToken": has_bearer,
                        "headerNames": header_names,
                        "source": "dynamic",
                        "createdAtMs": 10,
                        "updatedAtMs": 10
                    })),
                )
            }),
        )
        .route(
            "/v1/webhooks/:id",
            get(|axum::extract::Path(id): axum::extract::Path<String>| async move {
                Json(json!({
                    "id": id,
                    "url": "https://hooks.example.test/dynamic",
                    "events": ["task.failed"],
                    "spaceId": "general",
                    "taskId": null,
                    "workerId": null,
                    "enabled": true,
                    "hasSecret": true,
                    "hasBearerToken": false,
                    "headerNames": ["X-API-Key"],
                    "source": "dynamic",
                    "createdAtMs": 10,
                    "updatedAtMs": 20
                }))
            })
            .patch(
                |axum::extract::Path(id): axum::extract::Path<String>,
                 Json(body): Json<Value>| async move {
                    let has_secret = body
                        .get("secret")
                        .is_none_or(|value| !value.is_null());
                    let has_bearer = body
                        .get("bearerToken")
                        .is_some_and(|value| !value.is_null());
                    let header_names = if body.get("headers").is_some()
                        || body.get("headersPatch").is_some()
                    {
                        webhook_header_names(&body)
                    } else {
                        vec!["X-API-Key".to_owned()]
                    };
                    Json(json!({
                        "id": id,
                        "url": body
                            .get("url")
                            .cloned()
                            .unwrap_or_else(|| json!("https://hooks.example.test/dynamic")),
                        "events": body
                            .get("events")
                            .cloned()
                            .unwrap_or_else(|| json!(["task.failed"])),
                        "spaceId": body.get("spaceId").cloned().unwrap_or(Value::Null),
                        "taskId": body.get("taskId").cloned().unwrap_or(Value::Null),
                        "workerId": body.get("workerId").cloned().unwrap_or(Value::Null),
                        "enabled": body.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                        "hasSecret": has_secret,
                        "hasBearerToken": has_bearer,
                        "headerNames": header_names,
                        "source": "dynamic",
                        "createdAtMs": 10,
                        "updatedAtMs": 30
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
            "/v1/event-subscriptions",
            get(|| async {
                Json(json!({
                    "subscriptions": [{
                        "id": "sub_0123456789abcdef0123456789abcdef",
                        "principalKind": "admin",
                        "principalId": "adm_1",
                        "eventName": "task.failed",
                        "filter": { "spaceId": "general" },
                        "callbackUrl": "https://hooks.example.test/mcp",
                        "expiresAtMs": 1_700_000_000_000_i64,
                        "revokedAtMs": null
                    }]
                }))
            }),
        )
        .route(
            "/v1/event-subscriptions/:id",
            axum::routing::delete(
                |axum::extract::Path(id): axum::extract::Path<String>| async move {
                    Json(json!({ "id": id, "removed": true }))
                },
            ),
        )
        .route(
            "/v1/events",
            get({
                let event_frames = Arc::clone(&hub.event_frames);
                let event_delay_ms = Arc::clone(&hub.event_delay_ms);
                let event_status = Arc::clone(&hub.event_status);
                move |axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>| {
                    let event_frames = Arc::clone(&event_frames);
                    let event_delay_ms = Arc::clone(&event_delay_ms);
                    let event_status = Arc::clone(&event_status);
                    async move {
                        let delay = event_delay_ms.lock().unwrap().unwrap_or(0);
                        if delay > 0 {
                            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                        }
                        if let Some(status) = *event_status.lock().unwrap() {
                            let status = StatusCode::from_u16(status).unwrap();
                            return (status, Json(json!({
                                "error": if status == StatusCode::UNAUTHORIZED { "Unauthorized" } else { "Forbidden" },
                                "message": "event stream unavailable"
                            }))).into_response();
                        }
                        let frames = event_frames.lock().unwrap().clone();
                        events_response(frames, &query).into_response()
                    }
                }
            }),
        )
        .layer(axum::middleware::from_fn_with_state(hub, capture))
}

fn webhook_header_names(body: &Value) -> Vec<String> {
    let mut names: Vec<String> = body
        .get("headers")
        .and_then(Value::as_object)
        .map(|headers| headers.keys().cloned().collect())
        .unwrap_or_default();
    if let Some(patch) = body.get("headersPatch").and_then(Value::as_object) {
        if let Some(set) = patch.get("set").and_then(Value::as_object) {
            names.extend(set.keys().cloned());
        }
        if let Some(clear) = patch.get("clear").and_then(Value::as_array) {
            let cleared: Vec<String> = clear
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_ascii_lowercase)
                .collect();
            names.retain(|name| !cleared.contains(&name.to_ascii_lowercase()));
        }
    }
    names.sort();
    names.dedup();
    names
}

fn receipt(status: &str) -> Value {
    json!({"id":"R1DX502S605EFK24","status":status,"ownerWorkerId":"0000000000000000"})
}

fn prompt_name(id: &str) -> String {
    if id == "hub" {
        "myrlet".to_owned()
    } else if let Some((_, value)) = id.split_once(':') {
        value.to_owned()
    } else {
        id.to_owned()
    }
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
    super::local::run_with_env_map_stdin(args, &env, None).await
}

pub(crate) async fn run_with_stdin(
    args: &[&str],
    url: &str,
    stdin: &str,
) -> (ExitCode, String, String) {
    let mut env = HashMap::new();
    env.insert("MYRLET_HUB_URL".to_string(), url.to_string());
    env.insert("MYRLET_ADMIN_TOKEN".to_string(), "admin-token".to_string());
    super::local::run_with_env_map_stdin(args, &env, Some(stdin)).await
}

pub(crate) async fn ok(args: &[&str], url: &str) -> (String, String) {
    let (code, out, err) = run(args, Some(url), Some("admin-token")).await;
    assert_eq!(code, ExitCode::SUCCESS, "stderr: {err}");
    (out, err)
}

pub(crate) async fn ok_err(args: &[&str], url: &str) -> (ExitCode, String, String) {
    run(args, Some(url), Some("admin-token")).await
}
