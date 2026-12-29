//! Deliverable Artifact and Link routes. The active [`DeliverableMode`] decides whether each
//! write succeeds, retries, or is permanently rejected.

use std::sync::atomic::Ordering;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use protocol::{
    ArtifactRegistrationRequest, ArtifactUploadReceipt, LinkRegistrationReceipt,
    LinkRegistrationRequest, TaskId,
};

use super::auth::{bearer_ok, connection_of, connection_ok, stale_write, unauthorized};
use super::server::{ActiveCount, ArtifactUpload, DelayedArtifactReply, DeliverableMode, HubState};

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
    axum::extract::Query(body): axum::extract::Query<ArtifactRegistrationRequest>,
    bytes: axum::body::Bytes,
) -> Response {
    if !bearer_ok(&headers) {
        return unauthorized().into_response();
    }
    state
        .artifact_connections
        .lock()
        .unwrap()
        .push(connection_of(&headers));
    if !connection_ok(&state, &headers) {
        return stale_write().into_response();
    }
    if let Some(rejection) = deliverable_rejection(state.deliverable_mode, "ArtifactConflict") {
        return rejection.into_response();
    }
    if bytes.len() as u64 != body.size_bytes || protocol::sha256_hex(&bytes) != body.sha256 {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error":"ArtifactVerificationFailed"})),
        )
            .into_response();
    }
    state.artifact_attempts.fetch_add(1, Ordering::SeqCst);
    let _active = ActiveCount::enter(&state.artifact_active, &state.artifact_peak);
    if let Some(hold) = &state.artifact_hold {
        let mut released = hold.subscribe();
        let _ = released.wait_for(|released| *released).await;
    }
    if let Some((gate, reply)) = &state.delayed_artifact_reply {
        if !state.delayed_artifact_used.swap(true, Ordering::SeqCst) {
            gate.notified().await;
            return match reply {
                DelayedArtifactReply::StaleWrite => stale_write().into_response(),
                DelayedArtifactReply::Conflict => (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error": "ArtifactConflict",
                        "message": "stub delayed domain conflict"
                    })),
                )
                    .into_response(),
                DelayedArtifactReply::Malformed => {
                    (StatusCode::CONFLICT, "not a JSON error body").into_response()
                }
            };
        }
    }
    let upload = ArtifactUpload {
        task_id: task_id.clone(),
        artifact_id: artifact_id.clone(),
        metadata: body,
        bytes: bytes.to_vec(),
    };
    {
        let mut committed = state.committed_artifacts.lock().unwrap();
        let key = (task_id.clone(), artifact_id.clone());
        if let Some(existing) = committed.get(&key) {
            if existing != &upload {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({"error":"ArtifactConflict"})),
                )
                    .into_response();
            }
        } else {
            committed.insert(key, upload.clone());
        }
    }
    state.artifact_uploads.lock().unwrap().push(upload);
    if let Some(gate) = &state.artifact_gate {
        if !state.artifact_gate_used.swap(true, Ordering::SeqCst) {
            gate.notified().await;
        }
    }
    let receipt = ArtifactUploadReceipt {
        task_id: TaskId::new(task_id).unwrap(),
        artifact_id,
        confirmed: true,
    };
    (StatusCode::OK, Json(serde_json::to_value(receipt).unwrap())).into_response()
}

pub(super) async fn artifact_delete(
    State(state): State<HubState>,
    Path((_task_id, _artifact_id)): Path<(String, String)>,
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
        task_id: TaskId::new(task_id).unwrap(),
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
