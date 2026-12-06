//! Worker HTTP reporting: Harness-authored Progress, Result, Finish, and Activity.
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
use myrlet_protocol::{
    ArtifactChunkRequest, ArtifactFinalizeRequest, ArtifactRegistrationRequest, HubEventEnvelope,
    LinkRegistrationRequest, WorkerId,
};
use myrlet_store::HubStore;
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::auth;
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::ids;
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
        return Err(ApiError::superseded_connection());
    }
    Ok(Authorized {
        worker_id: worker.worker_id,
        presented,
    })
}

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
    Fut: Future<Output = Result<(Out, Vec<HubEventEnvelope>), ApiError>>,
{
    let authorized = authorized_write(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: Req = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let worker_id = authorized.worker_id;
        let presented = authorized.presented;
        let (output, events) = fenced_write(&state, &worker_id, &presented, || {
            let store = state.store.clone();
            let worker_id = worker_id.clone();
            async move { op(store, worker_id, request, now_ms()).await }
        })
        .await?;
        state.publish_events(events);
        Ok(Json(output).into_response())
    })
    .await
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
            Ok(store
                .record_progress(worker_id, task_id, request, now_ms)
                .await
                .map(|(receipt, event)| (receipt, event.into_iter().collect()))?)
        },
    )
    .await
}

/// `POST /v1/worker/tasks/{taskId}/finish`: report that handling ended.
pub async fn report_finish(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let wake = state.clone();
    let response = worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request, now_ms| async move {
            let task_id = ids::task_id(task_id)?;
            Ok(store
                .record_finish(worker_id, task_id, request, now_ms)
                .await?)
        },
    )
    .await?;
    spawn_wakeup(&wake);
    Ok(response)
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
            Ok(store
                .record_result(worker_id, task_id, request, now_ms)
                .await
                .map(|(receipt, event)| (receipt, event.into_iter().collect()))?)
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
            Ok(store
                .record_activity(worker_id, task_id, request, now_ms)
                .await
                .map(|(receipt, event)| (receipt, event.into_iter().collect()))?)
        },
    )
    .await
}

/// `POST /v1/worker/tasks/{taskId}/archive/chunks`: append one compressed stdout chunk.
pub async fn report_archive_chunk(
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
            Ok(store
                .record_archive_chunk(worker_id, task_id, request, now_ms)
                .await
                .map(|receipt| (receipt, Vec::new()))?)
        },
    )
    .await
}

/// `POST /v1/worker/tasks/{taskId}/archive/finalize`: verify and confirm the one archive.
pub async fn report_archive_finalize(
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
            Ok(store
                .finalize_archive(worker_id, task_id, request, now_ms)
                .await
                .map(|(receipt, event)| (receipt, event.into_iter().collect()))?)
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

/// `PUT /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}`.
pub async fn register_artifact(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, artifact_id)): Path<(String, String)>,
    body: Body,
) -> Result<Response, ApiError> {
    let root = state.config.home.hub_artifacts_dir();
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request: ArtifactRegistrationRequest, now_ms| async move {
            let task_id = ids::task_id(task_id)?;
            let artifact_id = ids::artifact_id(artifact_id.clone())?;
            Ok(store
                .register_artifact(root, worker_id, task_id, artifact_id, request, now_ms)
                .await?)
        },
    )
    .await
}

/// `POST /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}/chunks`.
pub async fn report_artifact_chunk(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, artifact_id)): Path<(String, String)>,
    body: Body,
) -> Result<Response, ApiError> {
    let root = state.config.home.hub_artifacts_dir();
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, request: ArtifactChunkRequest, now_ms| async move {
            let task_id = ids::task_id(task_id)?;
            let artifact_id = ids::artifact_id(artifact_id.clone())?;
            Ok(store
                .record_artifact_chunk(root, worker_id, task_id, artifact_id, request, now_ms)
                .await
                .map(|receipt| (receipt, Vec::new()))?)
        },
    )
    .await
}

/// `POST /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}/finalize`.
pub async fn finalize_artifact(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, artifact_id)): Path<(String, String)>,
    body: Body,
) -> Result<Response, ApiError> {
    let root = state.config.home.hub_artifacts_dir();
    worker_write(
        state,
        headers,
        body,
        move |store, worker_id, _request: ArtifactFinalizeRequest, now_ms| async move {
            let task_id = ids::task_id(task_id)?;
            let artifact_id = ids::artifact_id(artifact_id.clone())?;
            Ok(store
                .finalize_artifact(root, worker_id, task_id, artifact_id, now_ms)
                .await?)
        },
    )
    .await
}

/// `DELETE /v1/worker/tasks/{taskId}/deliverable/artifacts/{artifactId}`.
pub async fn delete_artifact(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, artifact_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let root = state.config.home.hub_artifacts_dir();
    delete_worker_resource(state, headers, move |store, worker_id, now_ms| async move {
        let task_id = ids::task_id(task_id)?;
        let artifact_id = ids::artifact_id(artifact_id.clone())?;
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
            Ok(store
                .register_link(worker_id, task_id, link_id, request, now_ms)
                .await?)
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
    let worker = auth::require_worker(&state, &headers).await?;
    let presented = connection_id(&headers)?;
    run_bounded(state.clone(), async move {
        let events = fenced_write(&state, &worker.worker_id, &presented, || {
            let store = state.store.clone();
            let worker_id = worker.worker_id.clone();
            async move { op(store, worker_id, now_ms()).await }
        })
        .await?;
        state.publish_events(events);
        Ok(StatusCode::NO_CONTENT.into_response())
    })
    .await
}
