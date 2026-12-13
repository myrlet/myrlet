//! Authoritative snapshot and live invalidations. Reconnect always starts a new view.
use crate::{
    auth,
    config::SNAPSHOT_MAX_TASKS,
    error::ApiError,
    state::{now_ms, HubState},
};
use axum::{
    extract::{RawQuery, State},
    http::HeaderMap,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use futures::Stream;
use protocol::WorkerId;
use std::{convert::Infallible, time::Duration};

/// `GET /v1/snapshot`: consistent bounded read model of the whole Hub.
pub async fn snapshot(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_global_reader(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let snapshot = state
            .store
            .list_snapshot(state.online_map(), SNAPSHOT_MAX_TASKS, now_ms())
            .await?;
        Ok(Json(snapshot).into_response())
    })
    .await
}

/// No replay or cursor. Subscribe before the client fetches its fresh snapshot.
pub async fn events(
    State(state): State<HubState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let caller = auth::require_global_reader(&state, &headers).await?;
    if headers.contains_key("last-event-id") {
        return Err(ApiError::invalid_param(
            "Last-Event-ID",
            "replay is unsupported",
            "refresh the snapshot on connect",
        ));
    }
    if let Some(raw) = query.filter(|q| !q.is_empty()) {
        let name = raw.split(['=', '&']).next().unwrap_or("query");
        return Err(ApiError::invalid_param(
            name,
            "events take no query parameters",
            "refresh the snapshot on connect",
        ));
    }
    let credential = match caller {
        auth::Caller::Admin(credential) => StreamAuth::Admin(credential),
        auth::Caller::Worker { worker_id, .. } => StreamAuth::Worker {
            worker_id,
            token: auth::extract_bearer(&headers)
                .ok_or_else(ApiError::unauthorized)?
                .to_owned(),
        },
    };
    Ok(
        Sse::new(event_stream(state, credential, Duration::from_secs(60)))
            .keep_alive(KeepAlive::default())
            .into_response(),
    )
}

fn event_stream(
    state: HubState,
    auth: StreamAuth,
    interval: Duration,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let mut rx = state.events_tx.subscribe();
    let mut shutdown = state.shutdown_signal();
    async_stream::stream! {
        let mut tick = tokio::time::interval(interval);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Recheck after subscribing, before even a ready frame can win the select.
        tick.tick().await;
        if !reauthorize(&state, &auth).await {
            return;
        }
        while !*shutdown.borrow() {
            let next = tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                _ = tick.tick() => None,
                message = rx.recv() => match message {
                    Ok(event) => Some(event),
                    Err(_) => break,
                },
            };
            let check = next.as_ref().is_none_or(|event| affects_authority(&auth, event));
            if (check && !reauthorize(&state, &auth).await) || *shutdown.borrow() {
                break;
            }
            if let Some(event) = next {
                // Inbox content is Admin-only, so its invalidation never reaches an Owner
                // stream even though the stream itself is authorized for global reads.
                if !delivered_to(&auth, &event) {
                    continue;
                }
                let Ok(frame) = Event::default().event(&event.kind).json_data(&event) else { break };
                yield Ok(frame);
            }
        }
    }
}

/// Whether the event's resource belongs to this subscriber's authority.
fn delivered_to(auth: &StreamAuth, event: &protocol::HubEventEnvelope) -> bool {
    event.kind != store::inbox::EVENT_INBOX_CHANGED || matches!(auth, StreamAuth::Admin(_))
}

/// One stream's original credential, retained only for revalidation.
#[derive(Clone)]
enum StreamAuth {
    Worker { worker_id: WorkerId, token: String },
    Admin(auth::AdminCredential),
}

/// Check changes to the subscriber's authority before emitting the corresponding
/// invalidation. Ordinary Task and telemetry updates require no Store work per reader.
fn affects_authority(auth: &StreamAuth, event: &protocol::HubEventEnvelope) -> bool {
    use store::{admin, workers};
    let kind = event.kind.as_str();
    match auth {
        StreamAuth::Admin(auth::AdminCredential::Cli { .. }) => {
            kind == admin::EVENT_ADMIN_CREDENTIAL_REVOKED
        }
        StreamAuth::Admin(auth::AdminCredential::Web { .. }) => {
            kind == admin::EVENT_ADMIN_WEB_TOKEN_CHANGED
        }
        StreamAuth::Worker { worker_id, .. } => {
            matches!(
                kind,
                workers::EVENT_WORKER_REVOKED
                    | workers::EVENT_WORKER_ROTATED
                    | workers::EVENT_WORKER_UPDATED
                    | workers::EVENT_WORKER_PAIRED
                    | workers::EVENT_WORKER_APPROVED
            ) && event.payload["workerId"] == worker_id.as_str()
        }
    }
}

/// Re-read the original credential and confirm it still grants global-read authority.
///
/// It must still authenticate, still be the same Worker, and still carry the `owner` tier.
/// Any store error is treated as a lost credential.
async fn reauthorize(state: &HubState, auth: &StreamAuth) -> bool {
    match auth {
        StreamAuth::Worker { worker_id, token } => matches!(
            state.store.reauthenticate_worker(token.clone()).await,
            Ok(Some(worker)) if worker.worker_id == *worker_id && worker.permission_tier.is_global()
        ),
        StreamAuth::Admin(credential) => crate::auth::revalidate_admin(state, credential)
            .await
            .is_some(),
    }
}

#[cfg(test)]
mod tests;
