//! Authoritative snapshot and live invalidations. Reconnect starts a new view or resumes
//! from a bounded replay position.
use crate::{
    auth,
    config::SNAPSHOT_MAX_TASKS,
    error::ApiError,
    event_stream::{CatchUp, EventSubscription, PublishedEvent},
    http::query,
    state::{now_ms, HubState},
};
use axum::{
    extract::{Query, State},
    http::HeaderMap,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use futures::Stream;
use protocol::{WorkerApprovalStatus, WorkerId};
use std::{convert::Infallible, sync::Arc, time::Duration};
use tokio::sync::broadcast;

/// `GET /v1/snapshot`: consistent bounded read model of the whole Hub.
pub async fn snapshot(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    auth::require_global_reader(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let snapshot = snapshot_read(&state).await?;
        Ok(Json(snapshot).into_response())
    })
    .await
}

/// Read the same bounded Global Snapshot projection the HTTP route serves, including
/// current-connection freshness, for in-process Remote MCP tools.
pub(crate) async fn snapshot_read(state: &HubState) -> Result<protocol::GlobalSnapshot, ApiError> {
    let mut snapshot = state
        .store
        .list_snapshot(
            state.online_map(),
            state.metrics.all(),
            SNAPSHOT_MAX_TASKS,
            now_ms(),
        )
        .await?;
    let freshness = crate::http::freshness::TaskFreshness::capture(state);
    for task in &mut snapshot.tasks {
        freshness.apply_summary(task);
    }
    Ok(snapshot)
}

/// Optionally replay from `after_event` before continuing live. Without it, subscribe to
/// live invalidations only; every connection always starts with a fresh snapshot read.
pub async fn events(
    State(state): State<HubState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = auth::require_global_reader(&state, &headers).await?;
    if headers.contains_key("last-event-id") {
        return Err(ApiError::invalid_param(
            "Last-Event-ID",
            "Last-Event-ID is unsupported",
            "pass after_event to replay, or refresh the snapshot on connect",
        ));
    }
    let query = query::events(query)?;
    let stream_permit = super::acquire_ingress_permit(&state, &state.live_stream_permits)?;
    let credential = match caller {
        auth::Caller::Api(api) => StreamAuth::Admin(api.credential),
        auth::Caller::Worker { worker_id, .. } => StreamAuth::Worker {
            worker_id,
            token: auth::extract_bearer(&headers)
                .ok_or_else(ApiError::unauthorized)?
                .to_owned(),
        },
    };
    let start = match query.after_event {
        Some(after_event) => {
            StreamStart::Resume(state.events.resume(after_event, query.epoch.as_deref()))
        }
        None => StreamStart::Live(state.events.subscribe()),
    };
    Ok(Sse::new(super::hold_stream_permit(
        event_stream(state, credential, Duration::from_secs(60), start),
        stream_permit,
    ))
    .keep_alive(KeepAlive::default())
    .into_response())
}

enum StreamStart {
    Live(broadcast::Receiver<Arc<PublishedEvent>>),
    Resume(EventSubscription),
}

fn event_stream(
    state: HubState,
    auth: StreamAuth,
    interval: Duration,
    start: StreamStart,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let mut shutdown = state.shutdown_signal();
    async_stream::stream! {
        let mut tick = tokio::time::interval(interval);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Recheck after subscribing, before even a ready frame can win the select.
        tick.tick().await;
        if !reauthorize(&state, &auth).await {
            return;
        }
        let (mut rx, initial, mut cursor) = match start {
            StreamStart::Live(rx) => (rx, Vec::new(), None),
            StreamStart::Resume(subscription) => (
                subscription.receiver,
                subscription.initial,
                Some(subscription.cursor),
            ),
        };
        let mut gate = RevalidationGate::new(interval);
        for event in initial {
            match frame_for(&state, &auth, &event, &mut gate).await {
                Some(frame) => yield Ok(frame),
                None => return,
            }
        }
        while !*shutdown.borrow() {
            let message = tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                _ = tick.tick() => {
                    if !reauthorize(&state, &auth).await || *shutdown.borrow() {
                        break;
                    }
                    gate.reset();
                    None
                }
                message = rx.recv() => Some(message),
            };
            let Some(message) = message else { continue };
            match message {
                Ok(event) => {
                    if let Some(current) = cursor {
                        if event.event().event_seq <= current {
                            continue;
                        }
                        if event.event().event_seq != current + 1 {
                            if !reauthorize(&state, &auth).await || *shutdown.borrow() {
                                return;
                            }
                            gate.reset();
                            match state.events.catch_up(current) {
                                CatchUp::Events(events) => {
                                    for event in events {
                                        match frame_for(&state, &auth, &event, &mut gate).await {
                                            Some(frame) => yield Ok(frame),
                                            None => return,
                                        }
                                        cursor = Some(event.event().event_seq);
                                    }
                                }
                                CatchUp::Resync(event) => {
                                    match frame_for(&state, &auth, &event, &mut gate).await {
                                        Some(frame) => yield Ok(frame),
                                        None => return,
                                    }
                                    cursor = Some(event.event().event_seq);
                                }
                            }
                            continue;
                        }
                    }
                    match frame_for(&state, &auth, &event, &mut gate).await {
                        Some(frame) => {
                            yield Ok(frame);
                            if cursor.is_some() {
                                cursor = Some(event.event().event_seq);
                            }
                        }
                        None => return,
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    let Some(current) = cursor else { break };
                    // The skipped interval may contain a credential or tier change that
                    // cannot be inspected, so revalidate before delivering anything across it.
                    if !reauthorize(&state, &auth).await || *shutdown.borrow() {
                        return;
                    }
                    gate.reset();
                    match state.events.catch_up(current) {
                        CatchUp::Events(events) => {
                            for event in events {
                                match frame_for(&state, &auth, &event, &mut gate).await {
                                    Some(frame) => yield Ok(frame),
                                    None => return,
                                }
                                cursor = Some(event.event().event_seq);
                            }
                        }
                        CatchUp::Resync(event) => {
                            match frame_for(&state, &auth, &event, &mut gate).await {
                                Some(frame) => yield Ok(frame),
                                None => return,
                            }
                            cursor = Some(event.event().event_seq);
                        }
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }
}

/// Periodic authority revalidation that also runs inside long replay and catch-up batches.
struct RevalidationGate {
    interval: Duration,
    next_check: tokio::time::Instant,
}

impl RevalidationGate {
    fn new(interval: Duration) -> Self {
        Self {
            interval,
            next_check: tokio::time::Instant::now() + interval,
        }
    }

    fn reset(&mut self) {
        self.next_check = tokio::time::Instant::now() + self.interval;
    }

    async fn checkpoint(&mut self, state: &HubState, auth: &StreamAuth) -> bool {
        if tokio::time::Instant::now() < self.next_check {
            return true;
        }
        self.reset();
        reauthorize(state, auth).await
    }
}

/// Revalidate before emitting one frame; `None` ends the stream on lost authority or drain.
async fn frame_for(
    state: &HubState,
    auth: &StreamAuth,
    published: &PublishedEvent,
    gate: &mut RevalidationGate,
) -> Option<Event> {
    if state.is_shutting_down() {
        return None;
    }
    if !gate.checkpoint(state, auth).await {
        return None;
    }
    let event = published.event();
    if affects_authority(auth, &event.kind, &event.payload) && !reauthorize(state, auth).await {
        return None;
    }
    if state.is_shutting_down() {
        return None;
    }
    let json = published.wire_json()?;
    Some(Event::default().event(&event.kind).data(json))
}

/// One stream's original credential, retained only for revalidation.
#[derive(Clone)]
enum StreamAuth {
    Worker { worker_id: WorkerId, token: String },
    Admin(auth::AdminCredential),
}

/// Check changes to the subscriber's authority before emitting the corresponding
/// invalidation. Ordinary Task and telemetry updates require no Store work per reader.
fn affects_authority(auth: &StreamAuth, kind: &str, payload: &serde_json::Value) -> bool {
    use store::{admin, workers};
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
            ) && payload["workerId"] == worker_id.as_str()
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
            Ok(Some(worker))
                if worker.worker_id == *worker_id
                    && worker.approval == WorkerApprovalStatus::Approved
                    && worker.permission_tier.is_global()
        ),
        StreamAuth::Admin(credential) => crate::auth::revalidate_admin(state, credential)
            .await
            .is_some(),
    }
}

#[cfg(test)]
mod tests;
