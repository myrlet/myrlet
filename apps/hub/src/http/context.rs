//! Hub-managed prompt and skill catalog routes plus scope bindings.

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;

use myrlet_protocol::{PutPromptRequest, PutSkillRequest, SetBindingsRequest};

use crate::auth::{require_admin, require_global_reader};
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{read_bounded_json, run_bounded};
use crate::state::{now_ms, HubState};

pub async fn list_prompts(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    Ok(Json(state.store.list_prompts().await?).into_response())
}

pub async fn get_prompt(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    Ok(Json(state.store.get_prompt(name).await?).into_response())
}

pub async fn put_prompt(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: PutPromptRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let prompt = state.store.put_prompt(name, request, now_ms()).await?;
        Ok(Json(prompt).into_response())
    })
    .await
}

pub async fn list_skills(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    Ok(Json(state.store.list_skills().await?).into_response())
}

pub async fn get_skill(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    Ok(Json(state.store.get_skill(name).await?).into_response())
}

pub async fn put_skill(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: PutSkillRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let skill = state.store.put_skill(name, request, now_ms()).await?;
        Ok(Json(skill).into_response())
    })
    .await
}

pub async fn get_bindings(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(scope): Path<String>,
) -> Result<Response, ApiError> {
    require_global_reader(&state, &headers).await?;
    Ok(Json(state.store.get_bindings(scope).await?).into_response())
}

pub async fn set_bindings(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(scope): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    require_admin(&state, &headers).await?;
    run_bounded(state.clone(), async move {
        let request: SetBindingsRequest = read_bounded_json(body, MAX_BODY_BYTES).await?;
        let binding = state.store.set_bindings(scope, request, now_ms()).await?;
        let response = (StatusCode::OK, Json(binding)).into_response();
        Ok(response)
    })
    .await
}
