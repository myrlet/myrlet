//! Task write/read routes: Progress, Finish, Activity, Result, and the Worker-scoped Task
//! read.

use std::sync::atomic::Ordering;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};

use protocol::{
    ActivityUploadReceipt, ActivityUploadRequest, LifecycleEvent, LifecycleReceipt,
    LifecycleReport, ProgressReceipt, ProgressReportRequest, ResultReceipt, ResultReportRequest,
    SlotId, TaskId, TaskStatus, WorkerResultView,
};

use super::auth::{bearer_ok, connection_of, connection_ok, stale_write, unauthorized};
use super::server::{ActiveCount, ActivityCommit, HubState, Report};
use crate::support::MAX_BODY_BYTES;

pub(super) async fn progress(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ProgressReportRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    let receipt = ProgressReceipt {
        round_number: body.round_number,
        task_id: TaskId::new(task_id.clone()).unwrap(),
        accepted_at_ms: 2,
        first_accepted_at_ms: 1,
        duplicate: false,
    };
    let _ = state.reports.send(Report::Progress {
        task_id,
        connection_id: connection_of(&headers),
        report: body.report,
    });
    // Observe before gating, so the test sees the attempt the gate holds.
    if let Some(gate) = &state.progress_gate {
        let gated = if state.progress_gate_once {
            !state.progress_gate_used.swap(true, Ordering::SeqCst)
        } else {
            true
        };
        if gated {
            gate.notified().await;
        }
    }
    // Observe before failing, so the test sees the attempt and a replay can recover it.
    if state
        .progress_failures
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
            remaining.checked_sub(1)
        })
        .is_ok()
    {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Unavailable", "message": "progress ack lost" })),
        );
    }
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("progress receipt json")),
    )
}

/// `POST /v1/worker/tasks/{taskId}/lifecycle`: one ordered, checkpointed transition.
///
pub(super) async fn lifecycle(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<LifecycleReport>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    let finish = matches!(body.event, LifecycleEvent::Finish);
    let duplicate = {
        let mut heads = state.lifecycle_heads.lock().unwrap();
        let duplicate = heads.get(&task_id) == Some(&body);
        if !duplicate {
            heads.insert(task_id.clone(), body.clone());
        }
        duplicate
    };
    let lose_reply = state
        .lose_first_lifecycle_reply
        .swap(false, Ordering::SeqCst);
    let _ = state.reports.send(Report::Lifecycle {
        task_id: task_id.clone(),
        connection_id: connection_of(&headers),
        seq: body.seq,
        observed_at_ms: body.observed_at_ms,
        event: body.event.clone(),
    });
    if lose_reply || state.lifecycle_fails || (state.finish_fails && finish) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Unavailable", "message": "finish blocked for test" })),
        );
    }
    let receipt = LifecycleReceipt {
        task_id: TaskId::new(task_id).unwrap(),
        seq: body.seq,
        duplicate,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("lifecycle receipt json")),
    )
}

pub(super) async fn activity(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    let body_bytes = body.len();
    let attempt = state.activity_attempts.fetch_add(1, Ordering::SeqCst) + 1;
    let forced = state
        .activity_fail_at
        .filter(|(at, _)| *at == attempt)
        .map(|(_, status)| status);
    let within_limit = body_bytes <= MAX_BODY_BYTES;
    let accepted = within_limit && !matches!(forced, Some(StatusCode::PAYLOAD_TOO_LARGE));
    let mut stored = 0u64;
    let mut changed = false;
    if let Ok(request) = serde_json::from_slice::<ActivityUploadRequest>(&body) {
        if accepted {
            let mut rows = state.activity_rows.lock().unwrap();
            for item in &request.items {
                if item.data.is_plain_step_boundary() {
                    continue;
                }
                stored += 1;
                let key = (task_id.clone(), item.seq);
                if rows.get(&key) != Some(item) {
                    rows.insert(key, item.clone());
                    changed = true;
                }
            }
            drop(rows);
            state.activity_commits.lock().unwrap().push(ActivityCommit {
                task_id: task_id.clone(),
                stored,
                changed,
            });
        }
        let _ = state.reports.send(Report::Activity {
            task_id: task_id.clone(),
            connection_id: connection_of(&headers),
            items: request.items,
            run: request.run,
            body_bytes,
            accepted,
        });
        if accepted {
            if let Some(gate) = &state.activity_gate {
                if !state.activity_gate_used.swap(true, Ordering::SeqCst) {
                    gate.notified().await;
                }
            }
        }
    }
    if !within_limit {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": "PayloadTooLarge", "message": "request body too large" })),
        );
    }
    if let Some(status) = forced {
        return (
            status,
            Json(json!({ "error": "Unavailable", "message": "activity ack lost for test" })),
        );
    }
    let receipt = ActivityUploadReceipt {
        task_id: TaskId::new(task_id.clone()).unwrap(),
        stored,
        changed,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("activity receipt json")),
    )
}

pub(super) async fn result(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
    Json(body): Json<ResultReportRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    let text = body.text.clone().flatten();
    let digest = text.as_deref().map(protocol::result_sha256);
    let duplicate = {
        let mut stored = state.result_sha.lock().unwrap();
        let duplicate = *stored == digest;
        if !duplicate {
            *stored = digest.clone();
        }
        duplicate
    };
    let receipt = ResultReceipt {
        task_id: TaskId::new(task_id.clone()).unwrap(),
        recorded_at_ms: text.as_ref().map(|_| 3),
        result_sha256: digest,
        cleared: text.is_none(),
        duplicate,
    };
    let hold = text.as_deref() == Some("A");
    let _ = state.reports.send(Report::Result {
        task_id,
        connection_id: connection_of(&headers),
        observed_at_ms: body.observed_at_ms,
        text,
        duplicate,
    });
    if hold {
        if let Some((gate, status)) = &state.result_gate {
            // Gate only the first "A"; a retry after reconnect must not block again.
            if !state.result_gate_used.swap(true, Ordering::SeqCst) {
                gate.notified().await;
                if !status.is_success() {
                    return (*status, Json(json!({ "error": "RequestTimeout" })));
                }
            }
        }
    }
    if state.malformed_result_reply {
        return (StatusCode::OK, Json(json!("not a Result receipt")));
    }
    (
        StatusCode::OK,
        Json(serde_json::to_value(receipt).expect("result receipt json")),
    )
}

/// `GET /v1/worker/tasks/{id}/result`: the current Hub copy for a comparison.
pub(super) async fn read_result(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    let _ = state.reports.send(Report::ReadResult {
        task_id: task_id.clone(),
    });
    let view = WorkerResultView {
        task_id: TaskId::new(task_id).unwrap(),
        text: None,
        recorded_at_ms: None,
        result_sha256: None,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(view).expect("result view json")),
    )
}

/// `GET /v1/tasks/{id}`: the Worker-scoped Task read carrying the Hub's archive stamp.
pub(super) async fn task_read(
    State(state): State<HubState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    state.task_read_attempts.fetch_add(1, Ordering::SeqCst);
    let _active = ActiveCount::enter(&state.task_read_active, &state.task_read_peak);
    if let Some(hold) = &state.task_read_hold {
        let mut released = hold.subscribe();
        let _ = released.wait_for(|released| *released).await;
    }
    let archived_at_ms = state.archived_at_ms.lock().unwrap().get(&task_id).copied();
    let mut task = state.committed.lock().await.clone().unwrap_or_else(|| {
        stub_task(
            &TaskId::new(&task_id).unwrap(),
            &SlotId::new("slot-1"),
            protocol::ExecutorKind::Process,
        )
    });
    task.archived_at_ms = archived_at_ms;
    let response = protocol::TaskReadResponse::Full {
        task,
        related: Vec::new(),
        related_truncated: false,
    };
    (
        StatusCode::OK,
        Json(serde_json::to_value(response).expect("task read json")),
    )
}

pub(super) fn stub_task(
    task_id: &TaskId,
    slot_id: &SlotId,
    executor_kind: protocol::ExecutorKind,
) -> protocol::TaskRecord {
    let definition: protocol::TaskDefinition = serde_json::from_value(json!({
        "title": "Stub task",
        "prompt": "Write progress, then stop.",
    }))
    .expect("task definition");
    protocol::TaskRecord {
        id: task_id.clone(),
        root_task_id: task_id.clone(),
        depth: 1,
        status: TaskStatus::Idle,
        owner_worker_id: None,
        created_by_worker_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
        terminal_at_ms: Some(1),
        archived_at_ms: None,
        finished_at_ms: None,
        failure_diagnostic: None,
        task: definition,
        blocked_by: Vec::new(),
        claimed_worker_id: Some(protocol::WorkerId::new(crate::support::WORKER_ID).unwrap()),
        slot_id: Some(slot_id.clone()),
        executor_kind: Some(executor_kind),
        claimed_at_ms: Some(2),
        claim_released_at_ms: None,
        worker_online: true,
        control_available: false,
        cancel_state: None,
        cancel_reason: None,
        last_rejected_request_id: None,
        deliverable: Default::default(),
        rounds: Default::default(),
        activity_count: 0,
        run: None,
        subtree: Default::default(),
    }
}

pub(super) async fn round_result(
    State(state): State<HubState>,
    Path((task_id, _number)): Path<(String, String)>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> (StatusCode, Json<serde_json::Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    let _ = state.reports.send(Report::RoundResult {
        task_id: task_id.clone(),
        text: body
            .get("text")
            .and_then(|value| value.as_str())
            .map(str::to_owned),
        usage: body.get("usage").is_some(),
        tool_duration_ms: body
            .get("toolDurationMs")
            .and_then(serde_json::Value::as_u64),
        tool_call_count: body
            .get("toolCallCount")
            .and_then(serde_json::Value::as_u64),
        tool_error_count: body
            .get("toolErrorCount")
            .and_then(serde_json::Value::as_u64),
    });
    (
        StatusCode::OK,
        Json(json!({ "taskId": task_id, "roundNumber": 1, "duplicate": false })),
    )
}
