//! Hub HTTP router, ingress bounds, and the auth-before-body JSON reader.

use std::future::Future;
use std::time::Duration;

use axum::body::Body;
use axum::http::HeaderMap;
use axum::response::Response;
use futures::{Stream, StreamExt};
use protocol::{WorkerId, CONNECTION_ID_HEADER};

use crate::config::REQUEST_TIMEOUT_MS;
use crate::error::ApiError;
use crate::state::HubState;

pub mod auth;
mod body;
pub mod capabilities;
pub mod chat;
pub mod context;
pub mod control;
pub mod documents;
pub mod downloads;
pub mod event_subscriptions;
pub mod events;
pub(crate) mod freshness;
pub mod ids;
pub mod inbox;
pub mod mcp;
pub mod prometheus;
pub mod query;
pub mod reports;
pub mod roles;
mod routes;
pub mod schedules;
pub mod settings;
pub mod spaces;
pub mod stats;
pub mod tasks;
pub mod ui;
mod uploads;
pub mod usage_stats;
pub mod webhooks;
pub mod workers;

/// Upper bound of an accepted `Idempotency-Key` or `Myrlet-Connection-Id` value.
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 200;
const IDEMPOTENCY_KEY_HEADER: &str = "Idempotency-Key";

pub(crate) use body::{
    decode_json, read_bounded, read_bounded_json, read_optional_bounded_json, run_command,
};
pub use routes::build_router;

/// Authenticate a Task command and read its required `Idempotency-Key`.
///
/// Task management writes are available to the Admin principal and to an `owner`-tier Worker
/// credential; a `worker`-tier credential receives `403`. The returned identity is the
/// explicit coordinator, rechecked at the Store write boundary.
pub(crate) async fn authorize_command(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<(String, store::access::Coordinator), ApiError> {
    let credential = task_write_credential(state, headers).await?;
    Ok((idempotency_key(headers)?, credential))
}

/// Authenticate a Task management caller (Admin or `owner`-tier Worker) without an
/// `Idempotency-Key`: the identity is rechecked at the Store boundary.
pub(crate) async fn task_write_credential(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<store::access::Coordinator, ApiError> {
    let caller = crate::auth::require_global_writer(state, headers).await?;
    caller_proof(caller, headers)
}

/// Authenticate a live control caller: Admin or any active Worker credential.
///
/// A `worker`-tier credential is admitted here and checked at the Store boundary against
/// Task ownership and the Space `collaborate` grant. The credential is rechecked there.
pub(crate) async fn control_credential(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<store::access::Coordinator, ApiError> {
    let caller = crate::auth::authenticate(state, headers).await?;
    reject_readonly(&caller)?;
    caller_proof(caller, headers)
}

/// Refuse any write from a readonly API/CLI credential with a tier denial.
pub(crate) fn reject_readonly(caller: &crate::auth::Caller) -> Result<(), ApiError> {
    if caller.is_readonly() {
        return Err(ApiError::forbidden(
            "the owner or admin tier is required for this write",
            caller.tier_label(),
            "owner",
        ));
    }
    Ok(())
}

fn caller_proof(
    caller: crate::auth::Caller,
    headers: &HeaderMap,
) -> Result<store::access::Coordinator, ApiError> {
    match caller {
        crate::auth::Caller::Api(api) => Ok(store::access::Coordinator::admin_scope(
            api.credential.idempotency_scope()?,
        )),
        crate::auth::Caller::Worker { worker_id, .. } => {
            let bearer = crate::auth::extract_bearer(headers).ok_or_else(ApiError::unauthorized)?;
            Ok(store::access::Coordinator::worker(worker_id, bearer))
        }
    }
}

fn idempotency_key(headers: &HeaderMap) -> Result<String, ApiError> {
    bounded_write_header(headers, IDEMPOTENCY_KEY_HEADER, || {
        ApiError::bad_request("a non-empty Idempotency-Key header is required")
    })
}

/// Read the `Myrlet-Connection-Id` header a Worker HTTP write must carry.
pub(crate) fn connection_id(headers: &HeaderMap) -> Result<String, ApiError> {
    bounded_write_header(
        headers,
        CONNECTION_ID_HEADER,
        ApiError::missing_connection_id,
    )
}

fn bounded_write_header(
    headers: &HeaderMap,
    name: &str,
    missing: impl FnOnce() -> ApiError,
) -> Result<String, ApiError> {
    let value = headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .trim();
    if value.is_empty() {
        return Err(missing());
    }
    if value.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(ApiError::bad_request(format!(
            "{name} must be at most {MAX_IDEMPOTENCY_KEY_BYTES} bytes"
        )));
    }
    Ok(value.to_owned())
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
    presented_connection_id: Option<&str>,
    mutate: F,
) -> Result<T, ApiError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, ApiError>>,
{
    match presented_connection_id {
        Some(presented) => state
            .fenced(worker_id, presented, mutate)
            .await
            .unwrap_or_else(|| Err(ApiError::superseded_connection())),
        None => {
            // Direct pull-Worker HTTP mode: no live WSS session is installed, so there is
            // no superseded connection to fence. Hold the per-Worker fence across the
            // mutation and re-check that no connection appeared after the early check.
            let fence = state.fence(worker_id).await;
            if state.current_connection(worker_id).is_some() {
                return Err(ApiError::superseded_connection());
            }
            let result = mutate().await;
            drop(fence);
            result
        }
    }
}

/// Take one ingress permit unless the Hub is shutting down.
fn acquire_ingress_permit(
    state: &HubState,
    permits: &std::sync::Arc<tokio::sync::Semaphore>,
) -> Result<tokio::sync::OwnedSemaphorePermit, ApiError> {
    if state.is_shutting_down() {
        return Err(ApiError::service_unavailable());
    }
    permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::service_unavailable())
}

/// Keep one owned permit alive until the wrapped streaming response body is dropped.
pub(crate) fn hold_stream_permit<S>(
    stream: S,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> impl Stream<Item = S::Item>
where
    S: Stream,
{
    async_stream::stream! {
        let _permit = permit;
        let mut stream = Box::pin(stream);
        while let Some(item) = stream.next().await {
            yield item;
        }
    }
}

/// Limit concurrent large JSON reads through the last body chunk. Store work that is
/// already running synchronously cannot be interrupted by the preparation timeout.
async fn read_page(
    state: &HubState,
    read: impl Future<Output = Result<Response, ApiError>>,
) -> Result<Response, ApiError> {
    let permit = acquire_ingress_permit(state, &state.read_permits)?;
    let response = prepare_response(state, read).await?;
    Ok(response_with_permit(response, permit))
}

/// Run one ordinary GET command under the shared command permit and request timeout.
///
/// The permit protects Store preparation and is released before the in-memory response is
/// returned, so a slow client cannot retain shared command capacity while receiving its body.
pub(crate) async fn run_command_response(
    state: &HubState,
    command: impl Future<Output = Result<Response, ApiError>>,
) -> Result<Response, ApiError> {
    let permit = acquire_ingress_permit(state, &state.command_permits)?;
    let response = prepare_response(state, command).await;
    drop(permit);
    response
}

async fn prepare_response(
    _state: &HubState,
    response: impl Future<Output = Result<Response, ApiError>>,
) -> Result<Response, ApiError> {
    let timeout = Duration::from_millis(REQUEST_TIMEOUT_MS);
    #[cfg(test)]
    let response = async {
        let _gate = _state
            .response_test_gate
            .acquire()
            .await
            .map_err(|_| ApiError::internal())?;
        response.await
    };
    let response = tokio::time::timeout(timeout, response)
        .await
        .map_err(|_| ApiError::request_timeout())??;
    Ok(response)
}

fn response_with_permit(response: Response, permit: tokio::sync::OwnedSemaphorePermit) -> Response {
    let (parts, body) = response.into_parts();
    let stream = hold_stream_permit(body.into_data_stream(), permit);
    Response::from_parts(parts, Body::from_stream(stream))
}

/// Run one bounded command under a concurrency permit and the request timeout.
pub(crate) async fn run_bounded<T>(
    state: HubState,
    command: impl Future<Output = Result<T, ApiError>>,
) -> Result<T, ApiError> {
    let permit = acquire_ingress_permit(&state, &state.command_permits)?;
    let timeout = Duration::from_millis(REQUEST_TIMEOUT_MS);
    let outcome = tokio::time::timeout(timeout, command).await;
    drop(permit);
    outcome.map_err(|_| ApiError::request_timeout())?
}

/// One prepared large download's response body.
pub(crate) enum DownloadBody {
    /// One verified regular file streamed verbatim in 64 KiB chunks.
    File { file: std::fs::File, length: u64 },
    /// One verified compressed archive file, decompressed while streaming to the client.
    Archive(store::ArchiveFile),
}

/// One prepared large download: the body and its response headers.
pub(crate) struct Download {
    pub(crate) body: DownloadBody,
    pub(crate) headers: HeaderMap,
}

/// Run one large download under its own concurrency permit and the request timeout.
///
/// Archive and Artifact downloads may verify up to the fixed 128 MiB bounds, so they use the
/// smaller download pool instead of occupying the general command pool. The 30 s bound covers
/// **response preparation** (the Store load plus decompression, hashing, and file reads); it
/// does not cover streaming the prepared body, which is bounded by holding the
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
    let permits = state.download_permits.clone();
    run_transfer_with_limit(state, permits, timeout, download).await
}

/// Run one binary upload under its dedicated concurrency permit and the upload timeout.
pub(crate) async fn run_upload<T, F>(
    state: HubState,
    upload: F,
) -> Result<(T, tokio::sync::OwnedSemaphorePermit), ApiError>
where
    T: Send + 'static,
    F: Future<Output = Result<T, ApiError>> + Send + 'static,
{
    let permits = state.upload_permits.clone();
    run_transfer_with_limit(state, permits, protocol::UPLOAD_TIMEOUT, upload).await
}

async fn run_transfer_with_limit<T, F>(
    state: HubState,
    permits: std::sync::Arc<tokio::sync::Semaphore>,
    timeout: Duration,
    transfer: F,
) -> Result<(T, tokio::sync::OwnedSemaphorePermit), ApiError>
where
    T: Send + 'static,
    F: Future<Output = Result<T, ApiError>> + Send + 'static,
{
    let permit = acquire_ingress_permit(&state, &permits)?;
    // The task owns the permit. Dropping the JoinHandle on timeout does not stop the task,
    // so a still-running blocking read continues to hold capacity until it exits.
    let task = tokio::spawn(async move {
        let result = transfer.await;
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
    let Download { body, headers } = download;
    let mut response = match body {
        DownloadBody::File { file, length } => {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(4);
            tokio::task::spawn_blocking(move || {
                use std::io::{ErrorKind, Read};
                let mut file = file;
                let mut remaining = length;
                let mut buffer = [0u8; CHUNK];
                while remaining > 0 {
                    let limit = usize::try_from(remaining.min(CHUNK as u64)).unwrap_or(CHUNK);
                    match file.read(&mut buffer[..limit]) {
                        Ok(0) => {
                            let _ = tx.blocking_send(Err(std::io::Error::new(
                                ErrorKind::UnexpectedEof,
                                "stored file ended before its declared length",
                            )));
                            return;
                        }
                        Ok(read) => {
                            remaining -= read as u64;
                            if tx.blocking_send(Ok(buffer[..read].to_vec())).is_err() {
                                return;
                            }
                        }
                        Err(error) => {
                            let _ = tx.blocking_send(Err(error));
                            return;
                        }
                    }
                }
            });
            streamed_download(rx, permit)
        }
        DownloadBody::Archive(archive) => {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Vec<u8>, std::io::Error>>(4);
            let raw_length = archive.raw_length;
            let file = archive.file;
            tokio::task::spawn_blocking(move || {
                use flate2::read::GzDecoder;
                use std::io::{BufReader, Read};
                let mut decoder = GzDecoder::new(BufReader::new(file));
                let mut buffer = [0u8; CHUNK];
                let mut total = 0u64;
                loop {
                    match decoder.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => {
                            total = total.saturating_add(read as u64);
                            if total > raw_length {
                                let _ = tx.blocking_send(Err(std::io::Error::other(
                                    "stored archive expanded beyond its declared length",
                                )));
                                return;
                            }
                            if tx.blocking_send(Ok(buffer[..read].to_vec())).is_err() {
                                return;
                            }
                        }
                        Err(error) => {
                            let _ = tx.blocking_send(Err(error));
                            return;
                        }
                    }
                }
                if total != raw_length {
                    let _ = tx.blocking_send(Err(std::io::Error::other(
                        "stored archive length changed while streaming",
                    )));
                }
            });
            streamed_download(rx, permit)
        }
    };
    *response.headers_mut() = headers;
    response
}

fn streamed_download(
    mut rx: tokio::sync::mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Response {
    let stream = async_stream::stream! {
        let _permit = permit;
        while let Some(item) = rx.recv().await {
            match item {
                Ok(chunk) => yield Ok::<Vec<u8>, std::io::Error>(chunk),
                Err(error) => {
                    yield Err(error);
                    break;
                }
            }
        }
    };
    Response::new(Body::from_stream(stream))
}

#[cfg(test)]
mod tests;

#[test]
fn write_headers_check_the_trimmed_value_and_keep_distinct_empty_errors() {
    let mut headers = HeaderMap::new();
    for name in [IDEMPOTENCY_KEY_HEADER, CONNECTION_ID_HEADER] {
        headers.insert(name, "  ".parse().unwrap());
    }
    assert_eq!(idempotency_key(&headers).unwrap_err().code(), "BadRequest");
    assert_eq!(connection_id(&headers).unwrap_err().code(), "StaleWrite");

    let value = "x".repeat(MAX_IDEMPOTENCY_KEY_BYTES);
    for name in [IDEMPOTENCY_KEY_HEADER, CONNECTION_ID_HEADER] {
        headers.insert(name, format!(" {value} ").parse().unwrap());
    }
    assert_eq!(idempotency_key(&headers).unwrap(), value);
    assert_eq!(connection_id(&headers).unwrap(), value);
}
