//! Remote MCP Streamable HTTP routes (`hub-api.md#remote-mcp`): `POST /mcp` and
//! RFC 9728 protected-resource metadata.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::read_bounded_json;
use crate::state::HubState;

/// `POST /mcp`: JSON-RPC 2.0 over Streamable HTTP (stateless, `application/json`).
pub async fn post_mcp(State(state): State<HubState>, headers: HeaderMap, body: Body) -> Response {
    if !state.config.mcp.enabled {
        return ApiError::not_found().into_response();
    }
    let caller = match crate::mcp::authenticate(&state, &headers).await {
        Ok(caller) => caller,
        Err(error) => return unauthorized(&state, error),
    };
    if let Some(value) = headers.get("mcp-protocol-version") {
        let supported = value
            .to_str()
            .ok()
            .is_some_and(|version| protocol::MCP_SUPPORTED_PROTOCOL_VERSIONS.contains(&version));
        if !supported {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "BadRequest",
                    "message": "unsupported MCP-Protocol-Version header",
                })),
            )
                .into_response();
        }
    }
    if state.is_shutting_down() {
        return ApiError::service_unavailable().into_response();
    }
    let message = match read_bounded_json::<serde_json::Value>(body, MAX_BODY_BYTES).await {
        Ok(message) => message,
        Err(error) => return error.into_response(),
    };
    if let Some(proof) = caller.worker_proof() {
        if let Err(error) = state.store.verify_worker_credential(proof).await {
            return unauthorized(&state, ApiError::from(error));
        }
    }
    tracing::debug!(caller = %caller.label(), "remote MCP request");
    match crate::mcp::handle_message(&state, &caller, state.config.mcp.mode, message).await {
        crate::mcp::MessageOutcome::Accepted => StatusCode::ACCEPTED.into_response(),
        crate::mcp::MessageOutcome::Json(value) => Json(value).into_response(),
    }
}

/// `GET /mcp`: no server-initiated SSE stream in stateless mode.
pub async fn get_mcp(State(state): State<HubState>) -> Response {
    mcp_method_not_allowed(&state)
}

/// `DELETE /mcp`: no server-side session to terminate in stateless mode.
pub async fn delete_mcp(State(state): State<HubState>) -> Response {
    mcp_method_not_allowed(&state)
}

fn mcp_method_not_allowed(state: &HubState) -> Response {
    if !state.config.mcp.enabled {
        return ApiError::not_found().into_response();
    }
    (
        [(header::ALLOW, HeaderValue::from_static("POST"))],
        ApiError::method_not_allowed(),
    )
        .into_response()
}

/// `GET /.well-known/oauth-protected-resource`: RFC 9728 resource metadata.
pub async fn protected_resource(State(state): State<HubState>) -> Response {
    if !state.config.mcp.enabled {
        return ApiError::not_found().into_response();
    }
    let Some(oauth) = state.config.mcp.oauth.as_ref() else {
        return ApiError::not_found().into_response();
    };
    Json(json!({
        "resource": oauth.public_resource_url,
        "authorization_servers": [oauth.issuer],
        "bearer_methods_supported": ["header"],
    }))
    .into_response()
}

/// Attach `WWW-Authenticate` to a Remote MCP `401` so OAuth-capable clients can discover
/// the protected-resource metadata.
fn unauthorized(state: &HubState, error: ApiError) -> Response {
    let mut response = error.into_response();
    if response.status() == StatusCode::UNAUTHORIZED {
        let challenge = match state.config.mcp.oauth.as_ref() {
            Some(oauth) => format!("Bearer resource_metadata=\"{}\"", oauth.metadata_url()),
            None => "Bearer".to_owned(),
        };
        if let Ok(value) = HeaderValue::from_str(&challenge) {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, value);
        }
    }
    response
}
