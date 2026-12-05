//! Shared pairing, policy, and connection fixtures for the Worker trust suites.
//!
//! Each test binary compiles this module separately, so helpers one suite does not use
//! are expected rather than dead.

#![allow(dead_code)]

use myrlet_protocol::{
    ClaimTaskRequest, PairWorkerRequest, TaskDefinition, UpdateSecurityTrustRequest, WorkerId,
    WorkerInventory,
};
use myrlet_store::HubStore;

pub(super) const T0: i64 = 1_764_070_000_000;
pub(super) const WORKER: &str = "wkr_000000000000";
pub(super) const SLOT: &str = "slot-1";

pub(super) fn worker() -> WorkerId {
    WorkerId::from(WORKER)
}

pub(super) fn inventory(capability: &str) -> WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": [capability],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap()
}

pub(super) fn definition(capability: &str) -> TaskDefinition {
    serde_json::from_value(serde_json::json!({
        "title": "trust",
        "prompt": "p",
        "routing": { "requiredCapabilities": [capability] },
    }))
    .unwrap()
}

pub(super) fn claim(task_id: &str) -> ClaimTaskRequest {
    ClaimTaskRequest {
        task_id: task_id.into(),
        slot_id: SLOT.into(),
        executor_kind: None,
    }
}

pub(super) async fn pair(store: &HubStore) -> (WorkerId, String) {
    let issued = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request: PairWorkerRequest = serde_json::from_value(serde_json::json!({
        "enrollmentCode": issued.enrollment_code,
        "workerId": WORKER,
    }))
    .unwrap();
    let (paired, _) = store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
    (paired.worker_id, paired.credential)
}

pub(super) async fn set_policy(store: &HubStore, approval: bool) {
    store
        .update_settings(
            UpdateSecurityTrustRequest {
                require_worker_approval: Some(approval),
            },
            T0,
        )
        .await
        .unwrap();
}

/// Report an inventory, which is the only way a Worker's scheduling facts change.
pub(super) async fn connect(store: &HubStore, inventory: WorkerInventory) {
    store
        .record_inventory(worker(), inventory, T0)
        .await
        .unwrap();
}

pub(super) async fn approve(store: &HubStore) {
    store.approve_worker(worker(), T0).await.unwrap();
}

/// A listed capability, so a Task may name it.
pub(super) async fn list_capability(store: &HubStore, name: &str) {
    let request: myrlet_protocol::CreateCapabilityRequest = serde_json::from_value(
        serde_json::json!({ "name": name, "description": "test capability" }),
    )
    .unwrap();
    store.add_capability(request, T0).await.unwrap();
}
