//! Bounded request bodies and JSON error reporting after authentication.

use std::future::Future;

use axum::body::Body;
use futures::StreamExt;
use serde::de::DeserializeOwned;

use super::run_bounded;
use crate::error::{truncate_message, ApiError};
use crate::state::HubState;

/// Buffer one bounded body without decoding it or taking a command permit.
///
/// Unauthenticated routes that must not occupy the global command pool during a slow
/// read (pairing) call this directly, then [`decode_json`] and [`run_bounded`] only for
/// the store write.
pub(crate) async fn read_bounded(body: Body, max_bytes: usize) -> Result<Vec<u8>, ApiError> {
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
    Ok(buffer)
}

/// Buffer and decode one bounded JSON body. Callers authenticate **before** calling this.
pub(crate) async fn read_bounded_json<T: DeserializeOwned>(
    body: Body,
    max_bytes: usize,
) -> Result<T, ApiError> {
    let buffer = read_bounded(body, max_bytes).await?;
    decode_json(&buffer)
}

/// Buffer and decode one bounded JSON body that may be absent or empty.
pub(crate) async fn read_optional_bounded_json<T: DeserializeOwned + Default>(
    body: Body,
    max_bytes: usize,
) -> Result<T, ApiError> {
    let buffer = read_bounded(body, max_bytes).await?;
    if buffer.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    decode_json(&buffer)
}

/// Decode one already-bounded JSON request body.
pub(crate) fn decode_json<T: DeserializeOwned>(buffer: &[u8]) -> Result<T, ApiError> {
    serde_json::from_slice(buffer).map_err(json_error)
}

fn json_error(error: serde_json::Error) -> ApiError {
    let raw = error.to_string();
    let message = format!(
        "the request body is not valid JSON: {}",
        truncate_message(&raw)
    );
    if let Some(field) = raw.strip_prefix("invalid `").and_then(quoted_field) {
        return ApiError::invalid_field(
            field,
            message,
            "correct the named field to the documented identifier format",
        );
    }
    let error = ApiError::bad_request(message);
    for marker in ["unknown field `", "missing field `"] {
        if let Some(field) = raw.split(marker).nth(1).and_then(quoted_field) {
            return error.with_field(field);
        }
    }
    error
}

fn quoted_field(rest: &str) -> Option<&str> {
    rest.split_once('`').map(|(field, _)| field)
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
