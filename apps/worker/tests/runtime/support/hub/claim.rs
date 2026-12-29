//! The claim route and the claim-captured Context/Prompt fixture it answers with.

use std::sync::atomic::Ordering;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};

use protocol::{ClaimContextSnapshot, ClaimTaskRequest, ClaimTaskResponse, TaskRecord, WorkerId};

use super::auth::{bearer_ok, connection_of, connection_ok, stale_write, unauthorized};
use super::handlers::stub_task;
use super::server::{HubState, Report};
use crate::support::WORKER_ID;

/// The claim-captured Prompts and Task definition the stub Hub answers with.
///
/// The three Prompt texts and the definition are stored together, exactly like the Hub's
/// first-committed-claim snapshot. A test may replace the fixture after the first claim to
/// prove a replay cannot change the Worker's stored copy.
#[derive(Clone, Default)]
pub struct ClaimFixture {
    pub space_id: String,
    pub hub_prompt: Option<String>,
    pub space_prompt: Option<String>,
    pub worker_prompt: Option<String>,
    pub title: String,
    pub task_prompt: String,
    /// A retry-lineage link the claimed Task definition carries, if any.
    pub source_task_id: Option<String>,
    /// The claimed definition's execution completion policy, when a test needs `manual`.
    pub completion_policy: Option<protocol::CompletionPolicy>,
    /// The claimed definition's whole-execution timeout, when a test needs one.
    pub timeout_seconds: Option<u64>,
    /// Soft preferred named ACP Executor alias, when a test needs one.
    pub preferred_executor_name: Option<String>,
    /// Soft preferred native model, when a test needs one.
    pub preferred_model: Option<String>,
}

impl ClaimFixture {
    fn space_id(&self) -> &str {
        if self.space_id.is_empty() {
            "general"
        } else {
            &self.space_id
        }
    }

    fn snapshot(&self) -> ClaimContextSnapshot {
        ClaimContextSnapshot {
            space_id: self.space_id().into(),
            worker_id: WorkerId::new(WORKER_ID).unwrap(),
            hub_prompt: self.hub_prompt.clone(),
            space_prompt: self.space_prompt.clone(),
            worker_prompt: self.worker_prompt.clone(),
        }
    }

    fn apply(&self, task: &mut TaskRecord) {
        task.task.space_id = self.space_id().into();
        if !self.title.is_empty() {
            task.task.title = self.title.clone();
        }
        if !self.task_prompt.is_empty() {
            task.task.prompt = self.task_prompt.clone();
        }
        // Apply the link only to a different Task, so a fixture naming the first claimed
        // Task never makes that Task link to itself.
        task.task.source_task_id = self
            .source_task_id
            .as_ref()
            .filter(|source| source.as_str() != task.id.as_str())
            .map(|id| protocol::TaskId::new(id.clone()).unwrap());
        if let Some(policy) = self.completion_policy {
            task.task.execution.completion_policy = policy;
        }
        if let Some(timeout) = self.timeout_seconds {
            task.task.execution.timeout_seconds = Some(timeout);
        }
        if let Some(name) = &self.preferred_executor_name {
            task.task.routing.preferred_executor_name = Some(name.clone());
        }
        if let Some(model) = &self.preferred_model {
            task.task.execution.preferred_model = Some(model.clone());
        }
    }
}

fn reply(task: TaskRecord, context: ClaimContextSnapshot) -> ClaimTaskResponse {
    ClaimTaskResponse {
        task_id: task.id,
        slot_id: task.slot_id.unwrap(),
        executor_kind: task.executor_kind.unwrap(),
        task: task.task,
        context,
    }
}

fn empty_context() -> ClaimContextSnapshot {
    ClaimContextSnapshot {
        space_id: protocol::SpaceId::new("general"),
        worker_id: WorkerId::new(WORKER_ID).unwrap(),
        hub_prompt: None,
        space_prompt: None,
        worker_prompt: None,
    }
}

/// The snapshot the stub Hub answers a claim with, or the empty default.
async fn claim_snapshot(state: &HubState) -> ClaimContextSnapshot {
    state
        .claim_fixture
        .lock()
        .await
        .as_ref()
        .map(ClaimFixture::snapshot)
        .unwrap_or_else(empty_context)
}

/// `POST /v1/worker/claim`: commit one Task for the named Slot.
pub(super) async fn claim(
    State(state): State<HubState>,
    headers: HeaderMap,
    Json(body): Json<ClaimTaskRequest>,
) -> (StatusCode, Json<Value>) {
    if !bearer_ok(&headers) {
        return unauthorized();
    }
    let connection_id = connection_of(&headers);
    let _ = state.reports.send(Report::Claim {
        task_id: body.task_id.to_string(),
        slot_id: body.slot_id.to_string(),
        connection_id: connection_id.clone(),
    });
    if !connection_ok(&state, &headers) {
        return stale_write();
    }
    if state
        .occupied_slots
        .lock()
        .unwrap()
        .contains(body.slot_id.as_str())
    {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "SlotOccupied",
                "message": "the Slot already holds an active claim"
            })),
        );
    }
    if state
        .refused_claims
        .lock()
        .unwrap()
        .contains(body.task_id.as_str())
    {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "AlreadyClaimed", "message": "another worker holds it" })),
        );
    }
    if state.claim_refused {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "AlreadyClaimed", "message": "another worker holds it" })),
        );
    }
    if state.oversize_first_claim.swap(false, Ordering::SeqCst) {
        return (
            StatusCode::CONFLICT,
            Json(json!({
                "error": "ContextSnapshotTooLarge",
                "message": "the resolved context snapshot is 200000 bytes, exceeding the 196608 byte limit"
            })),
        );
    }
    let losing = std::mem::take(&mut *state.lose_first_claim_reply.lock().await);
    if state.mismatch_first_claim.swap(false, Ordering::SeqCst) {
        // The Hub commits the requested Task but answers with a different one. The Worker
        // must keep the pending claim and replay it rather than strand it in `Attempting`.
        let committed = stub_task(&body.task_id, &body.slot_id, state.executor_kind);
        *state.committed.lock().await = Some(committed);
        let mismatched = stub_task(
            &protocol::TaskId::new("QWPJ9SG6W8EZNC2Y").unwrap(),
            &body.slot_id,
            state.executor_kind,
        );
        return (
            StatusCode::OK,
            Json(
                serde_json::to_value(reply(mismatched, claim_snapshot(&state).await))
                    .expect("claim response json"),
            ),
        );
    }
    // Replaying the same claim after a lost reply returns the committed Task.
    if let Some(committed) = state.committed.lock().await.clone() {
        if committed.id == body.task_id && committed.slot_id.as_ref() == Some(&body.slot_id) {
            let response = reply(committed, claim_snapshot(&state).await);
            return (
                StatusCode::OK,
                Json(serde_json::to_value(response).expect("claim response json")),
            );
        }
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "AlreadyClaimed", "message": "already committed" })),
        );
    }
    let mut task = stub_task(&body.task_id, &body.slot_id, state.executor_kind);
    if let Some(fixture) = state.claim_fixture.lock().await.as_ref() {
        fixture.apply(&mut task);
    }
    let gate_this_claim = !losing && state.claim_held.load(Ordering::SeqCst);
    if gate_this_claim {
        if let Some(gate) = &state.claim_gate {
            gate.notified().await;
        }
    }
    if losing {
        *state.committed.lock().await = Some(task.clone());
        // Committed at the Hub, but the acknowledgement is lost in transit.
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "InternalError", "message": "reply lost" })),
        );
    }
    (
        StatusCode::OK,
        Json(
            serde_json::to_value(reply(task, claim_snapshot(&state).await))
                .expect("claim response json"),
        ),
    )
}
