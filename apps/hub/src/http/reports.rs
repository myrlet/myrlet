//! Worker HTTP reporting: Harness-authored Progress, Result, Finish, and Activity.
//!
//! Every write is bound to the claiming Worker credential and to the Worker's current
//! connection token, so a superseded process cannot report.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::{
    ActivityUploadRequest, FinishReportRequest, ProgressReportRequest, ResultReportRequest, TaskId,
};

use crate::auth;
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{connection_id, read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};
use crate::wakeup::spawn_wakeup;

/// Verify the Worker credential and that it presents its current connection token.
async fn authorized_write(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<myrlet_protocol::WorkerId, ApiError> {
    let worker = auth::require_worker(state, headers).await?;
    let presented = connection_id(headers)?;
    if !state.is_current_connection(&worker.worker_id, &presented) {
        return Err(myrlet_store::StoreError::StaleWrite.into());
    }
    Ok(worker.worker_id)
}

/// `POST /v1/worker/tasks/{taskId}/progress`: latest-value Progress only.
pub async fn report_progress(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let worker_id = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: ProgressReportRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (receipt, event) = state
            .store
            .record_progress(worker_id, TaskId::new(task_id), request, now_ms())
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
    let worker_id = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: FinishReportRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (receipt, event) = state
            .store
            .record_finish(worker_id, TaskId::new(task_id), request, now_ms())
            .await?;
        state.publish_event(event);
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
    let worker_id = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: ResultReportRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (receipt, event) = state
            .store
            .record_result(worker_id, TaskId::new(task_id), request, now_ms())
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
    let worker_id = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: ActivityUploadRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let (receipt, event) = state
            .store
            .record_activity(worker_id, TaskId::new(task_id), request, now_ms())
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
