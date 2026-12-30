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

/// A response that fails while the client reads its body, modelling a network drop.
fn dropped_response() -> Response {
    let body = axum::body::Body::from_stream(futures::stream::once(async {
        Err::<axum::body::Bytes, std::io::Error>(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "stub Deliverable response dropped",
        ))
    }));
    (StatusCode::OK, body).into_response()
}

/// The stub response for a Deliverable write under the active mode.
fn deliverable_rejection(mode: DeliverableMode, code: &str) -> Option<Response> {
    match mode {
        DeliverableMode::Success
        | DeliverableMode::MismatchTask
        | DeliverableMode::MismatchId
        | DeliverableMode::Unconfirmed => None,
        DeliverableMode::Transient => Some(
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": "Unavailable",
                    "message": "deliverable write interrupted for test"
                })),
            )
                .into_response(),
        ),
        DeliverableMode::Drop => Some(dropped_response()),
        DeliverableMode::Reject => Some(
            (
                StatusCode::CONFLICT,
                Json(json!({ "error": code, "message": "stub rejection" })),
            )
                .into_response(),
        ),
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
    let mode = *state.deliverable_mode.lock().unwrap();
    state.artifact_attempts.fetch_add(1, Ordering::SeqCst);
    if let Some(rejection) = deliverable_rejection(mode, "ArtifactConflict") {
        return rejection;
    }
    if bytes.len() as u64 != body.size_bytes || protocol::sha256_hex(&bytes) != body.sha256 {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error":"ArtifactVerificationFailed"})),
        )
            .into_response();
    }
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
    let receipt = match mode {
        DeliverableMode::MismatchTask => ArtifactUploadReceipt {
            task_id: TaskId::new("0000000000000002").unwrap(),
            artifact_id: artifact_id.clone(),
            confirmed: true,
        },
        DeliverableMode::MismatchId => ArtifactUploadReceipt {
            task_id: TaskId::new(task_id).unwrap(),
            artifact_id: "art_other".to_owned(),
            confirmed: true,
        },
        DeliverableMode::Unconfirmed => ArtifactUploadReceipt {
            task_id: TaskId::new(task_id).unwrap(),
            artifact_id,
            confirmed: false,
        },
        _ => ArtifactUploadReceipt {
            task_id: TaskId::new(task_id).unwrap(),
            artifact_id,
            confirmed: true,
        },
    };
    (StatusCode::OK, Json(serde_json::to_value(receipt).unwrap())).into_response()
}

pub(super) async fn artifact_delete(
    State(state): State<HubState>,
    Path((_task_id, _artifact_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if !bearer_ok(&headers) {
        return unauthorized().into_response();
    }
    if !connection_ok(&state, &headers) {
        return stale_write().into_response();
    }
    let mode = *state.deliverable_mode.lock().unwrap();
    state
        .artifact_delete_attempts
        .fetch_add(1, Ordering::SeqCst);
    if let Some(rejection) = deliverable_rejection(mode, "ArtifactConflict") {
        return rejection;
    }
    (StatusCode::NO_CONTENT, Json(Value::Null)).into_response()
}

pub(super) async fn link_put(
    State(state): State<HubState>,
    Path((task_id, link_id)): Path<(String, String)>,
    headers: HeaderMap,
    Json(_body): Json<LinkRegistrationRequest>,
) -> Response {
    if !bearer_ok(&headers) {
        return unauthorized().into_response();
    }
    if !connection_ok(&state, &headers) {
        return stale_write().into_response();
    }
    let mode = *state.deliverable_mode.lock().unwrap();
    state.link_attempts.fetch_add(1, Ordering::SeqCst);
    if let Some(rejection) = deliverable_rejection(mode, "LinkConflict") {
        return rejection;
    }
    let receipt = match mode {
        DeliverableMode::MismatchTask => LinkRegistrationReceipt {
            task_id: TaskId::new("0000000000000002").unwrap(),
            link_id,
        },
        DeliverableMode::MismatchId => LinkRegistrationReceipt {
            task_id: TaskId::new(task_id).unwrap(),
            link_id: "lnk_other".to_owned(),
        },
        _ => LinkRegistrationReceipt {
            task_id: TaskId::new(task_id).unwrap(),
            link_id,
        },
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("link receipt json")),
    )
        .into_response()
}

pub(super) async fn link_delete(
    State(state): State<HubState>,
    Path((_task_id, _link_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if !bearer_ok(&headers) {
        return unauthorized().into_response();
    }
    if !connection_ok(&state, &headers) {
        return stale_write().into_response();
    }
    let mode = *state.deliverable_mode.lock().unwrap();
    state.link_delete_attempts.fetch_add(1, Ordering::SeqCst);
    if let Some(rejection) = deliverable_rejection(mode, "LinkConflict") {
        return rejection;
    }
    (StatusCode::NO_CONTENT, Json(Value::Null)).into_response()
}
