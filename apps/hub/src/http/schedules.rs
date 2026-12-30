//! Standalone Schedule routes (`hub-api.md#schedules`).

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{CreateScheduleRequest, UpdateScheduleRequest};
use store::access::Coordinator;

use crate::auth;
use crate::config::MAX_BODY_BYTES;
use crate::error::ApiError;
use crate::http::{run_bounded, run_command};
use crate::state::{now_ms, HubState};

async fn caller(state: &HubState, headers: &HeaderMap) -> Result<Coordinator, ApiError> {
    let caller = auth::authenticate(state, headers).await?;
    super::caller_proof(caller, headers)
}

/// `GET /v1/schedules`: Schedules within the caller's visibility.
pub async fn list_schedules(
    State(state): State<HubState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let caller = caller(&state, &headers).await?;
    crate::http::read_page(&state, async {
        let schedules = state.store.list_schedules(caller).await?;
        Ok(Json(schedules).into_response())
    })
    .await
}

/// `GET /v1/schedules/{id}`: one Schedule within the caller's visibility.
pub async fn get_schedule(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = caller(&state, &headers).await?;
    let id = super::ids::schedule_id(id)?;
    crate::http::read_page(&state, async {
        let schedule = state.store.get_schedule(id, caller).await?;
        Ok(Json(schedule).into_response())
    })
    .await
}

/// `POST /v1/schedules`: create one Schedule (Admin or owner-tier Worker).
pub async fn create_schedule(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller) = crate::http::authorize_command(&state, &headers).await?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: CreateScheduleRequest| async move {
            let (schedule, event) = state
                .store
                .create_schedule(key, request, caller, now_ms())
                .await?;
            state.publish_event(event);
            Ok((StatusCode::CREATED, Json(schedule)).into_response())
        },
    )
    .await
}

/// `PATCH /v1/schedules/{id}`: edit one Schedule (Admin or owner-tier Worker).
pub async fn update_schedule(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let (key, caller) = crate::http::authorize_command(&state, &headers).await?;
    let id = super::ids::schedule_id(id)?;
    run_command(
        state.clone(),
        body,
        MAX_BODY_BYTES,
        move |request: UpdateScheduleRequest| async move {
            let (schedule, event) = state
                .store
                .update_schedule(key, id, request, caller, now_ms())
                .await?;
            state.publish_event(event);
            Ok(Json(schedule).into_response())
        },
    )
    .await
}

/// `DELETE /v1/schedules/{id}`: delete one Schedule (Admin or owner-tier Worker).
pub async fn delete_schedule(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let (key, caller) = crate::http::authorize_command(&state, &headers).await?;
    let id = super::ids::schedule_id(id)?;
    run_bounded(state.clone(), async move {
        let (response, event) = state
            .store
            .delete_schedule(key, id, caller, now_ms())
            .await?;
        state.publish_event(event);
        Ok(Json(response).into_response())
    })
    .await
}
