//! Worker approval: a pending Worker cannot claim, and a revoked or re-paired identity
//! starts a fresh decision.

use std::collections::HashSet;

use protocol::{SecurityTrustSettings, TaskStatus, WorkerApprovalStatus};
use store::{HubStore, StoreError};

use super::helpers::{
    approve, claim, connect, definition, inventory, list_capability, pair, worker, T0,
};

#[tokio::test]
async fn the_policy_defaults_on_and_a_pending_worker_cannot_claim() {
    let store = HubStore::open_in_memory().unwrap();
    assert_eq!(
        store.load_settings().await.unwrap(),
        SecurityTrustSettings {
            require_worker_approval: true,
        }
    );
    list_capability(&store, "shell").await;
    let (worker_id, credential) = pair(&store).await;
    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(snapshot[0].approval, WorkerApprovalStatus::Pending);
    assert!(snapshot[0].inventory.is_none(), "no report yet");

    // A pending Worker may still connect, report its inventory, and read; it just cannot claim.
    connect(&store, inventory(&["shell"])).await;
    assert_eq!(
        store
            .authenticate_worker(credential)
            .await
            .unwrap()
            .worker_id,
        worker_id
    );
    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(snapshot[0].inventory.as_ref().unwrap().slots, 1);
    let (record, _, _) = store
        .create_task(
            "pending".into(),
            definition("shell"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let refused = store.claim_task(worker(), claim(&record.id), T0).await;
    assert!(matches!(refused, Err(StoreError::InvalidTransition)));
    assert_eq!(
        store.get_task(record.id).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
}

#[tokio::test]
async fn approval_alone_admits_a_claim() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    pair(&store).await;
    connect(&store, inventory(&["shell"])).await;
    let (record, _, _) = store
        .create_task(
            "waiting".into(),
            definition("shell"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let gated = store.claim_task(worker(), claim(&record.id), T0).await;
    assert!(matches!(gated, Err(StoreError::InvalidTransition)));

    approve(&store).await;
    let (claimed, _) = store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(claimed.task_id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Starting)
    );
}

#[tokio::test]
async fn a_pending_worker_can_be_revoked_and_a_repaired_id_starts_fresh() {
    let store = HubStore::open_in_memory().unwrap();
    let (_id, credential) = pair(&store).await;
    connect(&store, inventory(&["shell"])).await;
    store.revoke_worker(worker(), T0).await.unwrap();
    assert_eq!(
        store
            .get_worker(worker(), HashSet::new(), Default::default())
            .await
            .unwrap()
            .approval,
        WorkerApprovalStatus::Revoked
    );
    let denied = store.authenticate_worker(credential).await;
    assert!(matches!(denied, Err(StoreError::Unauthorized)));
    let approve_revoked = store.approve_worker(worker(), T0).await;
    assert!(matches!(
        approve_revoked,
        Err(StoreError::InvalidTransition)
    ));

    // Re-pairing the revoked ID starts a fresh decision and clears the stored inventory.
    let (repaired, credential) = pair(&store).await;
    assert_eq!(repaired, worker());
    let row = store
        .get_worker(worker(), HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(row.approval, WorkerApprovalStatus::Pending);
    assert!(
        row.inventory.is_none(),
        "a re-pair clears the stored inventory"
    );
    assert_eq!(
        store
            .authenticate_worker(credential)
            .await
            .unwrap()
            .worker_id,
        worker()
    );
}

#[tokio::test]
async fn rotation_preserves_approval_and_inventory() {
    let store = HubStore::open_in_memory().unwrap();
    pair(&store).await;
    connect(&store, inventory(&["shell"])).await;
    approve(&store).await;
    store.rotate_worker_credential(worker(), T0).await.unwrap();
    let row = store
        .get_worker(worker(), HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(row.approval, WorkerApprovalStatus::Approved);
    assert_eq!(row.inventory.unwrap().slots, 1);
}
