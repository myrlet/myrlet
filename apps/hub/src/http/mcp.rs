//! Remote MCP Streamable HTTP routes (`hub-api.md#remote-mcp`): `POST /mcp`, Live
//! `GET /mcp` SSE notifications, `DELETE /mcp`, and RFC 9728 protected-resource metadata.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::Stream;
use protocol::{mcp_notification_frame, mcp_resync_frame};
use serde_json::json;
use tokio::sync::broadcast;

use crate::auth::{extract_bearer, AdminCredential};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::event_stream::PublishedEvent;
use crate::http::{read_bounded_json, run_bounded, run_command_response};
use crate::state::HubState;

/// Authorization revalidation cadence shared by live streams.
const STREAM_REVALIDATE_INTERVAL: Duration = Duration::from_secs(60);

/// `POST /mcp`: JSON-RPC 2.0 over Streamable HTTP (stateless, `application/json`).
pub async fn post_mcp(State(state): State<HubState>, headers: HeaderMap, body: Body) -> Response {
    if !state.config.mcp.enabled {
        return ApiError::not_found().into_response();
    }
    let runtime = match state.runtime_settings().await {
        Ok(settings) => settings,
        Err(error) => return ApiError::from(error).into_response(),
    };
    let caller = match crate::mcp::authenticate(&state, &headers, &runtime).await {
        Ok(caller) => caller,
        Err(error) => return unauthorized(&state, error),
    };
    if let crate::mcp::McpCaller::Worker { worker_id, .. } = &caller {
        // Worker-execution MCP tools are direct-HTTP mode only. A Worker that already
        // holds a live WSS connection must use that serialized driver and its
        // connection-fenced HTTP routes, never this unfenced bearer path.
        if state.current_connection(worker_id).is_some() {
            return crate::mcp::worker_live_connection_error().into_response();
        }
    }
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
    // Bound ingress, not a long-poll tool or a detached relay that owns its own permit.
    // Do not carry stale credentials or a more permissive mode across a slow body read.
    let admission = run_bounded(state.clone(), async {
        let message = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let mode =
            crate::mcp::revalidate_mode(&state, &headers, &caller, runtime.mcp_mode.value).await?;
        Ok((message, mode))
    })
    .await;
    let (message, mode) = match admission {
        Ok(admitted) => admitted,
        Err(error) => return unauthorized(&state, error),
    };
    tracing::debug!(caller = %caller.label(), "remote MCP request");
    match crate::mcp::handle_message(&state, &headers, &caller, mode, message).await {
        Err(error) => unauthorized(&state, error),
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Ok(Some(bytes)) => ([(header::CONTENT_TYPE, "application/json")], bytes).into_response(),
    }
}

/// `GET /mcp`: authenticated Streamable HTTP SSE stream of standard MCP
/// `notifications/message` frames mapped from the shared Hub notification broadcaster.
pub async fn get_mcp(State(state): State<HubState>, headers: HeaderMap) -> Response {
    if !state.config.mcp.enabled {
        return ApiError::not_found().into_response();
    }
    let runtime = match state.runtime_settings().await {
        Ok(settings) => settings,
        Err(error) => return ApiError::from(error).into_response(),
    };
    let caller = match crate::mcp::authenticate(&state, &headers, &runtime).await {
        Ok(caller) => caller,
        Err(error) => return unauthorized(&state, error),
    };
    let Some(auth) = McpStreamAuth::from_caller(&headers, &caller) else {
        return ApiError::forbidden(
            "live Remote MCP notifications require an OAuth subject or Admin bearer",
            "worker",
            "admin",
        )
        .into_response();
    };
    let stream_permit = match super::acquire_ingress_permit(&state, &state.live_stream_permits) {
        Ok(permit) => permit,
        Err(error) => return error.into_response(),
    };
    let receiver = state.events.subscribe();
    Sse::new(super::hold_stream_permit(
        mcp_event_stream(state, auth, STREAM_REVALIDATE_INTERVAL, receiver),
        stream_permit,
    ))
    .keep_alive(KeepAlive::default())
    .into_response()
}

/// `DELETE /mcp`: no server-side session to terminate in stateless mode.
pub async fn delete_mcp(State(state): State<HubState>) -> Response {
    if !state.config.mcp.enabled {
        return ApiError::not_found().into_response();
    }
    (
        [(header::ALLOW, HeaderValue::from_static("GET, POST"))],
        ApiError::method_not_allowed(),
    )
        .into_response()
}

/// `GET /.well-known/oauth-protected-resource`: RFC 9728 resource metadata.
pub async fn protected_resource(State(state): State<HubState>) -> Response {
    match run_command_response(&state, async {
        if !state.config.mcp.enabled {
            return Ok(ApiError::not_found().into_response());
        }
        let Some(oauth) = state.config.mcp.oauth.as_ref() else {
            return Ok(ApiError::not_found().into_response());
        };
        Ok(Json(json!({
            "resource": oauth.public_resource_url,
            "authorization_servers": [oauth.issuer],
            "bearer_methods_supported": ["header"],
        }))
        .into_response())
    })
    .await
    {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

/// Retained Remote MCP stream credential, used only to revalidate authority.
#[derive(Clone)]
enum McpStreamAuth {
    Admin(AdminCredential),
    OAuth { token: String, principal_id: String },
}

impl McpStreamAuth {
    fn from_caller(headers: &HeaderMap, caller: &crate::mcp::McpCaller) -> Option<McpStreamAuth> {
        let token = extract_bearer(headers)?.to_owned();
        match caller {
            crate::mcp::McpCaller::AdminBearer { credential_id, .. } => {
                Some(Self::Admin(AdminCredential::Cli {
                    credential_id: credential_id.clone(),
                    token,
                }))
            }
            crate::mcp::McpCaller::OAuth(subject) => Some(Self::OAuth {
                token,
                principal_id: subject.principal_id.clone(),
            }),
            crate::mcp::McpCaller::Worker { .. } => None,
        }
    }
}

/// One live Remote MCP notification stream over the shared broadcaster.
fn mcp_event_stream(
    state: HubState,
    auth: McpStreamAuth,
    interval: Duration,
    mut receiver: broadcast::Receiver<Arc<PublishedEvent>>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let mut shutdown = state.shutdown_signal();
    async_stream::stream! {
        let mut tick = tokio::time::interval(interval);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume the immediate first tick so the next one is a full interval away.
        tick.tick().await;
        if *shutdown.borrow() || !reauthorize(&state, &auth).await {
            return;
        }
        let mut resync_required = false;
        while !*shutdown.borrow() {
            let message = tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                _ = tick.tick() => {
                    if !reauthorize(&state, &auth).await || *shutdown.borrow() {
                        break;
                    }
                    None
                }
                message = receiver.recv() => Some(message),
            };
            let Some(message) = message else { continue };
            match message {
                Ok(event) => {
                    if *shutdown.borrow() {
                        break;
                    }
                    let event = event.event();
                    if affects_authority(&auth, &event.kind)
                        && (!reauthorize(&state, &auth).await || *shutdown.borrow())
                    {
                        break;
                    }
                    if let Some(frame) = mcp_notification_frame(event, resync_required) {
                        resync_required = false;
                        if let Ok(frame) = Event::default().event("message").json_data(&frame) {
                            yield Ok(frame);
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // The skipped interval may contain a credential revocation that cannot
                    // be inspected, so revalidate before delivering the resync hint.
                    if !reauthorize(&state, &auth).await || *shutdown.borrow() {
                        break;
                    }
                    resync_required = true;
                    let frame = mcp_resync_frame(protocol::now_ms());
                    if let Ok(frame) = Event::default().event("message").json_data(&frame) {
                        resync_required = false;
                        yield Ok(frame);
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }
}

/// Re-read the retained credential and confirm it still authorizes a live MCP stream.
async fn reauthorize(state: &HubState, auth: &McpStreamAuth) -> bool {
    if !state.config.mcp.enabled || state.is_shutting_down() {
        return false;
    }
    let Ok(runtime) = state.runtime_settings().await else {
        return false;
    };
    match auth {
        McpStreamAuth::Admin(credential) => {
            runtime.mcp_allow_admin_token.value
                && crate::auth::revalidate_admin(state, credential)
                    .await
                    .is_some()
        }
        McpStreamAuth::OAuth {
            token,
            principal_id,
        } => {
            let Some(verifier) = state.mcp_oauth.as_ref() else {
                return false;
            };
            matches!(
                verifier
                    .verify(
                        token,
                        &runtime.mcp_oauth_allowed_subjects.value,
                        &runtime.mcp_oauth_allowed_emails.value,
                    )
                    .await,
                Ok(subject) if subject.principal_id == *principal_id
            )
        }
    }
}

/// Authority-affecting signals trigger immediate revalidation before anything is emitted.
fn affects_authority(auth: &McpStreamAuth, kind: &str) -> bool {
    match auth {
        McpStreamAuth::Admin(_) => {
            kind == store::admin::EVENT_ADMIN_CREDENTIAL_REVOKED
                || kind == store::settings::EVENT_SECURITY_TRUST_UPDATED
        }
        McpStreamAuth::OAuth { .. } => kind == store::settings::EVENT_SECURITY_TRUST_UPDATED,
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use protocol::{HubEventEnvelope, HubStreamEvent, MyrletHome};
    use serde_json::Value;
    use store::HubStore;

    fn stream_event(kind: &str, payload: Value) -> HubStreamEvent {
        HubStreamEvent::new(
            HubEventEnvelope {
                kind: kind.to_owned(),
                created_at_ms: 1_797_843_350_303,
                payload,
            },
            1,
            "epoch".to_owned(),
        )
    }

    #[test]
    fn high_signal_notifications_map_to_standard_mcp_frames() {
        let event = stream_event(
            "inbox.attention_required",
            json!({
                "eventId": "evt_1",
                "name": "inbox.attention_required",
                "timestamp": "2026-12-21T00:00:00Z",
                "data": {
                    "message_id": "msg_1",
                    "space_id": "general",
                    "task_id": "ABCDEFGHJKMNPQRS",
                    "attention_kind": "decision_request"
                },
                "cursor": null
            }),
        );
        let frame = mcp_notification_frame(&event, false).expect("catalog event maps");
        assert_eq!(frame["jsonrpc"], "2.0");
        assert_eq!(frame["method"], "notifications/message");
        assert_eq!(frame["params"]["level"], "info");
        assert_eq!(frame["params"]["logger"], "myrlet");
        assert_eq!(frame["params"]["data"]["eventId"], "evt_1");
        assert_eq!(frame["params"]["data"]["name"], "inbox.attention_required");
        assert_eq!(
            frame["params"]["data"]["data"]["attention_kind"],
            "decision_request"
        );
        assert!(frame["params"]["data"].get("resyncRequired").is_none());

        let resync = mcp_notification_frame(&event, true).expect("catalog event maps");
        assert_eq!(resync["params"]["data"]["resyncRequired"], true);
    }

    #[test]
    fn non_catalog_invalidations_do_not_become_notifications() {
        let event = stream_event("task.updated", json!({ "taskId": "T" }));
        assert!(mcp_notification_frame(&event, false).is_none());
    }

    #[tokio::test]
    async fn lagged_receiver_immediately_emits_resync_frame() {
        let home = tempfile::tempdir().unwrap();
        let config = crate::HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
            archive_retention_days: None,
            webhooks: Vec::new(),
            mcp: crate::McpConfig {
                enabled: true,
                allow_admin_token: true,
                ..Default::default()
            },
        };
        let store = Arc::new(HubStore::open_in_memory().unwrap());
        store
            .seed_admin_credential(
                "stream-test-admin".to_owned(),
                "stream-test-token".to_owned(),
                0,
            )
            .await
            .unwrap();
        let state = HubState::new(config, store);

        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer stream-test-token"),
        );
        let response = get_mcp(State(state.clone()), headers).await;
        assert_eq!(response.status(), StatusCode::OK);

        for index in 0..=crate::LIVE_CAPACITY {
            state.events.publish(HubEventEnvelope {
                kind: "task.updated".to_owned(),
                created_at_ms: index as i64,
                payload: json!({ "taskId": "T" }),
            });
        }

        let mut chunks = response.into_body().into_data_stream();
        let chunk = tokio::time::timeout(Duration::from_secs(5), chunks.next())
            .await
            .expect("resync frame must arrive without a later catalog event")
            .expect("the MCP stream must stay open")
            .expect("body chunk");
        let text = std::str::from_utf8(&chunk).unwrap();
        let frame: Value = text
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .map(|data| serde_json::from_str(data).expect("valid JSON frame"))
            .expect("SSE data line");

        assert_eq!(frame["jsonrpc"], "2.0");
        assert_eq!(frame["method"], "notifications/message");
        assert_eq!(frame["params"]["data"]["name"], "resyncRequired");
        assert_eq!(frame["params"]["data"]["resyncRequired"], true);
        assert_eq!(frame["params"]["data"]["data"]["resyncRequired"], true);
        assert!(frame["params"]["data"]["eventId"].is_null());
    }
}
