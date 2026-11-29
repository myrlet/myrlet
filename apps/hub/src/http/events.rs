//! Snapshot read model and the resumable SSE invalidation stream.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::Stream;
use myrlet_protocol::{HubEventEnvelope, WorkerId};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;

use crate::auth;
use crate::error::ApiError;
use crate::state::{now_ms, HubState};

/// Events replayed per SSE resume; the store fails closed beyond its retention window.
const BACKFILL_LIMIT: usize = 10_000;
/// Period of SSE keepalive comments.
const KEEPALIVE_SECS: u64 = 15;
/// Safety-net period: recheck a Worker stream's credential even without a trust event.
const REVALIDATE_INTERVAL: Duration = Duration::from_secs(60);

/// `GET /v1/snapshot`: consistent bounded read model of the whole Hub.
pub async fn snapshot(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_global_reader(&state, &headers).await?;
    let snapshot = state
        .store
        .list_snapshot(
            state.online_map(),
            state.config.snapshot_max_tasks,
            now_ms(),
        )
        .await?;
    Ok(Json(snapshot).into_response())
}

/// `GET /v1/events`: replay, then stream live invalidation hints deduplicated by `seq`.
///
/// A Worker principal's authority is tied to the credential it presented. The stream
/// revalidates that credential before it emits protected events: once before replay, when a
/// trust event for its Worker arrives on the same stream, and on the periodic safety tick.
/// An authorization change ends the stream instead of exposing a later event. The Admin
/// principal is permanent for the life of its token and never touches the store.
pub async fn events(
    State(state): State<HubState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let caller = auth::require_global_reader(&state, &headers).await?;
    let cursor = resume_cursor(&headers, query.as_deref())?;
    // Retain the original credential and identity now that the headers are still available.
    let stream_auth = match &caller {
        auth::Caller::Admin => None,
        auth::Caller::Worker { worker_id, .. } => {
            auth::extract_bearer(&headers).map(|token| StreamAuth {
                worker_id: worker_id.clone(),
                token: token.to_owned(),
            })
        }
    };

    // Subscribe to the log before reading it so no committed event falls between the two.
    let receiver = state.events_tx.subscribe();
    let backfill = state
        .store
        .list_events_after(cursor, BACKFILL_LIMIT, state.config.event_retention_window)
        .await?;

    let stream = event_stream(
        state,
        stream_auth,
        cursor,
        backfill,
        receiver,
        REVALIDATE_INTERVAL,
    );
    let keepalive = KeepAlive::new().interval(Duration::from_secs(KEEPALIVE_SECS));
    Ok(Sse::new(stream).keep_alive(keepalive).into_response())
}

/// Replay `backfill`, then stream live events, revalidating a Worker stream's credential
/// before emitting anything it may no longer be allowed to see.
fn event_stream(
    state: HubState,
    stream_auth: Option<StreamAuth>,
    cursor: u64,
    backfill: Vec<HubEventEnvelope>,
    mut receiver: broadcast::Receiver<HubEventEnvelope>,
    interval: Duration,
) -> impl Stream<Item = Result<Event, Infallible>> {
    async_stream::stream! {
        let mut last_sent = cursor;
        // Revalidate before the first frame too, covering a change that landed between
        // authentication and the stream starting.
        if let Some(auth) = &stream_auth {
            if !reauthorize(&state, auth).await {
                return;
            }
        }
        for event in backfill {
            if event.seq <= last_sent {
                continue;
            }
            if !authorized_to_emit(&state, stream_auth.as_ref(), &event).await {
                return;
            }
            last_sent = event.seq;
            yield Ok::<Event, Infallible>(sse_event(&event));
        }
        let mut deadline = Instant::now() + interval;
        loop {
            let received = tokio::select! {
                received = receiver.recv() => received,
                () = tokio::time::sleep_until(deadline), if stream_auth.is_some() => {
                    deadline = Instant::now() + interval;
                    if !reauthorized(&state, stream_auth.as_ref()).await {
                        return;
                    }
                    continue;
                }
            };
            match received {
                Ok(event) if event.seq > last_sent => {
                    if !authorized_to_emit(&state, stream_auth.as_ref(), &event).await {
                        return;
                    }
                    last_sent = event.seq;
                    yield Ok::<Event, Infallible>(sse_event(&event));
                }
                Ok(_) => {}
                // A lagged receiver cannot be replayed; end the stream so the client
                // reloads the Snapshot instead of silently missing events.
                Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => break,
            }
        }
    }
}

/// Whether the stream may emit `event`, revalidating first if it is a trust event about
/// the stream's own Worker. Admin streams and unrelated events never revalidate.
async fn authorized_to_emit(
    state: &HubState,
    stream_auth: Option<&StreamAuth>,
    event: &HubEventEnvelope,
) -> bool {
    match stream_auth {
        Some(auth) if is_trust_event_for(event, auth) => reauthorize(state, auth).await,
        _ => true,
    }
}

/// Revalidate an optional stream credential: always true for an Admin stream.
async fn reauthorized(state: &HubState, stream_auth: Option<&StreamAuth>) -> bool {
    match stream_auth {
        Some(auth) => reauthorize(state, auth).await,
        None => true,
    }
}

/// One Worker stream's original credential, retained only for revalidation.
struct StreamAuth {
    worker_id: WorkerId,
    token: String,
}

/// Event kinds that change a Worker's trust state or global-read authorization.
fn is_trust_event_kind(kind: &str) -> bool {
    matches!(
        kind,
        "worker.permission_tier"
            | "worker.revoked"
            | "worker.rotated"
            | "worker.paired"
            | "worker.approved"
    )
}

/// Whether `event` is a trust-state change for this stream's own Worker.
fn is_trust_event_for(event: &HubEventEnvelope, auth: &StreamAuth) -> bool {
    is_trust_event_kind(&event.kind)
        && event.payload.get("workerId").and_then(|id| id.as_str()) == Some(auth.worker_id.as_str())
}

/// Re-read the original credential and confirm it still grants global-read authority.
///
/// It must still authenticate, still be the same Worker, and still carry the `owner` tier.
/// Any store error is treated as a lost credential.
async fn reauthorize(state: &HubState, auth: &StreamAuth) -> bool {
    matches!(
        state.store.reauthenticate_worker(auth.token.clone()).await,
        Ok(Some(worker)) if worker.worker_id == auth.worker_id && worker.permission_tier.is_global()
    )
}

fn sse_event(event: &HubEventEnvelope) -> Event {
    let data = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_string());
    Event::default()
        .id(event.seq.to_string())
        .event(event.kind.clone())
        .data(data)
}

/// Read the resume cursor: `Last-Event-ID` wins over `?cursor=<seq>`.
fn resume_cursor(headers: &HeaderMap, query: Option<&str>) -> Result<u64, ApiError> {
    let header = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok());
    if let Some(raw) = header {
        return raw
            .trim()
            .parse::<u64>()
            .map_err(|_| ApiError::bad_request("Last-Event-ID must be an event sequence"));
    }
    for pair in query.unwrap_or_default().split('&') {
        if let Some(raw) = pair.strip_prefix("cursor=") {
            return raw
                .parse::<u64>()
                .map_err(|_| ApiError::bad_request("cursor must be an event sequence"));
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use futures::StreamExt;
    use myrlet_protocol::{MyrletHome, PermissionTier, WorkerId};

    use super::*;
    use crate::config::HubConfig;

    fn test_state() -> (HubState, WorkerId) {
        let home = tempfile::tempdir().unwrap();
        let config = HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            admin_token: "admin".into(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            max_body_bytes: 1024,
            max_bundle_bytes: 1024,
            request_timeout_ms: 1_000,
            max_concurrent_requests: 8,
            shutdown_timeout_ms: 1_000,
            event_retention_window: 10_000,
            snapshot_max_tasks: 100,
            heartbeat_interval_ms: 1_000,
            lease_ttl_ms: 30_000,
            ui_enabled: false,
        };
        let store = Arc::new(myrlet_store::HubStore::open_in_memory().unwrap());
        let state = HubState::new(config, store, "hub_test".to_string());
        let worker_id = WorkerId::new("wkr_000000000000");
        (state, worker_id)
    }

    /// The safety tick must end a Worker stream whose authority changed with no trust event.
    #[tokio::test]
    async fn the_safety_tick_ends_a_stream_that_lost_authority_silently() {
        let (state, worker_id) = test_state();
        let token = format!("{}-credential", "owner");
        state
            .store
            .pair_with_credential(worker_id.clone(), token.clone(), 1)
            .await
            .unwrap();
        state
            .store
            .set_worker_permission_tier(worker_id.clone(), PermissionTier::Owner, 1)
            .await
            .unwrap();
        // Demote at the store: no trust event is published, so only the tick can see it.
        state
            .store
            .set_worker_permission_tier(worker_id.clone(), PermissionTier::Worker, 2)
            .await
            .unwrap();

        let auth = StreamAuth {
            worker_id,
            token: token.clone(),
        };
        let cursor = state.store.latest_seq().await.unwrap();
        let stream = event_stream(
            state.clone(),
            Some(auth),
            cursor,
            Vec::new(),
            state.events_tx.subscribe(),
            Duration::from_millis(20),
        );
        tokio::pin!(stream);
        // With no further events, the stream ends only by the periodic recheck.
        let ended = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("the safety tick must fire");
        assert!(
            ended.is_none(),
            "a lost-authority stream ends without a frame"
        );
    }

    /// An Admin stream (no credential) ignores the periodic tick and keeps running.
    #[tokio::test]
    async fn an_admin_stream_ignores_the_safety_tick() {
        let (state, _worker_id) = test_state();
        let cursor = state.store.latest_seq().await.unwrap();
        let stream = event_stream(
            state.clone(),
            None,
            cursor,
            Vec::new(),
            state.events_tx.subscribe(),
            Duration::from_millis(20),
        );
        tokio::pin!(stream);
        let next = tokio::time::timeout(Duration::from_millis(150), stream.next()).await;
        assert!(next.is_err(), "an idle Admin stream never ends on the tick");
    }
}
