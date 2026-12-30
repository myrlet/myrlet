//! Archive and Artifact download handlers.
//!
//! Both routes authenticate with the same full-Task read rule as other private Task
//! content, run inside the Hub's bounded download permit, and conceal an absent or
//! unverifiable payload as `404`. A filesystem path is never a capability.

use std::future::Future;

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::Response;
use protocol::TaskId;

use crate::auth::authenticate;
use crate::error::ApiError;
use crate::http::ids;
use crate::http::{download_response, run_download, Download, DownloadBody};
use crate::state::HubState;

/// `GET /v1/tasks/{id}/archive`: the exact uncompressed Harness stdout bytes.
///
/// Owner/Admin may read any Task; a Worker only its own claimed Task or a Task in a Space
/// it may read. A directly related Task never exposes the archive, and an absent, partial,
/// expired, or corrupt archive is concealed as `404`.
pub async fn task_archive(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    authorized_download(&state, &caller, task_id.clone(), |state, task_id| {
        archive_response(state, task_id)
    })
    .await
}

async fn archive_response(state: HubState, task_id: TaskId) -> Result<Download, ApiError> {
    let Some(archive) = state.store.open_archive(task_id).await? else {
        return Err(ApiError::not_found());
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&archive.raw_length.to_string()).map_err(|_| ApiError::internal())?,
    );
    headers.insert(
        header::ETAG,
        HeaderValue::from_str(&format!("\"{}\"", archive.raw_sha256))
            .map_err(|_| ApiError::internal())?,
    );
    Ok(Download {
        body: DownloadBody::Archive(archive),
        headers,
    })
}

/// `GET /v1/tasks/{id}/deliverable/artifacts/{artifactId}`: one confirmed Artifact's bytes.
///
/// The same full Task read authorization as the raw archive applies. An absent, unconfirmed,
/// or unverifiable Artifact is concealed as `404`; a filesystem path is never a capability.
pub async fn task_artifact(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, artifact_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let caller = authenticate(&state, &headers).await?;
    let task_id = ids::task_id(task_id)?;
    let artifact_id = ids::artifact_id(artifact_id)?;
    authorized_download(&state, &caller, task_id.clone(), move |state, task_id| {
        artifact_response(state, task_id, artifact_id)
    })
    .await
}

/// Run one private Task-content download under the shared full-Task read rule.
///
/// Owner/Admin may read any Task; a Worker only a Task it claimed or may read in its Space,
/// and the full-read projection is required. An out-of-scope or absent payload is concealed
/// as `404`. The
/// download runs inside the Hub's bounded permit, and the response streams under it.
async fn authorized_download<F>(
    state: &HubState,
    caller: &crate::auth::Caller,
    task_id: TaskId,
    load: impl FnOnce(HubState, TaskId) -> F + Send + 'static,
) -> Result<Response, ApiError>
where
    F: Future<Output = Result<Download, ApiError>> + Send + 'static,
{
    if !caller.is_global() {
        let worker_id = caller.worker_scope()?;
        if state
            .store
            .worker_task_read(worker_id, task_id.clone())
            .await?
            .is_none()
        {
            return Err(ApiError::not_found());
        }
    }
    let (download, permit) = run_download(state.clone(), load(state.clone(), task_id)).await?;
    Ok(download_response(download, permit))
}

async fn artifact_response(
    state: HubState,
    task_id: TaskId,
    artifact_id: String,
) -> Result<Download, ApiError> {
    let root = state.config.home.hub_artifacts_dir();
    let Some(artifact) = state
        .store
        .read_artifact(root, task_id, artifact_id)
        .await?
    else {
        return Err(ApiError::not_found());
    };
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&artifact.size_bytes.to_string())
            .map_err(|_| ApiError::internal())?,
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!(
            "attachment; filename=\"{}\"",
            safe_filename(&artifact.name)
        ))
        .map_err(|_| ApiError::internal())?,
    );
    headers.insert(
        header::ETAG,
        HeaderValue::from_str(&format!("\"{}\"", artifact.sha256))
            .map_err(|_| ApiError::internal())?,
    );
    Ok(Download {
        body: DownloadBody::File {
            file: artifact.file,
            length: artifact.size_bytes,
        },
        headers,
    })
}

/// A header-safe ASCII filename: an untrusted display name never injects a header value.
fn safe_filename(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_graphic() && !matches!(character, '"' | '\\' | ';') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if safe.trim_matches('_').is_empty() {
        "artifact".to_string()
    } else {
        safe
    }
}
