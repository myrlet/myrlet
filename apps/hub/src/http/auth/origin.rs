//! Same-origin enforcement and the request origin used to build verification URLs.

use axum::http::HeaderMap;

use crate::error::ApiError;
use crate::state::HubState;

/// Reject a state-changing request whose `Origin` is missing or not this Hub.
pub(super) fn ensure_same_origin(headers: &HeaderMap) -> Result<(), ApiError> {
    let origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            ApiError::forbidden("a same-origin Origin header is required", "admin", "admin")
        })?;
    if origin_matches(origin, headers) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "the request origin does not match this Hub",
            "admin",
            "admin",
        ))
    }
}

/// Logout checks the `Origin` only when the browser sent one: a command-line client with
/// no cookie has nothing to protect.
pub(super) fn ensure_same_origin_or_absent(headers: &HeaderMap) -> Result<(), ApiError> {
    match headers
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        None => Ok(()),
        Some(origin) if origin_matches(origin, headers) => Ok(()),
        Some(_) => Err(ApiError::forbidden(
            "the request origin does not match this Hub",
            "admin",
            "admin",
        )),
    }
}

/// Whether `origin` names this request's own scheme and authority.
pub(super) fn origin_matches(origin: &str, headers: &HeaderMap) -> bool {
    let Some(host) = headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let scheme = if request_is_https(headers) {
        "https"
    } else {
        "http"
    };
    myrlet_protocol::canonical_origin(origin)
        .is_some_and(|origin| origin == format!("{scheme}://{host}").to_lowercase())
}

/// Whether the request reached the Hub over HTTPS (directly or via a trusted proxy).
pub(super) fn request_is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|proto| proto.eq_ignore_ascii_case("https"))
}

/// The origin used to build Device Authorization verification URLs.
pub(super) fn request_origin(state: &HubState, headers: &HeaderMap) -> String {
    let scheme = if request_is_https(headers) {
        "https"
    } else {
        "http"
    };
    match headers
        .get(axum::http::header::HOST)
        .and_then(|value| value.to_str().ok())
    {
        Some(host) if !host.is_empty() && host.bytes().all(is_host_byte) => {
            format!("{scheme}://{host}")
        }
        _ => state.public_origin.clone(),
    }
}

/// Conservative check that a `Host` value cannot inject a URL section.
fn is_host_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b':' | b'[' | b']')
}
