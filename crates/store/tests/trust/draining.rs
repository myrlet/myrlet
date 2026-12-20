//! Hub-side Worker `draining` switch: a draining Worker claims no new Task while its
//! existing claims keep reporting and settling, and clearing the switch resumes claims.

use std::collections::HashSet;

use protocol::{LifecycleEvent, RoundEndReason, WorkerUpdateRequest};
use store::HubStore;

use super::helpers::{
    approve, claim, connect, definition, inventory, list_capability, pair, worker, T0,
};

use crate::common::task::manual_definition;
use crate::common::worker::{other, pair_as, OTHER};

fn begin(now_ms: i64) -> protocol::LifecycleReport {
    protocol::LifecycleReport {
        seq: 1,
        observed_at_ms: now_ms,
        event: LifecycleEvent::Begin {
            round_number: 1,
            request_id: None,
        },
    }
}

fn settle_idle(now_ms: i64) -> protocol::LifecycleReport {
    protocol::LifecycleReport {
        seq: 2,
        observed_at_ms: now_ms,
        event: LifecycleEvent::Settle {
            round_number: 1,
            reason: RoundEndReason::Idle,
        },
    }
}

fn set_draining(still: bool) -> WorkerUpdateRequest {
    WorkerUpdateRequest {
        draining: Some(still),
        ..Default::default()
    }
}

#[tokio::test]
async fn a_draining_worker_claims_no_new_task_and_resumes_immediately() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    let (worker_id, _credential) = pair(&store).await;
    let (other_id, _credential) = pair_as(&store, OTHER).await;
    connect(&store, inventory(&["shell"])).await;
    approve(&store).await;
    // Two Slots let one claim stay retained while a later resumed claim uses `slot-2`.
    let two_slots: protocol::WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 2,
        "capabilities": ["shell"],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap();
    store
        .record_inventory(worker_id.clone(), two_slots, T0)
        .await
        .unwrap();

    // The other Worker is schedulable too, with explicit capability-list registration.
    store
        .record_inventory(other(), inventory(&["shell"]), T0)
        .await
        .unwrap();
    store.approve_worker(other(), T0).await.unwrap();

    // Claim one Task before draining so an existing claim can keep reporting.
    let mut active_definition = manual_definition("active");
    active_definition.routing.required_capabilities = vec!["shell".into()];
    let (active, _, _) = store
        .create_task(
            "active".into(),
            active_definition,
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    store
        .claim_task(worker(), claim(&active.id), T0)
        .await
        .unwrap();

    let (updated, event) = store
        .update_worker_attributes(worker(), set_draining(true), T0)
        .await
        .unwrap();
    assert!(updated.draining);
    let event = event.expect("draining change emits an event");
    assert_eq!(event.kind, "worker.updated");
    assert_eq!(
        event.payload["changedFields"],
        serde_json::json!(["draining"])
    );

    // Snapshot, single-Worker read, and both detail views expose the switch.
    let snapshots = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    let drained = snapshots
        .iter()
        .find(|entry| entry.worker_id == worker_id)
        .unwrap();
    assert!(drained.draining);
    assert!(!drained.is_schedulable());
    assert!(!drained.may_receive_work());
    let single = store
        .get_worker(worker_id.clone(), HashSet::new(), Default::default())
        .await
        .unwrap();
    assert!(single.draining);

    // Wakeup scheduling sees only the non-draining online Worker.
    let online: HashSet<_> = [worker_id.clone(), other_id.clone()].into_iter().collect();
    let schedulable: Vec<_> = store
        .scheduling_workers(online)
        .await
        .unwrap()
        .into_iter()
        .map(|entry| entry.worker_id)
        .collect();
    assert_eq!(schedulable, vec![other_id.clone()]);

    let (queued, _, _) = store
        .create_task(
            "queued".into(),
            definition("shell"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();

    // A fresh draining Worker finds no claimable Task and cannot claim it; the other
    // eligible Worker can.
    let admin_detail = store
        .worker_detail(
            worker_id.clone(),
            HashSet::new(),
            Default::default(),
            store::access::WorkerView::Admin,
            50,
        )
        .await
        .unwrap();
    assert!(admin_detail.worker.draining);
    assert!(admin_detail.claimable_task_ids.is_empty());
    let refused = store.claim_task(worker(), claim(&queued.id), T0).await;
    assert!(
        matches!(refused, Err(store::StoreError::InvalidTransition)),
        "a draining Worker must not claim: {refused:?}"
    );
    store
        .claim_task(other(), claim(&queued.id), T0)
        .await
        .expect("another non-draining Worker claims the queued Task");

    // The existing claim keeps reporting while the Worker drains.
    store
        .report_lifecycle(worker(), active.id.clone(), begin(T0 + 1), T0 + 1)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), active.id.clone(), settle_idle(T0 + 2), T0 + 2)
        .await
        .unwrap();
    let settled = store.get_task(active.id.clone()).await.unwrap();
    assert_eq!(settled.claimed_worker_id, Some(worker_id.clone()));
    assert_eq!(
        settled.state,
        protocol::TaskState::Execution(protocol::TaskStatus::Idle)
    );

    // Repeating the same switch emits no event; clearing it restores claims at once.
    let (_, no_event) = store
        .update_worker_attributes(worker(), set_draining(true), T0)
        .await
        .unwrap();
    assert!(no_event.is_none());
    let (cleared, event) = store
        .update_worker_attributes(worker(), set_draining(false), T0)
        .await
        .unwrap();
    assert!(!cleared.draining);
    assert_eq!(
        event.unwrap().payload["changedFields"],
        serde_json::json!(["draining"])
    );

    // The active idle Task retains its Slot; a new Task on the free Slot is claimable at
    // once after clearing draining.
    let (resumed, _, _) = store
        .create_task(
            "resumed".into(),
            definition("shell"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let resumed_claim = protocol::ClaimTaskRequest {
        task_id: resumed.id.clone(),
        slot_id: "slot-2".into(),
        executor_kind: None,
        capabilities: Vec::new(),
    };
    let (committed, _) = store
        .claim_task(worker(), resumed_claim, T0)
        .await
        .expect("clearing draining restores claims immediately");
    assert_eq!(committed.task_id, resumed.id);
    assert_eq!(committed.slot_id.as_str(), "slot-2");

    let online: HashSet<_> = [worker_id.clone()].into_iter().collect();
    let schedulable: Vec<_> = store
        .scheduling_workers(online)
        .await
        .unwrap()
        .into_iter()
        .map(|entry| entry.worker_id)
        .collect();
    assert_eq!(schedulable, vec![worker_id]);
}

#[tokio::test]
async fn repairing_a_revoked_worker_resets_draining() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = pair(&store).await;
    store
        .update_worker_attributes(worker_id.clone(), set_draining(true), T0)
        .await
        .unwrap();
    store
        .rotate_worker_credential(worker_id.clone(), T0)
        .await
        .unwrap();
    assert!(
        store
            .get_worker(worker_id.clone(), HashSet::new(), Default::default())
            .await
            .unwrap()
            .draining,
        "credential rotation preserves draining"
    );

    store.revoke_worker(worker_id.clone(), T0).await.unwrap();
    let denied = store
        .update_worker_attributes(worker_id.clone(), set_draining(false), T0)
        .await;
    assert!(matches!(denied, Err(store::StoreError::InvalidTransition)));

    let (repaired, _credential) = pair_as(&store, crate::common::worker::WORKER).await;
    assert_eq!(repaired, worker_id);
    assert!(
        !store
            .get_worker(worker_id, HashSet::new(), Default::default())
            .await
            .unwrap()
            .draining,
        "a fresh pairing starts non-draining"
    );
}
