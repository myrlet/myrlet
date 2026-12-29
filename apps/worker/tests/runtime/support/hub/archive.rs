//! The compressed stdout archive routes and the one already-confirmed archive fixture.

use std::sync::atomic::Ordering;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};

use protocol::{ArchiveMetadata, ArchiveReceipt, TaskId};

use super::auth::{bearer_ok, connection_ok, stale_write, unauthorized};
use super::server::{HubState, Report};

/// An archive the Hub has already confirmed and the facts it was confirmed under.
#[derive(Clone)]
pub(super) struct ConfirmedArchive {
    pub(super) compressed: Vec<u8>,
    pub(super) raw_length: u64,
    pub(super) raw_sha256: String,
}

pub(super) async fn archive_put(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    axum::extract::Query(body): axum::extract::Query<ArchiveMetadata>,
    bytes: axum::body::Bytes,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    state.archive_attempts.fetch_add(1, Ordering::SeqCst);
    let _ = state
        .archive_attempt_events
        .send((task_id.clone(), tokio::time::Instant::now()));
    if let Some((gated_task, gate)) = &state.archive_gate {
        if task_id == *gated_task
            && !state
                .archive_gate_used
                .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            gate.notified().await;
        }
    }
    if state.archive_fails.load(Ordering::SeqCst) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Unavailable", "message": "archive interrupted for test" })),
        );
    }
    if let Some(archive) = &state.initial_archive {
        let _ = state.reports.send(Report::Archive {
            task_id: task_id.clone(),
            compressed: archive.compressed.clone(),
            raw_length: body.raw_length,
            raw_sha256: body.raw_sha256.clone(),
        });
        if body.raw_length == archive.raw_length && body.raw_sha256 == archive.raw_sha256 {
            let receipt = ArchiveReceipt {
                task_id: TaskId::new(task_id).unwrap(),
                confirmed: true,
            };
            return (
                StatusCode::OK,
                Json(serde_json::to_value(receipt).expect("archive finalize receipt json")),
            );
        }
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "ArchiveConflict",
                "message": "the confirmed archive differs from the local stdout"
            })),
        );
    }
    let compressed = bytes.to_vec();
    let _ = state.reports.send(Report::Archive {
        task_id: task_id.clone(),
        compressed,
        raw_length: body.raw_length,
        raw_sha256: body.raw_sha256.clone(),
    });
    let receipt = ArchiveReceipt {
        task_id: TaskId::new(task_id).unwrap(),
        confirmed: true,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("archive finalize receipt json")),
    )
}
