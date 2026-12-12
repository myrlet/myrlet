//! Deliverable Artifact and Link routes. The active [`DeliverableMode`] decides whether each
//! write succeeds, retries, or is permanently rejected.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use base64::Engine;
use serde_json::{json, Value};

use protocol::{
    ArtifactChunkRequest, ArtifactRegistrationRequest, ArtifactUploadReceipt,
    LinkRegistrationReceipt, LinkRegistrationRequest, TaskId,
};

use super::auth::{bearer_ok, connection_ok, stale_write, unauthorized};
use super::server::{DeliverableMode, HubState};

/// The stub response for a Deliverable write under the active mode.
fn deliverable_rejection(mode: DeliverableMode, code: &str) -> Option<(StatusCode, Json<Value>)> {
    match mode {
        DeliverableMode::Success => None,
        DeliverableMode::Transient => Some((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "Unavailable",
                "message": "deliverable write interrupted for test"
            })),
        )),
        DeliverableMode::Reject => Some((
            StatusCode::CONFLICT,
            Json(json!({ "error": code, "message": "stub rejection" })),
        )),
    }
}

pub(super) async fn artifact_put(
    State(state): State<HubState>,
    Path((task_id, artifact_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<ArtifactRegistrationRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "ArtifactConflict") {
        return rejection;
    }
    state
        .deliverable_artifacts
        .lock()
        .unwrap()
        .insert(artifact_id.clone(), (body.size_bytes, 0));
    let receipt = ArtifactUploadReceipt {
        task_id: TaskId::new(task_id),
        artifact_id,
        received_bytes: 0,
        // A Hub that already holds the verified bytes confirms at registration.
        confirmed: state.confirm_artifacts_on_put,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("artifact receipt json")),
    )
}

pub(super) async fn artifact_chunk(
    State(state): State<HubState>,
    Path((task_id, artifact_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<ArtifactChunkRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "ArtifactConflict") {
        return rejection;
    }
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(body.data_base64.as_bytes())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "InvalidInput", "message": "chunk is not base64" })),
        );
    };
    let received_bytes = {
        let mut artifacts = state.deliverable_artifacts.lock().unwrap();
        let entry = artifacts.entry(artifact_id.clone()).or_insert((0, 0));
        entry.1 = body.offset.saturating_add(bytes.len() as u64);
        entry.1
    };
    let receipt = ArtifactUploadReceipt {
        task_id: TaskId::new(task_id),
        artifact_id,
        received_bytes,
        confirmed: false,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("artifact chunk receipt json")),
    )
}

pub(super) async fn artifact_finalize(
    State(state): State<HubState>,
    Path((task_id, artifact_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) =
        deliverable_rejection(state.deliverable_mode, "ArtifactVerificationFailed")
    {
        return rejection;
    }
    let size_bytes = state
        .deliverable_artifacts
        .lock()
        .unwrap()
        .get(&artifact_id)
        .map_or(0, |(size, _)| *size);
    let receipt = ArtifactUploadReceipt {
        task_id: TaskId::new(task_id),
        artifact_id,
        received_bytes: size_bytes,
        confirmed: true,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("artifact finalize receipt json")),
    )
}

pub(super) async fn artifact_delete(
    State(state): State<HubState>,
    Path((_task_id, artifact_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "ArtifactConflict") {
        return rejection;
    }
    state
        .deliverable_artifacts
        .lock()
        .unwrap()
        .remove(&artifact_id);
    (StatusCode::NO_CONTENT, Json(Value::Null))
}

pub(super) async fn link_put(
    State(state): State<HubState>,
    Path((task_id, link_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(_body): Json<LinkRegistrationRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "LinkConflict") {
        return rejection;
    }
    let receipt = LinkRegistrationReceipt {
        task_id: TaskId::new(task_id),
        link_id,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("link receipt json")),
    )
}

pub(super) async fn link_delete(
    State(state): State<HubState>,
    Path((_task_id, _link_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "LinkConflict") {
        return rejection;
    }
    (StatusCode::NO_CONTENT, Json(Value::Null))
}
