//! Middleware that refuses a cookie-authenticated cross-site write.

use axum::extract::State;
use axum::response::{IntoResponse, Response};
use myrlet_protocol::WEB_ADMIN_COOKIE;

use crate::error::ApiError;
use crate::state::HubState;

use super::origin::origin_matches;

/// Middleware: a state-changing request that carries the Admin cookie must present a
/// matching same-origin `Origin`, so a cross-site form cannot drive the Admin API.
pub async fn same_origin_guard(
    State(_state): State<HubState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let method = request.method();
    let state_changing = !matches!(
        *method,
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    if !state_changing {
        return next.run(request).await;
    }
    let carries_cookie = request
        .headers()
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|value| value.contains(&format!("{WEB_ADMIN_COOKIE}=")));
    if !carries_cookie {
        return next.run(request).await;
    }
    match request
        .headers()
        .get(axum::http::header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        Some(origin) if origin_matches(origin, request.headers()) => next.run(request).await,
        _ => ApiError::forbidden(
            "a cookie-authenticated write requires a matching same-origin Origin",
            "admin",
            "admin",
        )
        .into_response(),
    }
}
