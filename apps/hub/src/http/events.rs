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
use tokio::sync::watch;
use tokio::time::Instant;

use crate::auth;
use crate::config::{EVENT_RETENTION_WINDOW, SNAPSHOT_MAX_TASKS};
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
    let shutdown = state.shutdown_signal();
    let backfill = state
        .store
        .list_events_after(cursor, BACKFILL_LIMIT, EVENT_RETENTION_WINDOW)
        .await?;

    let stream = event_stream(
        state,
        stream_auth,
        cursor,
        backfill,
        receiver,
        shutdown,
        REVALIDATE_INTERVAL,
    );
    let keepalive = KeepAlive::new().interval(Duration::from_secs(KEEPALIVE_SECS));
    Ok(Sse::new(stream).keep_alive(keepalive).into_response())
}

/// Replay `backfill`, then stream live events, revalidating a Worker stream's credential
/// before emitting anything it may no longer be allowed to see.
///
/// One deadline covers the whole lifecycle: the replay consults it between frames, so a
/// long backfill cannot defer a due recheck, and the same timer then drives the live loop.
/// A Worker stream's tick rechecks its credential; an Admin stream has no credential and
/// ignores it. Both kinds end as soon as the Hub begins its shutdown drain.
fn event_stream(
    state: HubState,
    stream_auth: Option<StreamAuth>,
    cursor: u64,
    backfill: Vec<HubEventEnvelope>,
    mut receiver: broadcast::Receiver<HubEventEnvelope>,
    mut shutdown: watch::Receiver<bool>,
    interval: Duration,
) -> impl Stream<Item = Result<Event, Infallible>> {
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
        // Armed before replay: a long backfill must not defer the periodic recheck. A plain
        // deadline check between frames is enough here, and avoids racing the live
        // receiver; the same instant then arms the live loop's timer below.
        let mut deadline = Instant::now() + interval;
        let mut tick = Box::pin(tokio::time::sleep_until(deadline));
        for event in backfill {
            if event.seq <= last_sent {
                continue;
            }
            // A drain ends the stream even mid-replay, so shutdown is never held up by a
            // long backfill.
            if state.is_shutting_down() {
                return;
            }
            if stream_auth.is_some() && Instant::now() >= deadline {
                deadline = Instant::now() + interval;
                tick.as_mut().reset(deadline);
                if !reauthorized(&state, stream_auth.as_ref()).await {
                    return;
                }
            }
            if !authorized_to_emit(&state, stream_auth.as_ref(), &event).await {
                return;
            }
            last_sent = event.seq;
            yield Ok::<Event, Infallible>(sse_event(&event));
        }
        loop {
            let received = tokio::select! {
                // The Hub's shutdown drain must not wait for an open stream, so end it.
                _ = shutdown.changed() => break,
                received = receiver.recv() => received,
                () = &mut tick, if stream_auth.is_some() => {
                    deadline = Instant::now() + interval;
                    tick.as_mut().reset(deadline);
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

/// Whether one event changes a Worker's trust state or global-read authorization.
///
/// `worker.updated` is a trust signal only when it names `permissionTier`: a display name
/// or role change never affects who may read the global stream.
fn is_trust_event(event: &HubEventEnvelope) -> bool {
    match event.kind.as_str() {
        "worker.revoked" | "worker.rotated" | "worker.paired" | "worker.approved" => true,
        "worker.updated" => event
            .payload
            .get("changedFields")
            .and_then(|fields| fields.as_array())
            .is_some_and(|fields| fields.iter().any(|field| field == "permissionTier")),
        _ => false,
    }
}

/// Whether `event` is a trust-state change for this stream's own Worker.
fn is_trust_event_for(event: &HubEventEnvelope, auth: &StreamAuth) -> bool {
    is_trust_event(event)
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
    use myrlet_protocol::{MyrletHome, PermissionTier, WorkerId, WorkerUpdateRequest};

    use super::*;
    use crate::config::HubConfig;

    fn test_state() -> (HubState, WorkerId) {
        let home = tempfile::tempdir().unwrap();
        let config = HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            admin_token: "admin".into(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
        };
        let store = Arc::new(myrlet_store::HubStore::open_in_memory().unwrap());
        let state = HubState::new(config, store, "hub_test".to_string());
        let worker_id = WorkerId::new("wkr_000000000000");
        (state, worker_id)
    }

    /// The drain must take effect even when no SSE stream is open to observe it.
    #[tokio::test]
    async fn shutdown_is_observed_without_any_open_stream() {
        let (state, _) = test_state();
        assert!(!state.is_shutting_down());
        state.begin_shutdown();
        assert!(state.is_shutting_down());
        assert!(*state.shutdown_signal().borrow());
    }

    /// A stream opened after the drain began must end immediately, not wait for a change.
    ///
    /// `watch::Receiver::changed()` only reports a change that happens after subscribing,
    /// so a late subscriber would otherwise wait forever and keep the Hub alive past its
    /// drain budget.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_ends_a_stream_created_after_drain_began() {
        let (state, _worker_id) = test_state();
        state.begin_shutdown();
        let cursor = state.store.latest_seq().await.unwrap();
        // No backfill and no live event: only the shutting-down check can end this stream.
        let stream = event_stream(
            state.clone(),
            None,
            cursor,
            Vec::new(),
            state.events_tx.subscribe(),
            state.shutdown_signal(),
            Duration::from_secs(300),
        );
        tokio::pin!(stream);
        let ended = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("a stream created during the drain must end instead of hanging");
        assert!(
            ended.is_none(),
            "a stream created during the drain ends without a frame"
        );
    }

    /// An owner-tier Worker credential already bound in the store.
    async fn owner(state: &HubState, worker_id: &WorkerId) -> StreamAuth {
        let token = "owner-credential".to_string();
        state
            .store
            .pair_with_credential(worker_id.clone(), token.clone(), 1)
            .await
            .unwrap();
        state
            .store
            .update_worker_attributes(
                worker_id.clone(),
                WorkerUpdateRequest {
                    permission_tier: Some(PermissionTier::Owner),
                    ..Default::default()
                },
                1,
            )
            .await
            .unwrap();
        StreamAuth {
            worker_id: worker_id.clone(),
            token,
        }
    }

    /// One openable Task, so a test can publish a live event through the store.
    fn task_definition(title: &str) -> myrlet_protocol::TaskDefinition {
        myrlet_protocol::TaskDefinition {
            client_ref: None,
            parent_task_id: None,
            source_task_id: None,
            dependencies: Vec::new(),
            category: "test".into(),
            tags: Vec::new(),
            title: title.into(),
            prompt: "p".into(),
            input: None,
            expected_output: None,
            external_references: Vec::new(),
            routing: Default::default(),
            execution: Default::default(),
            metadata: Default::default(),
        }
    }

    /// The safety tick must end a Worker stream whose authority changed with no trust event.
    ///
    /// The stream is established and proven live first; only then is the Worker demoted
    /// straight in the store. The initial check and the trust-event path cannot see that,
    /// so the stream can only end on the periodic recheck.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_safety_tick_ends_a_stream_that_lost_authority_silently() {
        let (state, worker_id) = test_state();
        let auth = owner(&state, &worker_id).await;

        let cursor = state.store.latest_seq().await.unwrap();
        let stream = event_stream(
            state.clone(),
            Some(auth),
            cursor,
            Vec::new(),
            state.events_tx.subscribe(),
            state.shutdown_signal(),
            // A tick that fires well before the demotion still reauthorizes successfully,
            // so only the tick after the demotion ends the stream.
            Duration::from_millis(50),
        );
        tokio::pin!(stream);

        // Prove the stream is operational: it delivers a live frame, so the pre-replay
        // check passed and it is not already dead.
        let (_, event, _) = state
            .store
            .create_task("live-key".into(), task_definition("live"), None, 2)
            .await
            .unwrap();
        state.publish_event(event);
        let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("an authorized stream delivers a committed event");
        assert!(
            matches!(first, Some(Ok(_))),
            "the live event reaches the stream: {first:?}"
        );

        // Demote at the store: no trust event is published, so only the tick can see it.
        state
            .store
            .update_worker_attributes(
                worker_id.clone(),
                WorkerUpdateRequest {
                    permission_tier: Some(PermissionTier::Worker),
                    ..Default::default()
                },
                3,
            )
            .await
            .unwrap();

        let ended = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("the safety tick must fire");
        assert!(
            ended.is_none(),
            "a lost-authority stream ends without a frame"
        );
    }

    /// The deadline is consulted while the stream is still replaying, not only afterwards.
    ///
    /// The first replayed frame is delivered while authority is intact; the Worker is then
    /// demoted with no trust event and nothing is ever published to the live receiver. Only
    /// a replay-phase recheck can stop the remaining frames.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_safety_tick_revalidates_during_backfill() {
        let (state, worker_id) = test_state();
        let auth = owner(&state, &worker_id).await;
        let cursor = state.store.latest_seq().await.unwrap();

        let receiver = state.events_tx.subscribe();
        let backfill: Vec<HubEventEnvelope> = (cursor + 1..=cursor + 64)
            .map(|seq| HubEventEnvelope {
                seq,
                kind: "task.queued".into(),
                created_at_ms: 1,
                payload: serde_json::json!({ "taskId": "tsk_far" }),
            })
            .collect();
        let stream = event_stream(
            state.clone(),
            Some(auth),
            cursor,
            backfill,
            receiver,
            state.shutdown_signal(),
            // Already due: every replayed frame consults it.
            Duration::ZERO,
        );
        tokio::pin!(stream);

        let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("the replay delivers its first frame");
        assert!(
            matches!(first, Some(Ok(_))),
            "the first replayed frame is delivered: {first:?}"
        );

        // Demote at the store: no trust event is published, so only the deadline can see it.
        state
            .store
            .update_worker_attributes(
                worker_id.clone(),
                WorkerUpdateRequest {
                    permission_tier: Some(PermissionTier::Worker),
                    ..Default::default()
                },
                3,
            )
            .await
            .unwrap();

        let ended = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .expect("the deadline must be checked during replay");
        assert!(
            ended.is_none(),
            "the replay stops instead of delivering the remaining frames"
        );
    }

    /// An Admin stream (no credential) ignores the periodic tick and keeps running.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_admin_stream_ignores_the_safety_tick() {
        let (state, _worker_id) = test_state();
        let cursor = state.store.latest_seq().await.unwrap();
        let stream = event_stream(
            state.clone(),
            None,
            cursor,
            Vec::new(),
            state.events_tx.subscribe(),
            state.shutdown_signal(),
            Duration::from_millis(20),
        );
        tokio::pin!(stream);
        let next = tokio::time::timeout(Duration::from_millis(150), stream.next()).await;
        assert!(next.is_err(), "an idle Admin stream never ends on the tick");
    }
}
