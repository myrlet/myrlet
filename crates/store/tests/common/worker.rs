//! Worker fixtures: pairing, inventory reports, and approval.

use protocol::{CreateCapabilityRequest, PairWorkerRequest, WorkerId, WorkerInventory};
use store::{HubStore, StoreError};

use super::T0;

pub const WORKER: &str = "wkr_000000000000";
pub const OTHER: &str = "wkr_111111111111";

pub fn worker() -> WorkerId {
    WorkerId::from(WORKER)
}

pub fn other() -> WorkerId {
    WorkerId::from(OTHER)
}

pub fn inventory(capabilities: &[&str]) -> WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": capabilities,
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap()
}

/// Register one listed capability so a Task or an inventory report may name it.
pub async fn list_capability(store: &HubStore, name: &str) {
    let request: CreateCapabilityRequest = serde_json::from_value(
        serde_json::json!({ "name": name, "description": "test capability" }),
    )
    .unwrap();
    match store.add_capability(request, T0).await {
        Ok(_) | Err(StoreError::CapabilityExists) => {}
        Err(error) => panic!("register capability {name}: {error}"),
    }
}

/// Pair the canonical test Worker and return its identity and credential.
pub async fn pair(store: &HubStore) -> (WorkerId, String) {
    pair_as(store, WORKER).await
}

pub async fn pair_as(store: &HubStore, worker_id: &str) -> (WorkerId, String) {
    let issued = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request: PairWorkerRequest = serde_json::from_value(serde_json::json!({
        "enrollmentCode": issued.enrollment_code,
        "workerId": worker_id,
    }))
    .unwrap();
    let (paired, _) = store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
    (paired.worker_id, paired.credential)
}

/// Report an inventory and approve the Worker, making it schedulable.
pub async fn connect(store: &HubStore, worker_id: &WorkerId, capabilities: &[&str]) {
    store
        .record_inventory(worker_id.clone(), inventory(capabilities), T0)
        .await
        .unwrap();
    store.approve_worker(worker_id.clone(), T0).await.unwrap();
}

/// Pair the canonical Worker, report no capabilities, and approve it.
pub async fn enrolled(store: &HubStore) -> (WorkerId, String) {
    enrolled_with(store, &[]).await
}

/// Pair the canonical Worker with `capabilities`, report them, and approve it.
pub async fn enrolled_with(store: &HubStore, capabilities: &[&str]) -> (WorkerId, String) {
    for name in capabilities {
        list_capability(store, name).await;
    }
    let (worker_id, credential) = pair(store).await;
    connect(store, &worker_id, capabilities).await;
    (worker_id, credential)
}
