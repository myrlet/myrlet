//! Whole-object binary writes. The connection fence covers publication only.
use super::{
    fenced_write, ids,
    reports::{authorized_write, Authorized},
    run_download_with_limit,
};
use crate::{
    error::ApiError,
    state::{now_ms, HubState},
};
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap},
    response::{IntoResponse, Response},
    Json,
};
use futures::StreamExt;
use protocol::{
    ArchiveMetadata, ArtifactRegistrationRequest, TaskId, MAX_ARCHIVE_COMPRESSED_BYTES,
    MAX_ARCHIVE_UNCOMPRESSED_BYTES, MAX_ARTIFACT_BYTES,
};
use store::{archive::VerifiedArchive, deliverable::VerifiedArtifact};
use tokio::io::AsyncWriteExt;

struct Publication {
    state: HubState,
    key: (TaskId, String),
}
impl Drop for Publication {
    fn drop(&mut self) {
        self.state
            .uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key);
    }
}

enum Upload {
    Archive(ArchiveMetadata),
    Artifact(String, ArtifactRegistrationRequest),
}

impl Upload {
    fn over_limit(&self) -> ApiError {
        match self {
            Self::Archive(_) => store::StoreError::ArchiveTooLarge.into(),
            Self::Artifact(..) => store::StoreError::ArtifactVerificationFailed.into(),
        }
    }
}

pub(super) async fn archive(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task): Path<String>,
    query: Result<Query<ArchiveMetadata>, axum::extract::rejection::QueryRejection>,
    body: Body,
) -> Result<Response, ApiError> {
    let auth = authorized_write(&state, &headers).await?;
    let Query(metadata) = query.map_err(|_| ApiError::bad_request("invalid archive metadata"))?;
    receive(
        state,
        auth,
        headers,
        ids::task_id(task)?,
        Upload::Archive(metadata),
        body,
    )
    .await
}

pub(super) async fn artifact(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task, id)): Path<(String, String)>,
    query: Result<Query<ArtifactRegistrationRequest>, axum::extract::rejection::QueryRejection>,
    body: Body,
) -> Result<Response, ApiError> {
    let auth = authorized_write(&state, &headers).await?;
    let Query(metadata) = query.map_err(|_| ApiError::bad_request("invalid artifact metadata"))?;
    receive(
        state,
        auth,
        headers,
        ids::task_id(task)?,
        Upload::Artifact(ids::artifact_id(id)?, metadata),
        body,
    )
    .await
}

async fn receive(
    state: HubState,
    auth: Authorized,
    headers: HeaderMap,
    task: TaskId,
    upload: Upload,
    body: Body,
) -> Result<Response, ApiError> {
    let worker = auth.worker_id.clone();
    let proof = auth.proof.clone();
    state
        .store
        .require_upload(worker.clone(), task.clone())
        .await?;
    let reservation = if let Upload::Artifact(id, _) = &upload {
        let key = (task.clone(), id.clone());
        if !state
            .uploads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(key.clone())
        {
            return Err(ApiError::service_unavailable());
        }
        Some(Publication {
            state: state.clone(),
            key,
        })
    } else {
        None
    };
    let limit = match &upload {
        Upload::Archive(meta) => {
            if meta.raw_length > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
                return Err(store::StoreError::ArchiveTooLarge.into());
            }
            MAX_ARCHIVE_COMPRESSED_BYTES
        }
        Upload::Artifact(_, meta) => {
            if meta.size_bytes > MAX_ARTIFACT_BYTES {
                return Err(store::StoreError::ArtifactTooLarge.into());
            }
            meta.validate().map_err(|e| {
                ApiError::invalid_field(
                    "metadata",
                    e.to_string(),
                    "use a display basename, valid size and SHA-256",
                )
            })?;
            meta.size_bytes
        }
    };
    if headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        != Some("application/octet-stream")
    {
        return Err(ApiError::bad_request("expected application/octet-stream"));
    }
    if headers
        .get(header::CONTENT_LENGTH)
        .and_then(|h| h.to_str().ok()?.parse::<u64>().ok())
        .is_some_and(|len| len > limit)
    {
        return Err(upload.over_limit());
    }
    let (response, _permit) =
        run_download_with_limit(state.clone(), protocol::UPLOAD_TIMEOUT, async move {
            let _reservation = reservation;
            let artifact_root = state.config.home.hub_artifacts_dir();
            let archive_upload = matches!(upload, Upload::Archive(_));
            let staging_root = if archive_upload {
                state.config.home.hub_archives_dir()
            } else {
                artifact_root.clone()
            };
            protocol::ensure_private_dir(staging_root.parent().ok_or_else(ApiError::internal)?)
                .map_err(|_| ApiError::internal())?;
            protocol::ensure_private_dir(&staging_root).map_err(|_| ApiError::internal())?;
            let mut builder = tempfile::Builder::new();
            builder.prefix(".myrlet-upload-").rand_bytes(24);
            if archive_upload {
                builder.suffix(".part");
            }
            let (file, path) = builder
                .tempfile_in(&staging_root)
                .map_err(|_| ApiError::internal())?
                .into_parts();
            let mut staged = tokio::fs::File::from_std(file);
            let mut stream = body.into_data_stream();
            tokio::time::timeout(protocol::UPLOAD_TIMEOUT, async {
                let mut received = 0u64;
                while let Some(chunk) =
                    tokio::time::timeout(std::time::Duration::from_secs(30), stream.next())
                        .await
                        .map_err(|_| ApiError::request_timeout())?
                {
                    let chunk = chunk.map_err(|_| ApiError::bad_request("incomplete upload"))?;
                    received += chunk.len() as u64;
                    if received > limit {
                        return Err(upload.over_limit());
                    }
                    staged
                        .write_all(&chunk)
                        .await
                        .map_err(|_| ApiError::internal())?;
                }
                staged.flush().await.map_err(|_| ApiError::internal())?;
                staged.sync_all().await.map_err(|_| ApiError::internal())
            })
            .await
            .map_err(|_| ApiError::request_timeout())??;
            drop(staged);
            let store = state.store.clone();
            let claimant = worker.clone();
            let presented = auth.presented.clone();
            let (response, event) = match upload {
                Upload::Archive(meta) => {
                    let verified = tokio::task::spawn_blocking(move || {
                        VerifiedArchive::verify_staged(path, meta)
                    })
                    .await
                    .map_err(|_| ApiError::internal())??;
                    fenced_write(&state, &worker, presented.as_deref(), || {
                        let store = store.clone();
                        let claimant = claimant.clone();
                        let proof = proof.clone();
                        async move {
                            store.verify_worker_credential(proof).await?;
                            let (receipt, event) = store
                                .publish_archive(claimant, task, verified, now_ms())
                                .await?;
                            Ok((Json(receipt).into_response(), event))
                        }
                    })
                    .await?
                }
                Upload::Artifact(id, meta) => {
                    let verified =
                        tokio::task::spawn_blocking(move || VerifiedArtifact::verify(path, meta))
                            .await
                            .map_err(|_| ApiError::internal())??;
                    fenced_write(&state, &worker, presented.as_deref(), || {
                        let store = store.clone();
                        let claimant = claimant.clone();
                        let proof = proof.clone();
                        async move {
                            store.verify_worker_credential(proof).await?;
                            let (receipt, event) = store
                                .publish_artifact(
                                    artifact_root,
                                    claimant,
                                    task,
                                    id,
                                    verified,
                                    now_ms(),
                                )
                                .await?;
                            Ok((Json(receipt).into_response(), event))
                        }
                    })
                    .await?
                }
            };
            state.publish_event(event);
            Ok(response)
        })
        .await?;
    Ok(response)
}
