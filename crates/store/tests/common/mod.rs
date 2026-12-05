//! Shared fixtures for the standalone in-memory store test binaries.
//!
//! `batched_reads_test`, `context_test`, and `workspace_test` are separate Cargo test
//! binaries, so each used to re-declare the same small fixture set. They now share this
//! module through `#[path = "common/mod.rs"] mod common;`. The module carries
//! `#![allow(dead_code)]` because a given binary uses only the subset it needs.
#![allow(dead_code)]

use myrlet_protocol::{
    ClaimTaskRequest, PairWorkerRequest, TaskDefinition, TaskId, WorkerId, WorkerInventory,
};
use myrlet_store::HubStore;

pub const T0: i64 = 1_764_070_000_000;
pub const WORKER: &str = "wkr_000000000000";

pub fn worker() -> WorkerId {
    WorkerId::from(WORKER)
}

pub fn definition(title: &str) -> TaskDefinition {
    serde_json::from_value(serde_json::json!({ "title": title, "prompt": "do the thing" })).unwrap()
}

pub fn claim(task_id: &TaskId) -> ClaimTaskRequest {
    serde_json::from_value(serde_json::json!({
        "taskId": task_id.as_str(),
        "slotId": "slot-1",
    }))
    .unwrap()
}

/// Pair one Worker with no capabilities, report its inventory, and approve it.
pub async fn enrolled(store: &HubStore) -> WorkerId {
    let issued = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request: PairWorkerRequest = serde_json::from_value(serde_json::json!({
        "enrollmentCode": issued.enrollment_code,
        "workerId": WORKER,
    }))
    .unwrap();
    store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
    let inventory: WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap();
    store
        .record_inventory(worker(), inventory, T0)
        .await
        .unwrap();
    store.approve_worker(worker(), T0).await.unwrap();
    worker()
}

pub async fn submit(store: &HubStore, key: &str, definition: TaskDefinition) -> TaskId {
    store
        .create_task(key.into(), definition, None, T0)
        .await
        .unwrap()
        .0
        .id
}
