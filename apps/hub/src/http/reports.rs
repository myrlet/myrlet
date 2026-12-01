//! Worker HTTP reporting: Harness-authored Progress, Result, Finish, and Activity.
//!
//! Every write is bound to the claiming Worker credential and to the Worker's current
//! connection token, so a superseded process cannot report. Authentication and the early
//! token check happen before the body is read; the body is then decoded before entering the
//! narrow per-Worker connection fence, which re-checks the token and commits the mutation as
//! one ordered unit against connection replacement. A request that passed the early check
//! but was superseded before its mutation therefore commits nothing.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::{
    ActivityUploadRequest, FinishReportRequest, ProgressReportRequest, ResultReportRequest, TaskId,
    WorkerId,
};

use crate::auth;
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{connection_id, fenced_write, read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};
use crate::wakeup::spawn_wakeup;

/// The authenticated Worker and the connection token it presented for a write.
struct Authorized {
    worker_id: WorkerId,
    presented: String,
}

/// Verify the Worker credential and reject a token that is already superseded. The request
/// body is read only after this cheap, unfenced check; the authoritative re-check happens
/// inside the fence at the mutation boundary.
async fn authorized_write(state: &HubState, headers: &HeaderMap) -> Result<Authorized, ApiError> {
    let worker = auth::require_worker(state, headers).await?;
    let presented = connection_id(headers)?;
    if !state.is_current_connection(&worker.worker_id, &presented) {
        return Err(myrlet_store::StoreError::StaleWrite.into());
    }
    Ok(Authorized {
        worker_id: worker.worker_id,
        presented,
    })
}

/// `POST /v1/worker/tasks/{taskId}/progress`: latest-value Progress only.
pub async fn report_progress(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let authorized = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let task_id = TaskId::new(task_id);
        let request: ProgressReportRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let worker_id = authorized.worker_id;
        let (receipt, event) = fenced_write(&state, &worker_id, &authorized.presented, || {
            let state = state.clone();
            let worker_id = worker_id.clone();
            async move {
                state
                    .store
                    .record_progress(worker_id, task_id, request, now_ms())
                    .await
                    .map_err(ApiError::from)
            }
        })
        .await?;
        state.publish_event(event);
        Ok(Json(receipt).into_response())
    })
    .await
}

/// `POST /v1/worker/tasks/{taskId}/finish`: report that handling ended.
pub async fn report_finish(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let authorized = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let task_id = TaskId::new(task_id);
        let request: FinishReportRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let worker_id = authorized.worker_id;
        let (receipt, events) = fenced_write(&state, &worker_id, &authorized.presented, || {
            let state = state.clone();
            let worker_id = worker_id.clone();
            async move {
                state
                    .store
                    .record_finish(worker_id, task_id, request, now_ms())
                    .await
                    .map_err(ApiError::from)
            }
        })
        .await?;
        state.publish_events(events);
        spawn_wakeup(&state);
        Ok(Json(receipt).into_response())
    })
    .await
}

/// `POST /v1/worker/tasks/{taskId}/result`: reconcile the latest Markdown.
pub async fn report_result(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let authorized = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let task_id = TaskId::new(task_id);
        let request: ResultReportRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let worker_id = authorized.worker_id;
        let (receipt, event) = fenced_write(&state, &worker_id, &authorized.presented, || {
            let state = state.clone();
            let worker_id = worker_id.clone();
            async move {
                state
                    .store
                    .record_result(worker_id, task_id, request, now_ms())
                    .await
                    .map_err(ApiError::from)
            }
        })
        .await?;
        state.publish_event(event);
        Ok(Json(receipt).into_response())
    })
    .await
}

/// `POST /v1/worker/tasks/{taskId}/activity`: upload the run record, items, and Summary.
pub async fn report_activity(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let authorized = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let task_id = TaskId::new(task_id);
        let request: ActivityUploadRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let worker_id = authorized.worker_id;
        let (receipt, event) = fenced_write(&state, &worker_id, &authorized.presented, || {
            let state = state.clone();
            let worker_id = worker_id.clone();
            async move {
                state
                    .store
                    .record_activity(worker_id, task_id, request, now_ms())
                    .await
                    .map_err(ApiError::from)
            }
        })
        .await?;
        state.publish_event(event);
        Ok(Json(receipt).into_response())
    })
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
    let view = state
        .store
        .worker_result(worker.worker_id, TaskId::new(task_id))
        .await?;
    Ok(Json(view).into_response())
}
