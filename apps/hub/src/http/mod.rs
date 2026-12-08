//! Hub HTTP router, ingress bounds, and the auth-before-body JSON reader.

use std::future::Future;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::Router;
use futures::StreamExt;
use myrlet_protocol::{WorkerId, CONNECTION_ID_HEADER};
use serde::de::DeserializeOwned;

use crate::config::REQUEST_TIMEOUT_MS;
use crate::error::{truncate_message, ApiError};
use crate::state::HubState;

pub mod allow;
pub mod auth;
pub mod capabilities;
pub mod context;
pub mod control;
pub mod events;
pub mod ids;
pub mod query;
pub mod reports;
pub mod settings;
pub mod spaces;
pub mod stats;
pub mod tasks;
pub mod ui;
pub mod workers;

/// Upper bound of an accepted `Idempotency-Key` or `Myrlet-Connection-Id` value.
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 200;
const IDEMPOTENCY_KEY_HEADER: &str = "Idempotency-Key";

/// Build the complete V1 Hub router from the shared state.
pub fn build_router(state: HubState) -> Router {
    Router::new()
        .route("/health", get(workers::health))
        .route("/v1/health", get(workers::health))
        .route("/v1/pair", post(workers::pair_worker))
        .route(
            "/v1/auth/device-requests",
            post(auth::create_device_request),
        )
        .route("/v1/auth/device-token", post(auth::device_token))
        .route("/v1/auth/web/login", post(auth::web_login))
        .route("/v1/auth/web/logout", post(auth::web_logout))
        .route("/v1/admin/device-requests", get(auth::list_device_requests))
        .route(
            "/v1/admin/device-requests/:request_id/approve",
            post(auth::approve_device_request),
        )
        .route(
            "/v1/admin/device-requests/:request_id/deny",
            post(auth::deny_device_request),
        )
        .route("/v1/admin/credentials", get(auth::list_credentials))
        .route(
            "/v1/admin/credentials/:credential_id",
            delete(auth::revoke_credential),
        )
        .route("/v1/admin/web-token/rotate", post(auth::rotate_web_token))
        .route("/v1/snapshot", get(events::snapshot))
        .route("/v1/stats", get(stats::stats))
        .route("/v1/events", get(events::events))
        .route("/v1/tasks", get(tasks::list_tasks).post(tasks::create_task))
        .route("/v1/tasks/drafts", post(tasks::create_draft))
        .route(
            "/v1/tasks/:id",
            get(tasks::get_task).post(tasks::update_task),
        )
        .route("/v1/tasks/:id/tree", get(tasks::get_task_tree))
        .route("/v1/tasks/:id/trigger", post(tasks::trigger_task))
        .route("/v1/tasks/:id/cancel", post(tasks::cancel_task))
        .route("/v1/tasks/:id/finish", post(tasks::finish_task))
        .route("/v1/tasks/:id/owner", post(tasks::take_ownership))
        .route("/v1/tasks/:id/control", post(control::task_control))
        .route("/v1/tasks/:id/eligibility", get(tasks::task_eligibility))
        .route("/v1/tasks/:id/activity", get(tasks::task_activity))
        .route("/v1/tasks/:id/archive", get(tasks::task_archive))
        .route(
            "/v1/tasks/:id/deliverable/artifacts/:artifact_id",
            get(tasks::task_artifact),
        )
        .route("/v1/task-bundles/import", post(tasks::import_bundle))
        .route(
            "/v1/capabilities",
            get(capabilities::list_capabilities).post(capabilities::add_capability),
        )
        .route(
            "/v1/capabilities/:name",
            delete(capabilities::remove_capability),
        )
        .route("/v1/prompts", get(context::list_prompts))
        .route(
            "/v1/prompts/:id",
            get(context::get_prompt)
                .put(context::put_prompt)
                .delete(context::delete_prompt),
        )
        .route(
            "/v1/spaces",
            get(spaces::list_spaces).post(spaces::create_space),
        )
        .route(
            "/v1/spaces/:id",
            get(spaces::get_space)
                .patch(spaces::update_space)
                .delete(spaces::remove_space),
        )
        .route(
            "/v1/enrollment-codes",
            post(workers::create_enrollment_code),
        )
        .route("/v1/workers", get(workers::list_workers))
        .route("/v1/workers/connect", get(crate::ws::connect_worker))
        .route("/v1/workers/claim", post(workers::claim_task))
        .route("/v1/worker/metrics", post(workers::report_metrics))
        .route(
            "/v1/workers/:id/metrics/history",
            get(workers::worker_metrics_history),
        )
        .route(
            "/v1/workers/:id",
            get(workers::get_worker).patch(workers::update_worker),
        )
        .route("/v1/workers/:id/rotate", post(workers::rotate_worker))
        .route("/v1/workers/:id/revoke", post(workers::revoke_worker))
        .route("/v1/workers/:id/approve", post(workers::approve_worker))
        .route(
            "/v1/settings/security-trust",
            get(settings::read_settings).patch(settings::update_settings),
        )
        .route(
            "/v1/worker/tasks/:task_id/progress",
            post(reports::report_progress),
        )
        .route(
            "/v1/worker/tasks/:task_id/finish",
            post(reports::report_finish),
        )
        .route(
            "/v1/worker/tasks/:task_id/result",
            get(reports::read_result).post(reports::report_result),
        )
        .route(
            "/v1/worker/tasks/:task_id/activity",
            post(reports::report_activity),
        )
        .route(
            "/v1/worker/tasks/:task_id/archive/chunks",
            post(reports::report_archive_chunk),
        )
        .route(
            "/v1/worker/tasks/:task_id/archive/finalize",
            post(reports::report_archive_finalize),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id",
            put(reports::register_artifact).delete(reports::delete_artifact),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id/chunks",
            post(reports::report_artifact_chunk),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id/finalize",
            post(reports::finalize_artifact),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/links/:link_id",
            put(reports::register_link).delete(reports::delete_link),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            auth::same_origin_guard,
        ))
        .method_not_allowed_fallback(|uri: Uri| async move {
            let mut response = ApiError::method_not_allowed().into_response();
            if let Some(allow) = allow::allowed_methods(uri.path()) {
                response
                    .headers_mut()
                    .insert(header::ALLOW, HeaderValue::from_static(allow));
            }
            response
        })
        .fallback(ui::serve_ui)
        .with_state(state)
}

/// Authenticate a Task command and read its required `Idempotency-Key`.
///
/// Task coordination is available to the Admin principal and to an `owner`-tier Worker
/// credential; a `worker`-tier credential receives `403`. The returned identity is the
/// coordination credential (`None` for Admin), rechecked at the Store write boundary.
pub(crate) async fn authorize_command(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<(String, Option<myrlet_store::access::CoordinationCredential>), ApiError> {
    let credential = coordination_credential(state, headers).await?;
    Ok((idempotency_key(headers)?, credential))
}

/// Authenticate a Task coordination caller (Admin or `owner`-tier Worker) without an
/// `Idempotency-Key`: the identity is rechecked at the Store boundary.
pub(crate) async fn coordination_credential(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<Option<myrlet_store::access::CoordinationCredential>, ApiError> {
    let caller = crate::auth::require_global_reader(state, headers).await?;
    caller
        .worker_id()
        .map(|worker_id| {
            let bearer = crate::auth::extract_bearer(headers).ok_or_else(ApiError::unauthorized)?;
            Ok::<_, ApiError>(myrlet_store::access::CoordinationCredential::new(
                worker_id.clone(),
                bearer,
            ))
        })
        .transpose()
}

fn idempotency_key(headers: &HeaderMap) -> Result<String, ApiError> {
    let value = header_text(headers, "idempotency-key");
    if value.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(header_too_long(IDEMPOTENCY_KEY_HEADER));
    }
    if value.is_empty() {
        return Err(ApiError::bad_request(
            "a non-empty Idempotency-Key header is required",
        ));
    }
    Ok(value.to_owned())
}

/// Read the `Myrlet-Connection-Id` header a Worker HTTP write must carry.
pub(crate) fn connection_id(headers: &HeaderMap) -> Result<String, ApiError> {
    let value = header_text(headers, CONNECTION_ID_HEADER);
    if value.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(header_too_long(CONNECTION_ID_HEADER));
    }
    if value.is_empty() {
        return Err(ApiError::missing_connection_id());
    }
    Ok(value.to_owned())
}

/// One bounded header value, naming the header and its byte limit.
fn header_too_long(name: &str) -> ApiError {
    ApiError::bad_request(format!(
        "{name} must be at most {MAX_IDEMPOTENCY_KEY_BYTES} bytes"
    ))
}

/// Read one trim-oriented text header; absent or non-UTF-8 values read as empty.
fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .trim()
}

/// Run one Worker HTTP write's Store mutation under the per-Worker connection fence.
///
/// The fence is the same lock `HubState::register_connection` takes, so this check and the
/// mutation it guards are ordered atomically against a newer connection installing itself:
/// a request that passed an earlier, unfenced check cannot commit after it was superseded.
/// The caller must have read and decoded its request body **before** calling this, so the
/// fence never covers body reading.
pub(crate) async fn fenced_write<T, F, Fut>(
    state: &HubState,
    worker_id: &WorkerId,
    presented_connection_id: &str,
    mutate: F,
) -> Result<T, ApiError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, ApiError>>,
{
    state
        .fenced(worker_id, presented_connection_id, mutate)
        .await
        .unwrap_or_else(|| Err(ApiError::superseded_connection()))
}

/// Buffer and decode one bounded JSON body. Callers authenticate **before** calling this.
pub(crate) async fn read_bounded_json<T: DeserializeOwned>(
    body: Body,
    max_bytes: usize,
) -> Result<T, ApiError> {
    let mut stream = body.into_data_stream();
    let mut buffer = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk =
            chunk.map_err(|_| ApiError::bad_request("the request body could not be read"))?;
        if buffer.len() + chunk.len() > max_bytes {
            return Err(ApiError::payload_too_large());
        }
        buffer.extend_from_slice(&chunk);
    }
    match serde_json::from_slice(&buffer) {
        Ok(value) => Ok(value),
        Err(error) => {
            let message = error.to_string();
            let mut api = ApiError::bad_request(format!(
                "the request body is not valid JSON: {}",
                truncate_message(&message)
            ));
            // serde names the offending key for an unknown or missing field; other decode
            // failures (for example a wrong type) carry no path without serde_path_to_error,
            // which the Hub deliberately does not use.
            if let Some(field) = serde_field_name(&message) {
                api = api.with_field(field);
            }
            Err(api)
        }
    }
}

/// The body field serde names in an `unknown field` or `missing field` message.
fn serde_field_name(message: &str) -> Option<String> {
    for marker in ["unknown field `", "missing field `"] {
        let Some(rest) = message.split(marker).nth(1) else {
            continue;
        };
        if let Some((name, _)) = rest.split_once('`') {
            return Some(name.to_string());
        }
    }
    None
}

/// Run one bounded command under a concurrency permit and the request timeout.
pub(crate) async fn run_bounded<T>(
    state: HubState,
    command: impl Future<Output = Result<T, ApiError>>,
) -> Result<T, ApiError> {
    if state.is_shutting_down() {
        return Err(ApiError::service_unavailable());
    }
    let permit = state
        .command_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::service_unavailable())?;
    let timeout = Duration::from_millis(REQUEST_TIMEOUT_MS);
    let outcome = tokio::time::timeout(timeout, command).await;
    drop(permit);
    outcome.map_err(|_| ApiError::request_timeout())?
}

/// One prepared large download: the verified bytes and their response headers.
pub(crate) struct Download {
    pub(crate) bytes: Vec<u8>,
    pub(crate) headers: HeaderMap,
}

/// Run one large download under its own concurrency permit and the request timeout.
///
/// Archive and Artifact responses may buffer up to the fixed 128 MiB bounds, so they use
/// the smaller download pool instead of occupying the general command pool. The 30 s bound
/// covers **response preparation** (the Store load plus decompression, hashing, and file
/// reads); it does not cover streaming the prepared body, which is bounded by holding the
/// permit for the body's lifetime (see [`download_response`]).
///
/// The preparation future runs in its own task. If the timeout fires while a blocking
/// Store read is still running, Tokio cannot cancel that closure, so the detached task
/// keeps the permit until the work actually finishes; capacity is never released while
/// timed-out work still consumes memory or CPU.
pub(crate) async fn run_download<T, F>(
    state: HubState,
    download: F,
) -> Result<(T, tokio::sync::OwnedSemaphorePermit), ApiError>
where
    T: Send + 'static,
    F: Future<Output = Result<T, ApiError>> + Send + 'static,
{
    run_download_with_limit(state, Duration::from_millis(REQUEST_TIMEOUT_MS), download).await
}

/// [`run_download`] with an explicit preparation bound, so tests need not wait 30 s.
pub(crate) async fn run_download_with_limit<T, F>(
    state: HubState,
    timeout: Duration,
    download: F,
) -> Result<(T, tokio::sync::OwnedSemaphorePermit), ApiError>
where
    T: Send + 'static,
    F: Future<Output = Result<T, ApiError>> + Send + 'static,
{
    if state.is_shutting_down() {
        return Err(ApiError::service_unavailable());
    }
    let permit = state
        .download_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::service_unavailable())?;
    // The task owns the permit. Dropping the JoinHandle on timeout does not stop the task,
    // so a still-running blocking read continues to hold capacity until it exits.
    let task = tokio::spawn(async move {
        let result = download.await;
        (result, permit)
    });
    match tokio::time::timeout(timeout, task).await {
        Ok(Ok((Ok(value), permit))) => Ok((value, permit)),
        Ok(Ok((Err(error), _permit))) => Err(error),
        Ok(Err(_join_error)) => Err(ApiError::internal()),
        Err(_) => Err(ApiError::request_timeout()),
    }
}

/// Build the streaming response for one prepared download.
///
/// The permit is held by the stream until the final chunk has been handed to Hyper, so the
/// pool bounds the buffered bytes that slow clients keep alive, not just preparation. The
/// body is yielded in 64 KiB chunks: Hyper applies backpressure between frames, so at most
/// one small chunk can remain buffered after the permit is released.
pub(crate) fn download_response(
    download: Download,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Response {
    const CHUNK: usize = 64 * 1024;
    let bytes = download.bytes;
    let stream = futures::stream::unfold(
        (bytes, 0usize, permit),
        |(bytes, offset, permit)| async move {
            if offset >= bytes.len() {
                return None;
            }
            let end = (offset + CHUNK).min(bytes.len());
            let chunk = bytes[offset..end].to_vec();
            Some((
                Ok::<_, std::convert::Infallible>(chunk),
                (bytes, end, permit),
            ))
        },
    );
    let mut response = Response::new(Body::from_stream(stream));
    *response.headers_mut() = download.headers;
    response
}

/// Read one bounded JSON body and run it as a command under [`run_bounded`].
///
/// The caller must authenticate **before** calling this, so an unauthenticated request
/// never reaches the body reader; keeping both steps together makes that ordering the only
/// shape the handlers can write.
pub(crate) async fn run_command<Req, Out, F, Fut>(
    state: HubState,
    body: Body,
    max_bytes: usize,
    command: F,
) -> Result<Out, ApiError>
where
    Req: DeserializeOwned,
    F: FnOnce(Req) -> Fut,
    Fut: Future<Output = Result<Out, ApiError>>,
{
    run_bounded(state, async move {
        let request: Req = read_bounded_json(body, max_bytes).await?;
        command(request).await
    })
    .await
}

#[cfg(test)]
mod tests;
