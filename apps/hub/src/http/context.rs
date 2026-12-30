//! Prompt routes: Owner/Admin reads and Admin-only writes (`context.md`).

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;

use protocol::PutPromptRequest;

use crate::auth::{require_admin, require_global_reader};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{run_bounded, run_command, run_command_response};
use crate::state::{now_ms, HubState};
use crate::wakeup::prompt_changed;

pub async fn list_prompts(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    run_command_response(&state, async {
        Ok(Json(state.store.list_prompts().await?).into_response())
    })
    .await
}

pub async fn get_prompt(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    run_command_response(&state, async {
        Ok(Json(state.store.get_prompt(id).await?).into_response())
    })
    .await
}

pub async fn put_prompt(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: PutPromptRequest| async move {
            let prompt = state.store.put_prompt(id, request, now_ms()).await?;
            prompt_changed(&state, &prompt.id);
            Ok(Json(prompt).into_response())
        },
    )
    .await
}

pub async fn delete_prompt(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let response = state.store.delete_prompt(id).await?;
        prompt_changed(&state, &response.id);
        Ok(Json(response).into_response())
    })
    .await
}
