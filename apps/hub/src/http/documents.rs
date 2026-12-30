//! Coordinator-only Document routes (`collaboration.md#coordinator-only-memory-and-space-board`).
//!
//! Both reads and writes authenticate as Admin or an Owner-tier Worker before any Document
//! or Space lookup, so an ordinary Worker receives `403` without an existence oracle.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;

use protocol::PutDocumentRequest;

use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::query;
use crate::http::{caller_proof, ids, run_command, run_command_response, task_write_credential};
use crate::state::{now_ms, HubState};

async fn document_reader(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<store::access::Coordinator, ApiError> {
    let caller = crate::auth::require_global_reader(state, headers).await?;
    caller_proof(caller, headers)
}

pub async fn get_document(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = document_reader(&state, &headers).await?;
    let id = ids::document_id(id)?;
    let metadata_only = query::document_metadata_only(query)?;
    run_command_response(&state, async {
        if metadata_only {
            Ok(Json(state.store.get_document_metadata(id, caller).await?).into_response())
        } else {
            Ok(Json(state.store.get_document(id, caller).await?).into_response())
        }
    })
    .await
}

pub async fn put_document(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let caller = task_write_credential(&state, &headers).await?;
    let id = ids::document_id(id)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: PutDocumentRequest| async move {
            let document = state
                .store
                .put_document(id, request, caller, now_ms())
                .await?;
            Ok(Json(document).into_response())
        },
    )
    .await
}

pub async fn list_document_revisions(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let caller = document_reader(&state, &headers).await?;
    let revision = query::document_revision(query)?;
    let id = ids::document_id(id)?;
    run_command_response(&state, async {
        let revisions = state
            .store
            .list_document_revisions(id, caller, revision)
            .await?;
        Ok(Json(revisions).into_response())
    })
    .await
}
