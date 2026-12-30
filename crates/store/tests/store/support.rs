//! Shared fixtures and harness for the in-memory store tests.
//!
//! Split from the former single `store_test.rs`; every helper is shared by the
//! module that exercises the corresponding behaviour.

pub(crate) use std::collections::HashSet;
pub(crate) use std::sync::Arc;

pub(crate) use protocol::{
    ActivityData, ActivityItem, ActivityStatus, ActivityUploadRequest, CancelTaskRequest,
    ClaimTaskRequest, LifecycleEvent, LifecycleReport, MessageData, MessageRole, PendingTaskUpdate,
    PermissionTier, ProgressReportRequest, ResultReportRequest, RoundEndReason, RunRecord,
    TaskBundleImportRequest, TaskCancelledPayload, TaskDefinition, TaskId, TaskOwnerChangedPayload,
    TaskRecord, TaskStatus, TaskTreeDirection, ToolCallData, WorkerId, WorkerInventory,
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
pub(crate) use crate::common::rounds::{
    begin_first, cancel_request, progress, report, result, settle_idle,
};
pub(crate) use crate::common::task::{child, claim, claim_slot, definition, manual_definition};
pub(crate) use crate::common::worker::{other, pair_as, pair_request_for, worker, OTHER, WORKER};
pub(crate) use crate::common::T0;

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
    let dependencies: Vec<protocol::Dependency> = dependencies
        .into_iter()
        .map(protocol::Dependency::finished)
        .collect();
    serde_json::from_value(serde_json::json!({ "dependencies": dependencies })).unwrap()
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
    crate::common::worker::enrolled_with(store, &["shell"]).await
}

/// Pair a second Worker so a test can exercise two distinct Task callers.
pub(crate) async fn enrolled_other(store: &HubStore) -> (WorkerId, String) {
    pair_as(store, OTHER).await
}

/// Promote a Worker to the `owner` tier Task management requires.
pub(crate) async fn promote(store: &HubStore, worker_id: WorkerId) {
    store.approve_worker(worker_id.clone(), T0).await.unwrap();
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
    submit_as(store, key, definition, Coordinator::admin()).await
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

pub(crate) async fn begin_second_round(store: &HubStore, id: &TaskId, settled_at: i64) {
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_idle(2, 1, settled_at),
            settled_at,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            report(
                3,
                settled_at + 1,
                LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("req-round-2".into()),
                },
            ),
            settled_at + 1,
        )
        .await
        .unwrap();
}

pub(crate) fn bundle_request() -> TaskBundleImportRequest {
    serde_json::from_value(serde_json::json!({
        "tasks": [
            { "clientRef": "root", "title": "root", "prompt": "p" },
            { "clientRef": "a", "title": "a", "prompt": "p", "parentTaskId": "root" },
            { "clientRef": "b", "title": "b", "prompt": "p", "parentTaskId": "root",
              "dependencies": [{"taskId":"a"}] }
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
            category: None,
            input: Some(serde_json::json!({ "path": "src/lib.rs" })),
            output: None,
            truncated: None,
            original_bytes: None,
        }),
    )
}
