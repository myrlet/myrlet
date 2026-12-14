//! Shared fixtures and harness for the in-memory store tests.
//!
//! Split from the former single `store_test.rs`; every helper is shared by the
//! module that exercises the corresponding behaviour.

pub(crate) use std::collections::HashSet;
pub(crate) use std::sync::Arc;

pub(crate) use protocol::{
    ActivityData, ActivityItem, ActivityStatus, ActivityUploadRequest, CancelTaskRequest,
    ClaimTaskRequest, LifecycleEvent, LifecycleReport, MessageData, MessageRole, PairWorkerRequest,
    PendingTaskUpdate, PermissionTier, ProgressReportRequest, ResultReportRequest, RoundEndReason,
    RunRecord, TaskBundleImportRequest, TaskCancelledPayload, TaskDefinition, TaskId,
    TaskOwnerChangedPayload, TaskRecord, TaskStatus, TaskTreeDirection, ToolCallData, WorkerId,
    WorkerInventory,
};
pub(crate) use store::access::Coordinator;
pub(crate) use store::{HubStore, StoreError};

/// A no-filter list query bounded to `limit` summaries.
pub(crate) fn list_limit(limit: usize) -> protocol::TaskListQuery {
    protocol::TaskListQuery {
        limit: Some(limit),
        ..Default::default()
    }
}

pub(crate) const SLOT: &str = "slot-1";

// Canonical Task/Worker fixtures are shared with the standalone store test binaries.
pub(crate) use crate::common::task::{child, definition, manual_definition};
pub(crate) use crate::common::worker::{other, worker, OTHER, WORKER};
pub(crate) use crate::common::T0;

pub(crate) fn cancel_request() -> CancelTaskRequest {
    serde_json::from_value(serde_json::json!({})).unwrap()
}

pub(crate) async fn execute(store: &HubStore, id: &TaskId) {
    store.claim_task(worker(), claim(id), T0).await.unwrap();
    store
        .report_lifecycle(worker(), id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    settle(store, id, T0 + 1).await;
}

/// Settle the open Round 1 as closed and then prove Finish, ending handling.
pub(crate) async fn settle(store: &HubStore, id: &TaskId, now_ms: i64) {
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            report(
                2,
                now_ms,
                LifecycleEvent::Settle {
                    round_number: 1,
                    reason: RoundEndReason::Closed,
                    output: None,
                    progress: None,
                    usage: None,
                },
            ),
            now_ms,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), id.clone(), finish_at(3, now_ms), now_ms)
        .await
        .unwrap();
}

pub(crate) fn update_request(dependencies: Vec<TaskId>) -> PendingTaskUpdate {
    serde_json::from_value(serde_json::json!({ "dependencies": dependencies })).unwrap()
}

/// One Round-local step snapshot: `text` is the single step title.
pub(crate) fn progress_for(
    observed_at_ms: i64,
    round_number: u32,
    text: &str,
) -> ProgressReportRequest {
    serde_json::from_value(serde_json::json!({
        "observedAtMs": observed_at_ms,
        "roundNumber": round_number,
        "progress": [{ "index": 1, "title": text, "status": "running", "estimateMin": 1 }],
    }))
    .unwrap()
}

/// Round-local Progress for Round 1, the common single-Round test case.
pub(crate) fn progress(observed_at_ms: i64, text: &str) -> ProgressReportRequest {
    progress_for(observed_at_ms, 1, text)
}

/// A contiguous lifecycle report at `seq`.
pub(crate) fn report(seq: u64, now_ms: i64, event: LifecycleEvent) -> LifecycleReport {
    LifecycleReport {
        seq,
        observed_at_ms: now_ms,
        event,
    }
}

/// Begin Round 1 for a Task claimed `starting`.
pub(crate) fn begin_first(now_ms: i64) -> LifecycleReport {
    report(
        1,
        now_ms,
        LifecycleEvent::Begin {
            round_number: 1,
            request_id: None,
        },
    )
}

/// Settle the named open Round as idle at `seq`.
pub(crate) fn settle_idle(seq: u64, round_number: u32, now_ms: i64) -> LifecycleReport {
    report(
        seq,
        now_ms,
        LifecycleEvent::Settle {
            round_number,
            reason: RoundEndReason::Idle,
            output: None,
            usage: None,
            progress: None,
        },
    )
}

/// A proven Finish at `seq`.
pub(crate) fn finish_at(seq: u64, now_ms: i64) -> LifecycleReport {
    report(seq, now_ms, LifecycleEvent::Finish)
}

/// A complete assistant output Activity with the given task-global sequence, naming its Round.
pub(crate) fn output_for(seq: u64, round_number: u32, text: &str) -> ActivityItem {
    let mut item = ActivityItem::new(
        seq,
        ActivityData::Output(protocol::OutputData { text: text.into() }),
    );
    item.round_number = Some(round_number);
    item
}

/// Round 1's canonical output.
pub(crate) fn output(seq: u64, text: &str) -> ActivityItem {
    output_for(seq, 1, text)
}

/// A completed assistant message carrying an explicit Round association.
pub(crate) fn prompt_for(seq: u64, round_number: u32, text: &str) -> ActivityItem {
    let mut item = prompt(seq, text);
    item.round_number = Some(round_number);
    item
}

pub(crate) fn result(observed_at_ms: i64, text: Option<&str>) -> ResultReportRequest {
    serde_json::from_value(serde_json::json!({ "observedAtMs": observed_at_ms, "text": text }))
        .unwrap()
}

pub(crate) fn inventory(capabilities: &[&str], slots: u16) -> WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": slots,
        "capabilities": capabilities,
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap()
}

/// Pair a Worker, report an inventory, and approve it so ordinary claim tests can proceed.
pub(crate) async fn enrolled(store: &HubStore) -> (WorkerId, String) {
    enrolled_capabilities(store, &["shell"]).await
}

pub(crate) async fn enrolled_capabilities(
    store: &HubStore,
    capabilities: &[&str],
) -> (WorkerId, String) {
    for name in capabilities {
        let request: protocol::CreateCapabilityRequest = serde_json::from_value(
            serde_json::json!({ "name": name, "description": "test capability" }),
        )
        .unwrap();
        match store.add_capability(request, T0).await {
            Ok(_) | Err(StoreError::CapabilityExists) => {}
            Err(error) => panic!("register capability {name}: {error}"),
        }
    }
    let paired = pair(store).await;
    store
        .record_inventory(worker(), inventory(capabilities, 1), T0)
        .await
        .unwrap();
    store.approve_worker(worker(), T0).await.unwrap();
    paired
}

pub(crate) async fn pair(store: &HubStore) -> (WorkerId, String) {
    let issued = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request = pair_request_for(issued.enrollment_code, WORKER);
    let (paired, _) = store.redeem_pairing_code(request, T0).await.unwrap();
    (paired.worker_id, paired.credential)
}

pub(crate) fn pair_request_for(enrollment_code: String, worker_id: &str) -> PairWorkerRequest {
    let body = serde_json::json!({ "enrollmentCode": enrollment_code, "workerId": worker_id });
    serde_json::from_value(body).unwrap()
}

/// Pair a second Worker so a test can exercise two distinct coordination callers.
pub(crate) async fn enrolled_other(store: &HubStore) -> (WorkerId, String) {
    let issued = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request = pair_request_for(issued.enrollment_code, OTHER);
    let (paired, _) = store.redeem_pairing_code(request, T0).await.unwrap();
    (paired.worker_id, paired.credential)
}

/// Promote a Worker to the `owner` tier Task coordination requires.
pub(crate) async fn promote(store: &HubStore, worker_id: WorkerId) {
    store
        .update_worker_attributes(
            worker_id,
            protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
}

pub(crate) async fn submit(store: &HubStore, key: &str, definition: TaskDefinition) -> TaskRecord {
    submit_as(store, key, definition, Coordinator::Admin).await
}

pub(crate) async fn submit_as(
    store: &HubStore,
    key: &str,
    definition: TaskDefinition,
    owner: Coordinator,
) -> TaskRecord {
    let (record, _, _) = store
        .create_task(key.into(), definition, owner, T0)
        .await
        .unwrap();
    store.get_task(record.id).await.unwrap()
}

pub(crate) fn claim(task_id: &TaskId) -> ClaimTaskRequest {
    ClaimTaskRequest {
        task_id: task_id.clone(),
        slot_id: SLOT.into(),
        executor_kind: None,
    }
}

pub(crate) fn claim_slot(task_id: &TaskId, slot_id: &str) -> ClaimTaskRequest {
    ClaimTaskRequest {
        task_id: task_id.clone(),
        slot_id: slot_id.into(),
        executor_kind: None,
    }
}

/// Submit one Task, claim it, and begin Round 1, returning the running record.
pub(crate) async fn claimed(store: &HubStore, definition: TaskDefinition, key: &str) -> TaskRecord {
    let record = submit(store, key, definition).await;
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), record.id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    store.get_task(record.id).await.unwrap()
}

pub(crate) fn bundle_request() -> TaskBundleImportRequest {
    serde_json::from_value(serde_json::json!({
        "tasks": [
            { "clientRef": "root", "title": "root", "prompt": "p" },
            { "clientRef": "a", "title": "a", "prompt": "p", "parentTaskId": "root" },
            { "clientRef": "b", "title": "b", "prompt": "p", "parentTaskId": "root",
              "dependencies": ["a"] }
        ]
    }))
    .unwrap()
}

// ---------------------------------------------------------------------------
// Ownership
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Activity
// ---------------------------------------------------------------------------

pub(crate) fn activity(items: Vec<ActivityItem>) -> ActivityUploadRequest {
    ActivityUploadRequest { run: None, items }
}

pub(crate) fn prompt(seq: u64, text: &str) -> ActivityItem {
    ActivityItem::new(
        seq,
        ActivityData::Message(MessageData {
            role: MessageRole::Assistant,
            status: ActivityStatus::Completed,
            text: text.into(),
            is_synthetic: None,
        }),
    )
}

pub(crate) fn tool_call(seq: u64, status: ActivityStatus) -> ActivityItem {
    ActivityItem::new(
        seq,
        ActivityData::ToolCall(ToolCallData {
            status,
            duration_ms: None,
            is_error: None,
            progress: None,
            name: "Read".into(),
            input: Some(serde_json::json!({ "path": "src/lib.rs" })),
            output: None,
        }),
    )
}
