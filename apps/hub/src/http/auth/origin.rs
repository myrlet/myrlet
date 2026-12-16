//! Same-origin enforcement for cookie-authenticated writes and the native Web login form.

use axum::http::HeaderMap;

use crate::error::ApiError;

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
    protocol::canonical_origin(origin)
        .is_some_and(|origin| origin == format!("{scheme}://{host}").to_lowercase())
}

/// Whether the request reached the Hub over HTTPS (directly or via a trusted proxy).
pub(super) fn request_is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|proto| proto.eq_ignore_ascii_case("https"))
}
