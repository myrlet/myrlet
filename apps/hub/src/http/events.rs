//! Snapshot read model and the resumable SSE invalidation stream.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::{HubEventEnvelope, WorkerId};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::time::Instant;

use crate::auth;
use crate::error::ApiError;
use crate::state::{now_ms, HubState};

/// Events replayed per SSE resume; the store fails closed beyond its retention window.
const BACKFILL_LIMIT: usize = 10_000;
/// Period of SSE keepalive comments.
const KEEPALIVE_SECS: u64 = 15;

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
/// A Worker principal's authority is tied to the credential it presented. The stream keeps
/// that credential and revalidates it before it emits protected events: on a Worker trust
/// change signalled by the Hub, on the periodic safety tick, and once before the replay
/// begins. Any change therefore ends the stream *before* a protective event it should not
/// see is emitted. The Admin principal is permanent for the life of its token and never
/// touches the store.
pub async fn events(
    State(state): State<HubState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    // Subscribe to trust changes before authenticating so one that lands during
    // authentication is buffered for this stream rather than lost.
    let mut invalidations = state.auth_invalidations.subscribe();
    let caller = auth::require_global_reader(&state, &headers).await?;
    let cursor = resume_cursor(&headers, query.as_deref())?;

    // Only a Worker credential needs revalidation; retain it and its identity now that the
    // request headers are still available.
    let revalidation = match &caller {
        auth::Caller::Admin => None,
        auth::Caller::Worker { worker_id, .. } => {
            auth::extract_bearer(&headers).map(|token| StreamAuth {
                worker_id: worker_id.clone(),
                token: token.to_owned(),
            })
        }
    };

    // Subscribe to the event log before reading it so no committed event falls between.
    let mut receiver = state.events_tx.subscribe();
    let backfill = state
        .store
        .list_events_after(cursor, BACKFILL_LIMIT, state.config.event_retention_window)
        .await?;
    let interval = Duration::from_millis(state.config.auth_revalidate_interval_ms.max(1));

    let stream = async_stream::stream! {
        let mut last_sent = cursor;
        let mut backfill = backfill.into_iter();
        // A trust event this stream must not emit until it has rechecked its authority.
        let mut pending: Option<HubEventEnvelope> = None;
        // The first iteration always rechecks, covering a change that landed before or
        // during backfill loading.
        let mut recheck_due = true;
        let mut deadline = Instant::now() + interval;
        loop {
            // Recheck before emitting anything protected. Pending signals and the periodic
            // deadline are cheap to poll; the store query only runs when one is due.
            if let Some(check) = &revalidation {
                if drain_invalidations(&mut invalidations, &check.worker_id) {
                    recheck_due = true;
                }
                // A test can force the safety tick early to prove it revalidates.
                if Instant::now() >= deadline || state.take_auth_revalidation_tick() {
                    deadline = Instant::now() + interval;
                    recheck_due = true;
                }
                if recheck_due {
                    recheck_due = false;
                    // Fail closed: a lost or unreadable credential ends the stream.
                    if !reauthorize(&state, check).await {
                        return;
                    }
                }
            }

            if let Some(event) = pending.take() {
                if event.seq > last_sent {
                    last_sent = event.seq;
                    yield Ok::<Event, Infallible>(sse_event(&event));
                }
                continue;
            }
            if let Some(event) = backfill.next() {
                if event.seq > last_sent {
                    last_sent = event.seq;
                    yield Ok::<Event, Infallible>(sse_event(&event));
                }
                continue;
            }

            let until_deadline = deadline.saturating_duration_since(Instant::now());
            tokio::select! {
                received = receiver.recv() => match received {
                    Ok(event) if event.seq > last_sent => {
                        // Defer emission to the top of the loop so any authorization
                        // change (signal, forced tick, deadline) is rechecked first.
                        if names_this_worker(&event, revalidation.as_ref()) {
                            recheck_due = true;
                        }
                        pending = Some(event);
                    }
                    Ok(_) => {}
                    // A lagged event receiver cannot be replayed; end the stream so the
                    // client reloads the Snapshot instead of silently missing events.
                    Err(RecvError::Lagged(_)) | Err(RecvError::Closed) => break,
                },
                () = wait_for_invalidation(&mut invalidations, revalidation.as_ref()),
                    if revalidation.is_some() => { recheck_due = true; }
                () = tokio::time::sleep(until_deadline), if revalidation.is_some() => {}
            }
        }
    };
    let keepalive = KeepAlive::new().interval(Duration::from_secs(KEEPALIVE_SECS));
    Ok(Sse::new(stream).keep_alive(keepalive).into_response())
}

/// One Worker stream's original credential, retained only for revalidation.
struct StreamAuth {
    worker_id: WorkerId,
    token: String,
}

/// Drain buffered trust signals without blocking and report whether one targeted `target`.
///
/// A lagged receiver cannot tell which Workers it missed, so any lag forces a recheck.
fn drain_invalidations(
    invalidations: &mut tokio::sync::broadcast::Receiver<WorkerId>,
    target: &WorkerId,
) -> bool {
    let mut hit = false;
    loop {
        match invalidations.try_recv() {
            Ok(id) => hit |= &id == target,
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Lagged(_)) => hit = true,
            Err(TryRecvError::Closed) => break,
        }
    }
    hit
}

/// Resolve when a trust signal for this stream's Worker arrives.
///
/// A lagged receiver may have dropped the exact signal, so it also resolves to force a
/// recheck. An Admin stream (no `StreamAuth`) waits forever.
async fn wait_for_invalidation(
    invalidations: &mut tokio::sync::broadcast::Receiver<WorkerId>,
    auth: Option<&StreamAuth>,
) {
    let Some(auth) = auth else {
        return std::future::pending().await;
    };
    loop {
        match invalidations.recv().await {
            Ok(id) if id == auth.worker_id => return,
            Ok(_) => continue,
            Err(RecvError::Lagged(_)) => return,
            Err(RecvError::Closed) => return std::future::pending().await,
        }
    }
}

/// Whether `event` is a trust-state change for this stream's own Worker.
fn names_this_worker(event: &HubEventEnvelope, auth: Option<&StreamAuth>) -> bool {
    match auth {
        None => false,
        Some(auth) => {
            event.payload.get("workerId").and_then(|id| id.as_str())
                == Some(auth.worker_id.as_str())
                && crate::state::is_trust_event_kind(&event.kind)
        }
    }
}

/// Re-read the original credential and confirm it still grants global-read authority.
async fn reauthorize(state: &HubState, auth: &StreamAuth) -> bool {
    match state.store.reauthenticate_worker(auth.token.clone()).await {
        // The Worker must still authenticate *and* still be the same identity with a
        // global-read tier; a re-pair that reused the token cannot borrow another Worker.
        Ok(Some(worker)) => {
            worker.worker_id == auth.worker_id && worker.permission_tier.is_global()
        }
        Ok(None) | Err(_) => false,
    }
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
