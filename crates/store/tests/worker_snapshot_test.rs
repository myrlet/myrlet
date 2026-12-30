//! Worker Snapshot projection: per-Worker claimed counts and derived unknown
//! capabilities come from batch loads, not one query pair per Worker.

use std::collections::HashSet;

use protocol::WorkerId;
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::task::{claim_slot, definition, submit};
use common::worker::{connect, list_capability, pair_as, OTHER, WORKER};
use common::T0;

async fn submit_and_claim(store: &HubStore, worker_id: &WorkerId, key: &str, slot: &str) {
    let task_id = submit(store, key, definition(key)).await;
    store
        .claim_task(worker_id.clone(), claim_slot(&task_id, slot), T0)
        .await
        .unwrap();
}

#[tokio::test]
async fn each_worker_gets_its_own_claimed_count_and_unknown_capabilities() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    list_capability(&store, "docker").await;

    let (worker_a, _credential) = pair_as(&store, WORKER).await;
    let (worker_b, _credential) = pair_as(&store, OTHER).await;
    connect(&store, &worker_a, &["shell", "gone"]).await;
    connect(&store, &worker_b, &["docker", "missing"]).await;

    // A reports two configured Slots so two Tasks can hold distinct active claims.
    let two_slots: protocol::WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 2,
        "capabilities": ["shell", "gone"],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap();
    store
        .record_inventory(worker_a.clone(), two_slots, T0)
        .await
        .unwrap();
    submit_and_claim(&store, &worker_a, "a-1", "slot-1").await;
    submit_and_claim(&store, &worker_a, "a-2", "slot-2").await;
    submit_and_claim(&store, &worker_b, "b-1", "slot-1").await;

    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(snapshot.len(), 2);
    let a = snapshot
        .iter()
        .find(|worker| worker.worker_id == worker_a)
        .expect("Worker A is projected");
    let b = snapshot
        .iter()
        .find(|worker| worker.worker_id == worker_b)
        .expect("Worker B is projected");
    assert_eq!(a.active_tasks, 2);
    assert_eq!(a.unknown_capabilities, ["gone"]);
    assert_eq!(b.active_tasks, 1);
    assert_eq!(b.unknown_capabilities, ["missing"]);

    // The single-Worker read keeps the identical projection.
    let single_a = store
        .get_worker(worker_a.clone(), HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(single_a.active_tasks, 2);
    assert_eq!(single_a.unknown_capabilities, ["gone"]);
    let single_b = store
        .get_worker(worker_b.clone(), HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(single_b.active_tasks, 1);
    assert_eq!(single_b.unknown_capabilities, ["missing"]);
}

#[tokio::test]
async fn global_snapshot_preserves_worker_online_draining_and_slot_inventory() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    let (worker_a, _) = pair_as(&store, WORKER).await;
    let (worker_b, _) = pair_as(&store, OTHER).await;
    let inventory_a: protocol::WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 3,
        "capabilities": ["shell", "gone"],
        "executors": [{"kind": "codex", "models": []}],
    }))
    .unwrap();
    let inventory_b: protocol::WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 2,
        "capabilities": ["shell"],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap();
    store
        .record_inventory(worker_a.clone(), inventory_a, T0)
        .await
        .unwrap();
    store
        .record_inventory(worker_b.clone(), inventory_b, T0)
        .await
        .unwrap();
    store.approve_worker(worker_a.clone(), T0).await.unwrap();
    store.approve_worker(worker_b.clone(), T0).await.unwrap();
    submit_and_claim(&store, &worker_a, "global-a", "slot-2").await;
    store
        .update_worker_attributes(
            worker_a.clone(),
            protocol::WorkerUpdateRequest {
                draining: Some(true),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();

    let online = HashSet::from([worker_a.clone()]);
    let snapshot = store
        .list_snapshot(online, Default::default(), 100, T0 + 1)
        .await
        .unwrap();
    let a = snapshot
        .workers
        .iter()
        .find(|worker| worker.worker_id == worker_a)
        .unwrap();
    let b = snapshot
        .workers
        .iter()
        .find(|worker| worker.worker_id == worker_b)
        .unwrap();
    assert!(a.online);
    assert!(a.draining);
    assert_eq!(a.active_tasks, 1);
    assert_eq!(a.inventory.as_ref().unwrap().slots, 3);
    assert_eq!(a.unknown_capabilities, ["gone"]);
    assert!(!b.online);
    assert!(!b.draining);
    assert_eq!(b.active_tasks, 0);
    assert_eq!(b.inventory.as_ref().unwrap().slots, 2);
}
