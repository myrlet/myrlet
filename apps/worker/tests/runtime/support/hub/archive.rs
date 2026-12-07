//! The compressed stdout archive routes and the one already-confirmed archive fixture.

use std::sync::atomic::Ordering;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use base64::Engine;
use serde_json::{json, Value};

use myrlet_protocol::{
    ArchiveChunkReceipt, ArchiveChunkRequest, ArchiveFinalizeReceipt, ArchiveFinalizeRequest,
    TaskId,
};

use super::auth::{bearer_ok, connection_ok, stale_write, unauthorized};
use super::server::{HubState, Report};

/// An archive the Hub has already confirmed and the facts it was confirmed under.
#[derive(Clone)]
pub(super) struct ConfirmedArchive {
    pub(super) compressed: Vec<u8>,
    pub(super) raw_length: u64,
    pub(super) raw_sha256: String,
}

/// Accept one compressed archive chunk, appending a contiguous prefix.
pub(super) async fn archive_chunks(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ArchiveChunkRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    state.archive_attempts.fetch_add(1, Ordering::SeqCst);
    if state.archive_fails.load(Ordering::SeqCst) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Unavailable", "message": "archive interrupted for test" })),
        );
    }
    if let Some(archive) = &state.initial_archive {
        // A confirmed archive is immutable; the Hub ignores further chunks but reports the
        // confirmed state so the Worker still has to finalize against its own local facts.
        let receipt = ArchiveChunkReceipt {
            task_id: TaskId::new(task_id),
            received_bytes: archive.compressed.len() as u64,
            confirmed: true,
        };
        return (
            StatusCode::OK,
            Json(serde_json::to_value(receipt).expect("archive chunk receipt json")),
        );
    }
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(body.data_base64.as_bytes())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "InvalidInput", "message": "chunk is not base64" })),
        );
    };
    let received_bytes = {
        let mut archives = state.archives.lock().unwrap();
        let entry = archives.entry(task_id.clone()).or_default();
        let offset = usize::try_from(body.offset).unwrap_or(usize::MAX);
        let prefix_matches = offset >= entry.len() || {
            let overlap = entry.len().min(offset.saturating_add(bytes.len())) - offset;
            entry[offset..offset + overlap] == bytes[..overlap]
        };
        if offset == 0 && !entry.is_empty() && !prefix_matches {
            // Mirror the Hub: an offset-zero chunk replaces a conflicting unconfirmed prefix.
            *entry = bytes;
        } else if offset == entry.len() {
            entry.extend_from_slice(&bytes);
        } else if offset < entry.len() {
            let end = offset.saturating_add(bytes.len()).min(entry.len());
            if entry[offset..end] != bytes[..end - offset] {
                return (
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "ArchiveConflict", "message": "chunk conflicts" })),
                );
            }
            if offset + bytes.len() > entry.len() {
                entry.extend_from_slice(&bytes[entry.len() - offset..]);
            }
        } else {
            return (
                StatusCode::CONFLICT,
                Json(json!({ "error": "ArchiveOffsetGap", "message": "chunk gap" })),
            );
        }
        entry.len() as u64
    };
    let receipt = ArchiveChunkReceipt {
        task_id: TaskId::new(task_id),
        received_bytes,
        confirmed: false,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("archive chunk receipt json")),
    )
}

/// Confirm the accumulated archive and surface its bytes to the test.
pub(super) async fn archive_finalize(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ArchiveFinalizeRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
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
            let receipt = ArchiveFinalizeReceipt {
                task_id: TaskId::new(task_id),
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
    let compressed = state
        .archives
        .lock()
        .unwrap()
        .get(&task_id)
        .cloned()
        .unwrap_or_default();
    let _ = state.reports.send(Report::Archive {
        task_id: task_id.clone(),
        compressed,
        raw_length: body.raw_length,
        raw_sha256: body.raw_sha256.clone(),
    });
    let receipt = ArchiveFinalizeReceipt {
        task_id: TaskId::new(task_id),
        confirmed: true,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("archive finalize receipt json")),
    )
}
