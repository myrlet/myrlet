//! Admin management of dynamic Remote MCP Events subscriptions (`mcp-events.md`).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    is_event_subscription_id, DeleteEventSubscriptionResponse, EventSubscriptionFilter,
    EventSubscriptionListResponse, EventSubscriptionRecord,
};

use crate::auth::require_admin;
use crate::error::ApiError;
use crate::http::{run_bounded, run_command_response};
use crate::state::{now_ms, HubState};

/// `GET /v1/event-subscriptions`: sanitized dynamic subscriptions, id-ordered.
pub async fn list_subscriptions(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_command_response(&state, async {
        let subscriptions = state
            .store
            .list_mcp_event_subscriptions()
            .await?
            .into_iter()
            .map(|subscription| EventSubscriptionRecord {
                id: subscription.id,
                principal_kind: subscription.principal_kind,
                principal_id: subscription.principal_id,
                event_name: subscription.event_name,
                filter: EventSubscriptionFilter::from(&subscription.filter),
                callback_url: subscription.callback_url,
                expires_at_ms: subscription.expires_at_ms,
                revoked_at_ms: subscription.revoked_at_ms,
            })
            .collect();
        Ok(Json(EventSubscriptionListResponse { subscriptions }).into_response())
    })
    .await
}

/// `DELETE /v1/event-subscriptions/{id}`: revoke one dynamic subscription.
pub async fn delete_subscription(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        if !is_event_subscription_id(&id) {
            return Err(ApiError::invalid_param(
                "subscriptionId",
                "subscriptionId is not a valid MCP Events subscription identifier",
                "subscription ids are sub_ followed by 32 lowercase hex characters",
            ));
        }
        let removed = state
            .store
            .admin_revoke_mcp_event_subscription(id.clone(), now_ms())
            .await?
            .ok_or_else(ApiError::not_found)?;
        Ok(Json(DeleteEventSubscriptionResponse { id, removed }).into_response())
    })
    .await
}
