//! Bearer and connection-token checks shared by every stub-Hub route.

use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};

use super::server::{HubState, Options};
use crate::support::{CONNECTION_ID, CREDENTIAL};

pub(super) fn initial_connection(options: &Options) -> String {
    if options.stale_first_connection {
        // The first welcome intentionally advertises conn_superseded; the Hub must already
        // accept only conn_fresh so the stale-write scenario cannot depend on a race.
        "conn_fresh".to_owned()
    } else {
        CONNECTION_ID.to_owned()
    }
}

pub(super) fn bearer_ok(headers: &HeaderMap) -> bool {
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value == format!("Bearer {CREDENTIAL}"))
}

pub(super) fn connection_of(headers: &HeaderMap) -> Option<String> {
    headers
        .get(myrlet_protocol::CONNECTION_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

pub(super) fn unauthorized() -> (StatusCode, Json<Value>) {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "Unauthorized", "message": "invalid credential" })),
    )
}

pub(super) fn stale_write() -> (StatusCode, Json<Value>) {
    (
        StatusCode::CONFLICT,
        Json(json!({ "error": "StaleWrite", "message": "superseded connection" })),
    )
}

/// Reject a write that does not carry the Worker's current connection token.
pub(super) fn connection_ok(state: &HubState, headers: &HeaderMap) -> bool {
    connection_of(headers).as_deref() == Some(state.current_connection.lock().unwrap().as_str())
}
