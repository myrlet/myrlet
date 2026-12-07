//! Snapshot read model and the resumable SSE invalidation stream.

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::{Stream, StreamExt};
use myrlet_protocol::{HubEventEnvelope, WorkerId};
use myrlet_store::admin::{EVENT_ADMIN_CREDENTIAL_REVOKED, EVENT_ADMIN_WEB_TOKEN_CHANGED};
use myrlet_store::workers::{
    EVENT_WORKER_APPROVED, EVENT_WORKER_PAIRED, EVENT_WORKER_REVOKED, EVENT_WORKER_ROTATED,
    EVENT_WORKER_UPDATED,
};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::auth;
use crate::config::{EVENT_RETENTION_WINDOW, SNAPSHOT_MAX_TASKS};
use crate::error::ApiError;
use crate::state::{now_ms, HubState};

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
        .list_snapshot(state.online_map(), SNAPSHOT_MAX_TASKS, now_ms())
        .await?;
    Ok(Json(snapshot).into_response())
}

/// `GET /v1/events`: replay, then stream live invalidation hints deduplicated by `seq`.
///
/// A Worker principal's authority is tied to the credential it presented. The stream
/// revalidates that credential before it emits protected events: once before replay, when a
/// trust event for its Worker arrives on the same stream, and on the periodic safety tick.
/// The tick covers the whole lifecycle — replay included — so a long backfill cannot delay
/// it. Neither revocation path is atomic: frames already written to the transport are
/// delivered data, and the guarantee covers events not yet emitted. An authorization change
/// ends the stream instead of exposing a later event. The Admin principal is permanent for
/// the life of its token and never touches the store.
pub async fn events(
    State(state): State<HubState>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Result<Response, ApiError> {
    let caller = auth::require_global_reader(&state, &headers).await?;
    let cursor = resume_cursor(&headers, query.as_deref())?;
    // Retain the original credential and identity now that the headers are still available.
    let stream_auth = match &caller {
        auth::Caller::Admin(credential) => Some(StreamAuth::Admin(credential.clone())),
        auth::Caller::Worker { worker_id, .. } => {
            auth::extract_bearer(&headers).map(|token| StreamAuth::Worker {
                worker_id: worker_id.clone(),
                token: token.to_owned(),
            })
        }
    };

    // Subscribe to committed-event wakeups before reading the log, so no event committed
    // between the two is lost: the read covers everything already committed, and any later
    // commit bumps the wakeup this receiver is already listening to.
    let wakeup = state.events_tx.subscribe();
    let shutdown = state.shutdown_signal();
    let backfill = state
        .store
        .list_events_after(cursor, EVENT_RETENTION_WINDOW, EVENT_RETENTION_WINDOW)
        .await?;

    let stream = event_stream(
        state,
        stream_auth,
        cursor,
        backfill,
        wakeup,
        shutdown,
        REVALIDATE_INTERVAL,
    )
    .map(|event| Ok::<Event, Infallible>(sse_event(&event)));
    let keepalive = KeepAlive::new().interval(Duration::from_secs(KEEPALIVE_SECS));
    Ok(Sse::new(stream).keep_alive(keepalive).into_response())
}

/// Replay the committed rows after `cursor`, then re-read the durable event log whenever a
/// commit is announced, emitting rows in sequence order.
///
/// Replay and live delivery are one path: a wakeup only says "the log advanced", never what
/// to emit. Concurrent handlers that announce the newest sequence first therefore cannot
/// hide an earlier committed row, and a coalesced or reordered wakeup costs at most a
/// redundant read. One deadline covers the whole lifecycle: replay and every live batch
/// consult it between frames, so a long catch-up cannot defer a due recheck. A Worker
/// stream's tick rechecks its credential; an Admin stream has no credential and ignores it.
/// Both kinds end as soon as the Hub begins its shutdown drain. A cursor that falls outside
/// retention ends the stream; the client's reconnect then surfaces `410 CursorExpired` so it
/// reloads the Snapshot.
fn event_stream(
    state: HubState,
    stream_auth: Option<StreamAuth>,
    cursor: u64,
    backfill: Vec<HubEventEnvelope>,
    mut wakeup: watch::Receiver<u64>,
    mut shutdown: watch::Receiver<bool>,
    interval: Duration,
) -> impl Stream<Item = HubEventEnvelope> {
    async_stream::stream! {
        // A stream can be opened after the drain began: axum keeps accepting connections
        // until `shutdown_signal` finishes draining, and `GET /v1/events` does not go
        // through `run_bounded`. Such a subscriber's `changed()` would wait for a state
        // change that already happened, so end it here instead of waiting forever.
        if state.is_shutting_down() {
            return;
        }
        let mut last_sent = cursor;
        // Revalidate before the first frame too, covering a change that landed between
        // authentication and the stream starting.
        if let Some(auth) = &stream_auth {
            if !reauthorize(&state, auth).await {
                return;
            }
        }
        // Armed before replay: a long backfill must not defer the periodic recheck.
        let mut deadline = Instant::now() + interval;
        let mut tick = Box::pin(tokio::time::sleep_until(deadline));
        let mut pending = backfill.into_iter();
        loop {
            for event in pending.by_ref() {
                if event.seq <= last_sent {
                    continue;
                }
                // A drain ends the stream even mid-replay, so shutdown is never held up by
                // a long backfill.
                if state.is_shutting_down() {
                    return;
                }
                // A credential change committed since the last wakeup may sit *ahead* of this
                // pending frame in sequence order, so the per-event check below would not see
                // it yet — an already-loaded batch would replay past it. Re-read the durable
                // log after `last_sent` on each wakeup and revalidate before yielding another
                // pending frame, so a revocation ends the stream before any later protected
                // frame is written. This runs mid-replay, not only between batches.
                if stream_auth.as_ref().is_some_and(StreamAuth::needs_revalidation) {
                    let Some(auth) = stream_auth.as_ref() else { unreachable!() };
                    match state
                        .store
                        .list_events_after(
                            last_sent,
                            EVENT_RETENTION_WINDOW,
                            EVENT_RETENTION_WINDOW,
                        )
                        .await
                    {
                        Ok(committed) => {
                            if committed
                                .iter()
                                .any(|row| is_trust_event_for(row, auth))
                                && !reauthorize(&state, auth).await
                            {
                                return;
                            }
                        }
                        // Lost retention or a store failure: end fail-closed.
                        Err(_) => return,
                    }
                    if Instant::now() >= deadline {
                        deadline = Instant::now() + interval;
                        tick.as_mut().reset(deadline);
                        if !reauthorize(&state, auth).await {
                            return;
                        }
                    }
                    // Keep the batch position honest: a wakeup only says "the log advanced".
                    if let Ok(true) = wakeup.has_changed() {
                        let _ = wakeup.borrow_and_update();
                    }
                }
                if !authorized_to_emit(&state, stream_auth.as_ref(), &event).await {
                    return;
                }
                last_sent = event.seq;
                yield event;
            }
            tokio::select! {
                // The Hub's shutdown drain must not wait for an open stream, so end it.
                _ = shutdown.changed() => break,
                changed = wakeup.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
                () = &mut tick, if stream_auth.as_ref().is_some_and(StreamAuth::needs_revalidation) => {
                    deadline = Instant::now() + interval;
                    tick.as_mut().reset(deadline);
                    if !reauthorized(&state, stream_auth.as_ref()).await {
                        return;
                    }
                    continue;
                }
            }
            // The wakeup is only a hint: read every committed row after `last_sent`, in
            // durable sequence order, so a newer notification reveals earlier rows too.
            match state
                .store
                .list_events_after(last_sent, EVENT_RETENTION_WINDOW, EVENT_RETENTION_WINDOW)
                .await
            {
                Ok(events) => pending = events.into_iter(),
                // Lost retention or a store failure: end the stream. Reconnecting lets the
                // Hub answer `410 CursorExpired` so the client reloads the Snapshot.
                Err(_) => break,
            }
        }
    }
}

/// Whether the stream may emit `event`, revalidating first if it is a trust event about
/// the stream's own Worker or an Admin credential change. Unrelated events never revalidate.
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

/// Revalidate an optional stream credential: true when the stream carries none.
async fn reauthorized(state: &HubState, stream_auth: Option<&StreamAuth>) -> bool {
    match stream_auth {
        Some(auth) => reauthorize(state, auth).await,
        None => true,
    }
}

/// One stream's original credential, retained only for revalidation.
#[derive(Clone)]
enum StreamAuth {
    Worker { worker_id: WorkerId, token: String },
    Admin(auth::AdminCredential),
}

impl StreamAuth {
    /// Whether this stream must be checked against a shrinking credential.
    fn needs_revalidation(&self) -> bool {
        true
    }
}

/// Whether one event changes a Worker's trust state or global-read authorization.
///
/// `worker.updated` is a trust signal only when it names `permissionTier`: a display name
/// or role change never affects who may read the global stream.
fn is_trust_event(event: &HubEventEnvelope) -> bool {
    match event.kind.as_str() {
        kind if kind == EVENT_WORKER_REVOKED
            || kind == EVENT_WORKER_ROTATED
            || kind == EVENT_WORKER_PAIRED
            || kind == EVENT_WORKER_APPROVED =>
        {
            true
        }
        kind if kind == EVENT_WORKER_UPDATED => event
            .payload
            .get("changedFields")
            .and_then(|fields| fields.as_array())
            .is_some_and(|fields| fields.iter().any(|field| field == "permissionTier")),
        _ => false,
    }
}

/// Whether `event` is a trust-state change for this stream's own Worker.
fn is_trust_event_for(event: &HubEventEnvelope, auth: &StreamAuth) -> bool {
    match auth {
        StreamAuth::Worker { worker_id, .. } => {
            is_trust_event(event)
                && event.payload.get("workerId").and_then(|id| id.as_str())
                    == Some(worker_id.as_str())
        }
        // Any Admin credential change revalidates every Admin stream. A stream whose
        // credential is unaffected keeps validating and continues; a revoked or rotated one
        // ends. Revoke-all emits both kinds, so both CLI and Web streams are rechecked.
        StreamAuth::Admin(_) => matches!(
            event.kind.as_str(),
            kind if kind == EVENT_ADMIN_CREDENTIAL_REVOKED
                || kind == EVENT_ADMIN_WEB_TOKEN_CHANGED
        ),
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

fn sse_event(event: &HubEventEnvelope) -> Event {
    let data = serde_json::to_string(event).unwrap_or_else(|_| "{}".to_string());
    Event::default()
        .id(event.seq.to_string())
        .event(event.kind.clone())
        .data(data)
}

/// Read the resume cursor: `Last-Event-ID` wins over `?cursor=<seq>`.
///
/// Every query key must be `cursor`, and it may appear at most once. The header is still
/// authoritative when both are present, so a client can never send a cursor it did not
/// intend.
fn resume_cursor(headers: &HeaderMap, query: Option<&str>) -> Result<u64, ApiError> {
    let mut cursor = None;
    for pair in query
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
    {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        match name {
            "cursor" => {
                if cursor.replace(value).is_some() {
                    return Err(ApiError::invalid_param(
                        "cursor",
                        "duplicate query parameter: cursor",
                        "pass cursor at most once",
                    ));
                }
            }
            _ => {
                return Err(ApiError::invalid_param(
                    name,
                    format!("unknown query parameter: {name}"),
                    "check the route documentation for accepted query parameters",
                ))
            }
        }
    }
    // `Last-Event-ID` wins over `?cursor=<seq>`. A present-but-unreadable header is a bad
    // request, not an absent header: falling through to the query cursor would silently
    // resume from a position the client did not ask for.
    if let Some(value) = headers.get("last-event-id") {
        let raw = value.to_str().map_err(|_| invalid_event_cursor())?;
        return raw
            .trim()
            .parse::<u64>()
            .map_err(|_| invalid_event_cursor());
    }
    if let Some(raw) = cursor {
        return raw.parse::<u64>().map_err(|_| {
            ApiError::invalid_param(
                "cursor",
                "cursor must be an event sequence",
                "pass cursor as a nonnegative integer event sequence",
            )
        });
    }
    Ok(0)
}

/// One rejected `Last-Event-ID` header, whether its bytes or its value are unreadable.
fn invalid_event_cursor() -> ApiError {
    ApiError::invalid_param(
        "Last-Event-ID",
        "Last-Event-ID must be an event sequence",
        "send Last-Event-ID as a nonnegative integer event sequence",
    )
}

#[cfg(test)]
mod tests;
