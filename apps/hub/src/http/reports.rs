//! Worker HTTP reporting: Harness-authored Progress, Result, ordered lifecycle, and Activity.
//!
//! Every write is bound to the claiming Worker credential and to the Worker's current
//! connection token, so a superseded process cannot report. Authentication and the early
//! token check happen before the body is read; the body is then decoded before entering the
//! narrow per-Worker connection fence, which re-checks the token and commits the mutation as
//! one ordered unit against connection replacement. A request that passed the early check
//! but was superseded before its mutation therefore commits nothing.

use std::future::Future;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{
    ActivityUploadReceipt, ActivityUploadRequest, HubEventEnvelope, LifecycleEvent,
    LifecycleReceipt, LifecycleReport, LinkRegistrationReceipt, LinkRegistrationRequest,
    ProgressReceipt, ProgressReportRequest, ResultReceipt, ResultReportRequest, RoundResultReceipt,
    RoundResultReport, WorkerId,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use store::access::WorkerProof;
use store::HubStore;

use crate::auth;
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::ids;
use crate::http::{connection_id, fenced_write, read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};
use crate::wakeup::request_wakeup;

/// The authenticated Worker and the connection token it presented for a write.
pub(super) struct Authorized {
    pub(super) worker_id: WorkerId,
    /// The presented current-connection token, or `None` in direct pull-Worker HTTP mode
    /// when the Worker has no live WSS connection.
    pub(super) presented: Option<String>,
    /// Constant-time proof of the presented Worker bearer, rechecked inside the fence.
    pub(super) proof: WorkerProof,
}

/// Verify the Worker credential and reject a token that is already superseded. The request
/// body is read only after this cheap, unfenced check; the authoritative re-check happens
/// inside the fence at the mutation boundary.
pub(super) async fn authorized_write(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<Authorized, ApiError> {
    let worker = auth::require_worker(state, headers).await?;
    let bearer = auth::extract_bearer(headers).ok_or_else(ApiError::unauthorized)?;
    let proof = WorkerProof::new(worker.worker_id.clone(), bearer);
    match state.current_connection(&worker.worker_id) {
        Some(current) => {
            let presented = connection_id(headers)?;
            if presented != current {
                return Err(ApiError::superseded_connection());
            }
            Ok(Authorized {
                worker_id: worker.worker_id,
                presented: Some(presented),
                proof,
            })
        }
        None => {
            // Direct pull-Worker HTTP mode: an approved Worker with no live WSS session
            // authenticates with its Worker credential alone. If a connection token is
            // presented while no session exists, keep the existing superseded rejection.
            if headers.contains_key(protocol::CONNECTION_ID_HEADER) {
                return Err(ApiError::superseded_connection());
            }
            Ok(Authorized {
                worker_id: worker.worker_id,
                presented: None,
                proof,
            })
        }
    }
}

/// Output DTO, committed invalidations, and post-commit notification occurrences.
pub(crate) type WorkerCommit<T> = (T, Vec<HubEventEnvelope>, Vec<protocol::EventOccurrence>);

/// Read, authorize, fence, and commit one Worker HTTP write.
///
/// The operation receives the Store handle, the authenticated Worker, the decoded request,
/// and the commit timestamp. It returns the response DTO plus the events its transaction
/// committed, which this wrapper publishes only after the fenced mutation succeeds.
pub(crate) async fn worker_write<Req, Out, F, Fut>(
    state: HubState,
    headers: HeaderMap,
    body: Body,
    op: F,
) -> Result<Response, ApiError>
where
    Req: DeserializeOwned,
    Out: Serialize,
    F: FnOnce(Arc<HubStore>, WorkerId, Req, i64) -> Fut,
    Fut: Future<Output = Result<WorkerCommit<Out>, ApiError>>,
{
    let authorized = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: Req = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let worker_id = authorized.worker_id;
        let presented = authorized.presented;
        let proof = authorized.proof;
        let (output, events, notifications) =
            fenced_write(&state, &worker_id, presented.as_deref(), || {
                let store = state.store.clone();
                let worker_id = worker_id.clone();
                let proof = proof.clone();
                async move {
                    store.verify_worker_credential(proof).await?;
                    op(store, worker_id, request, now_ms()).await
                }
            })
            .await?;
        state.publish_events(events);
        for occurrence in notifications {
            state.notify(occurrence);
        }
        Ok(Json(output).into_response())
    })
    .await
}

/// Shared Worker Progress mutation used by HTTP and Remote MCP.
pub(crate) async fn record_progress_op(
    store: Arc<HubStore>,
    worker_id: WorkerId,
    task_id: protocol::TaskId,
    request: ProgressReportRequest,
    now_ms: i64,
) -> Result<WorkerCommit<ProgressReceipt>, ApiError> {
    Ok(store
        .record_progress(worker_id, task_id, request, now_ms)
        .await
        .map(|(receipt, event)| (receipt, event.into_iter().collect(), Vec::new()))?)
}

/// Shared ordered lifecycle mutation used by HTTP and Remote MCP.
pub(crate) async fn report_lifecycle_op(
    store: Arc<HubStore>,
    state: &HubState,
    worker_id: WorkerId,
    task_id: protocol::TaskId,
    request: LifecycleReport,
    now_ms: i64,
) -> Result<WorkerCommit<LifecycleReceipt>, ApiError> {
    let finish = matches!(request.event, LifecycleEvent::Finish);
    let (receipt, events, notifications) = store
        .report_lifecycle_notified(worker_id.clone(), task_id, request, now_ms)
        .await?;
    if finish && !receipt.duplicate {
        crate::wakeup::slot_released(state, &worker_id);
    }
    Ok((receipt, events, notifications))
}

/// Shared Round Result / Usage mutation used by HTTP and Remote MCP.
pub(crate) async fn record_round_result_op(
    store: Arc<HubStore>,
    worker_id: WorkerId,
    task_id: protocol::TaskId,
    number: u32,
    request: RoundResultReport,
    now_ms: i64,
) -> Result<WorkerCommit<RoundResultReceipt>, ApiError> {
    Ok(store
        .record_round_result(worker_id, task_id, number, request, now_ms)
        .await
        .map(|(receipt, events)| (receipt, events, Vec::new()))?)
}

/// Shared Task Result reconciliation used by HTTP and Remote MCP.
pub(crate) async fn record_result_op(
    store: Arc<HubStore>,
    worker_id: WorkerId,
    task_id: protocol::TaskId,
    request: ResultReportRequest,
    now_ms: i64,
) -> Result<WorkerCommit<ResultReceipt>, ApiError> {
    Ok(store
        .record_result(worker_id, task_id, request, now_ms)
        .await
        .map(|(receipt, event)| (receipt, event.into_iter().collect(), Vec::new()))?)
}

/// Shared Activity upload used by the Worker HTTP report route.
pub(crate) async fn record_activity_op(
    store: Arc<HubStore>,
    worker_id: WorkerId,
    task_id: protocol::TaskId,
    request: ActivityUploadRequest,
    now_ms: i64,
) -> Result<WorkerCommit<ActivityUploadReceipt>, ApiError> {
    Ok(store
        .record_activity(worker_id, task_id, request, now_ms)
        .await
        .map(|(receipt, event)| (receipt, event.into_iter().collect(), Vec::new()))?)
}

/// Shared Link registration used by HTTP and Remote MCP.
pub(crate) async fn register_link_op(
    store: Arc<HubStore>,
    worker_id: WorkerId,
    task_id: protocol::TaskId,
    link_id: String,
    request: LinkRegistrationRequest,
    now_ms: i64,
) -> Result<WorkerCommit<LinkRegistrationReceipt>, ApiError> {
    Ok(store
        .register_link(worker_id, task_id, link_id, request, now_ms)
        .await
        .map(|(receipt, events)| (receipt, events, Vec::new()))?)
}

/// `POST /v1/worker/tasks/{taskId}/progress`: latest-value Progress only.
pub async fn report_progress(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request, now_ms| async move {
            let task_id = ids::task_id(task_id)?;
            record_progress_op(store, worker_id, task_id, request, now_ms).await
        },
    )
    .await
}

/// `POST /v1/worker/tasks/{taskId}/lifecycle`: the one ordered lifecycle report.
///
/// The Worker reports `seq` from 1; the Hub rejects a stale, gap, or conflicting sequence
/// and ACKs the latest `seq` and digest on the claim.
pub async fn report_lifecycle(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let wake = state.clone();
    let lifecycle_state = state.clone();
    let response = worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request: protocol::LifecycleReport, now_ms| {
            let lifecycle_state = lifecycle_state.clone();
            async move {
                let task_id = ids::task_id(task_id)?;
                report_lifecycle_op(store, &lifecycle_state, worker_id, task_id, request, now_ms)
                    .await
            }
        },
    )
    .await?;
    request_wakeup(&wake);
    Ok(response)
}

/// `POST /v1/worker/tasks/{taskId}/rounds/{number}/result`: Round-owned Result text and Usage.
///
/// This is not a lifecycle report and not an Activity upload. A failure here never
/// changes Task status.
pub async fn report_round_result(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, number)): Path<(String, String)>,
    body: Body,
) -> Result<Response, ApiError> {
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request, now_ms| async move {
            let task_id = ids::task_id(task_id)?;
            let number = crate::http::query::round_number(&number)?;
            record_round_result_op(store, worker_id, task_id, number, request, now_ms).await
        },
    )
    .await
}

/// `POST /v1/worker/tasks/{taskId}/result`: reconcile the latest Markdown.
pub async fn report_result(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request, now_ms| async move {
            let task_id = ids::task_id(task_id)?;
            record_result_op(store, worker_id, task_id, request, now_ms).await
        },
    )
    .await
}

/// `POST /v1/worker/tasks/{taskId}/activity`: upload the run record, items, and Summary.
pub async fn report_activity(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request, now_ms| async move {
            let task_id = ids::task_id(task_id)?;
            record_activity_op(store, worker_id, task_id, request, now_ms).await
        },
    )
    .await
}

/// `GET /v1/worker/tasks/{taskId}/result`: current Hub copy for a comparison.
///
/// This is a read, so it needs no connection token, only the Task's own Worker credential.
pub async fn read_result(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let worker = auth::require_worker(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    let view = state.store.worker_result(worker.worker_id, task_id).await?;
    Ok(Json(view).into_response())
}

/// `DELETE /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}`.
pub async fn delete_artifact(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, artifact_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let root = state.config.home.hub_artifacts_dir();
    let uploads = state.uploads.clone();
    delete_worker_resource(state, headers, move |store, worker_id, now_ms| async move {
        let task_id = ids::task_id(task_id)?;
        let artifact_id = ids::artifact_id(artifact_id)?;
        if uploads
            .lock()
            .expect("active uploads")
            .contains(&(task_id.clone(), artifact_id.clone()))
        {
            // A foreign Worker must not be able to probe another Task's uploads.
            store.require_upload(worker_id, task_id).await?;
            return Err(ApiError::service_unavailable());
        }
        Ok(store
            .delete_artifact(root, worker_id, task_id, artifact_id, now_ms)
            .await?)
    })
    .await
}

/// `PUT /v1/worker/tasks/{taskId}/deliverable/links/{linkId}`.
pub async fn register_link(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, link_id)): Path<(String, String)>,
    body: Body,
) -> Result<Response, ApiError> {
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request: LinkRegistrationRequest, now_ms| async move {
            let task_id = ids::task_id(task_id)?;
            let link_id = ids::link_id(link_id.clone())?;
            register_link_op(store, worker_id, task_id, link_id, request, now_ms).await
        },
    )
    .await
}

/// `DELETE /v1/worker/tasks/{taskId}/deliverable/links/{linkId}`.
pub async fn delete_link(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, link_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    delete_worker_resource(state, headers, move |store, worker_id, now_ms| async move {
        let task_id = ids::task_id(task_id)?;
        let link_id = ids::link_id(link_id.clone())?;
        Ok(store
            .delete_link(worker_id, task_id, link_id, now_ms)
            .await?)
    })
    .await
}

/// Authenticate, fence, and run one Worker DELETE that returns no body.
async fn delete_worker_resource<F, Fut>(
    state: HubState,
    headers: HeaderMap,
    op: F,
) -> Result<Response, ApiError>
where
    F: FnOnce(Arc<HubStore>, WorkerId, i64) -> Fut,
    Fut: Future<Output = Result<Vec<HubEventEnvelope>, ApiError>>,
{
    let authorized = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let events = fenced_write(
            &state,
            &authorized.worker_id,
            authorized.presented.as_deref(),
            || {
                let store = state.store.clone();
                let worker_id = authorized.worker_id.clone();
                let proof = authorized.proof.clone();
                async move {
                    store.verify_worker_credential(proof).await?;
                    op(store, worker_id, now_ms()).await
                }
            },
        )
        .await?;
        state.publish_events(events);
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}
