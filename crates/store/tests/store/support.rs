//! Shared fixtures and harness for the in-memory store tests.
//!
//! Split from the former single `store_test.rs`; every helper is shared by the
//! module that exercises the corresponding behaviour.
#![allow(unused_imports)]

pub(crate) use std::collections::HashSet;
pub(crate) use std::sync::Arc;

pub(crate) use myrlet_protocol::{
    ActivityData, ActivityItem, ActivityKind, ActivityStatus, ActivityUploadRequest,
    CancelTaskRequest, ClaimTaskRequest, FinishReportRequest, FinishTaskRequest, MessageData,
    MessageRole, PairWorkerRequest, PendingTaskUpdate, PermissionTier, ProgressReportRequest,
    ResultReportRequest, RunRecord, TaskBundleImportRequest, TaskCancelledPayload, TaskDefinition,
    TaskId, TaskOwnerChangedPayload, TaskRecord, TaskStatus, TaskTreeDirection, ToolCallData,
    Usage, WorkerId, WorkerInventory,
};
pub(crate) use myrlet_store::access::CoordinationCredential;
pub(crate) use myrlet_store::{HubStore, StoreError};

/// A no-filter list query bounded to `limit` summaries.
pub(crate) fn list_limit(limit: usize) -> myrlet_protocol::TaskListQuery {
    myrlet_protocol::TaskListQuery {
        limit: Some(limit),
        ..Default::default()
    }
}

pub(crate) const T0: i64 = 1_764_070_000_000;
pub(crate) const WORKER: &str = "wkr_000000000000";
pub(crate) const OTHER: &str = "wkr_111111111111";
pub(crate) const SLOT: &str = "slot-1";

pub(crate) fn worker() -> WorkerId {
    WorkerId::from(WORKER)
}

pub(crate) fn other() -> WorkerId {
    WorkerId::from(OTHER)
}

pub(crate) fn definition(title: &str) -> TaskDefinition {
    serde_json::from_value(serde_json::json!({ "title": title, "prompt": "do the thing" })).unwrap()
}

pub(crate) fn child(title: &str, parent: &TaskId) -> TaskDefinition {
    let mut definition = definition(title);
    definition.parent_task_id = Some(parent.clone());
    definition
}

pub(crate) fn cancel_request() -> CancelTaskRequest {
    serde_json::from_value(serde_json::json!({})).unwrap()
}

pub(crate) fn finish_request() -> FinishTaskRequest {
    serde_json::from_value(serde_json::json!({})).unwrap()
}

pub(crate) fn update_request(dependencies: Vec<TaskId>) -> PendingTaskUpdate {
    serde_json::from_value(serde_json::json!({ "dependencies": dependencies })).unwrap()
}

/// One step snapshot: `text` is the single step title, with an optional Task estimate.
pub(crate) fn progress(observed_at_ms: i64, text: &str) -> ProgressReportRequest {
    serde_json::from_value(serde_json::json!({
        "observedAtMs": observed_at_ms,
        "progress": [{ "index": 1, "title": text, "status": "running", "estimateMin": 1 }],
    }))
    .unwrap()
}

pub(crate) fn finish() -> FinishReportRequest {
    serde_json::from_value(serde_json::json!({})).unwrap()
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
        let request: myrlet_protocol::CreateCapabilityRequest = serde_json::from_value(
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
    let (paired, _) = store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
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
    let (paired, _) = store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
    (paired.worker_id, paired.credential)
}

/// Promote a Worker to the `owner` tier Task coordination requires.
pub(crate) async fn promote(store: &HubStore, worker_id: WorkerId) {
    store
        .update_worker_attributes(
            worker_id,
            myrlet_protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
}

pub(crate) async fn submit(store: &HubStore, key: &str, definition: TaskDefinition) -> TaskRecord {
    submit_as(store, key, definition, None).await
}

pub(crate) async fn submit_as(
    store: &HubStore,
    key: &str,
    definition: TaskDefinition,
    owner: Option<CoordinationCredential>,
) -> TaskRecord {
    let (record, _, _) = store
        .create_task(key.into(), definition, owner, T0)
        .await
        .unwrap();
    record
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

/// Submit one Task and claim it, returning the dispatched record.
pub(crate) async fn claimed(store: &HubStore, definition: TaskDefinition, key: &str) -> TaskRecord {
    let record = submit(store, key, definition).await;
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap()
        .0
        .task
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
    ActivityUploadRequest {
        run: None,
        items,
        summary: None,
    }
}

pub(crate) fn prompt(seq: u64, text: &str) -> ActivityItem {
    ActivityItem::new(
        seq,
        ActivityKind::Message,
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
        ActivityKind::ToolCall,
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
