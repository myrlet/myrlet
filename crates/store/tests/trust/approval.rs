//! Worker approval: a pending Worker cannot claim, and a revoked or re-paired identity
//! starts a fresh decision.

use std::collections::HashSet;

use protocol::{PairWorkerRequest, SecurityTrustSettings, TaskStatus, WorkerApprovalStatus};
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
        store.get_task(record.id).await.unwrap().status,
        TaskStatus::Queued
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
        store
            .get_task(claimed.task_id.clone())
            .await
            .unwrap()
            .status,
        TaskStatus::Starting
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

#[tokio::test]
async fn a_repaired_pending_worker_cannot_use_old_claim_authority_until_approved() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    let (worker_id, _credential) = pair(&store).await;
    connect(&store, inventory(&["shell"])).await;
    approve(&store).await;
    let (record, _, _) = store
        .create_task(
            "claimed".into(),
            definition("shell"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            record.id.clone(),
            protocol::LifecycleReport {
                seq: 1,
                observed_at_ms: T0,
                event: protocol::LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
            },
            T0,
        )
        .await
        .unwrap();

    store.revoke_worker(worker(), T0 + 1).await.unwrap();
    let (repaired, new_credential) = pair(&store).await;
    assert_eq!(repaired, worker_id);
    assert_eq!(repaired, worker());
    let row = store
        .get_worker(worker(), HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(row.approval, WorkerApprovalStatus::Pending);

    // The fresh pending pairing inherits neither claim read visibility nor write authority.
    assert!(
        store
            .worker_task_read(worker(), record.id.clone())
            .await
            .unwrap()
            .is_none(),
        "a pending re-pair must not read the old claimed Task"
    );
    let progress: protocol::ProgressReportRequest = serde_json::from_value(serde_json::json!({
        "observedAtMs": 2,
        "roundNumber": 1,
        "progress": [{ "index": 1, "title": "step", "status": "running", "estimateMin": 1 }],
    }))
    .unwrap();
    let denied = store
        .record_progress(worker(), record.id.clone(), progress.clone(), T0 + 2)
        .await;
    assert!(
        matches!(denied, Err(StoreError::Unauthorized)),
        "{denied:?}"
    );
    let denied = store
        .report_lifecycle(
            worker(),
            record.id.clone(),
            protocol::LifecycleReport {
                seq: 2,
                observed_at_ms: T0 + 2,
                event: protocol::LifecycleEvent::Finish,
            },
            T0 + 2,
        )
        .await;
    assert!(
        matches!(denied, Err(StoreError::Unauthorized)),
        "{denied:?}"
    );
    let denied = store.worker_result(worker(), record.id.clone()).await;
    assert!(
        matches!(denied, Err(StoreError::Unauthorized)),
        "{denied:?}"
    );
    let denied = store.require_upload(worker(), record.id.clone()).await;
    assert!(
        matches!(denied, Err(StoreError::Unauthorized)),
        "{denied:?}"
    );

    // Admin approval restores the same Worker ID's claim authority for the new credential.
    store.approve_worker(worker(), T0 + 3).await.unwrap();
    assert!(store
        .worker_task_read(worker(), record.id.clone())
        .await
        .unwrap()
        .is_some());
    store
        .record_progress(worker(), record.id.clone(), progress, T0 + 4)
        .await
        .expect("approved claim can report progress");
    assert_eq!(
        store
            .authenticate_worker(new_credential)
            .await
            .unwrap()
            .worker_id,
        worker()
    );
}

#[tokio::test]
async fn one_time_auto_approve_code_approves_only_that_pairing() {
    let store = HubStore::open_in_memory().unwrap();
    let issued = store
        .create_enrollment_code(Some(600), None, true, T0)
        .await
        .unwrap();
    assert!(issued.auto_approve);
    let request: PairWorkerRequest = serde_json::from_value(serde_json::json!({
        "enrollmentCode": issued.enrollment_code,
        "workerId": "0000000000000000",
    }))
    .unwrap();
    let (paired, _) = store.redeem_pairing_code(request, T0).await.unwrap();
    assert_eq!(paired.worker_id, worker());
    let detail = store
        .get_worker(worker(), HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(detail.approval, WorkerApprovalStatus::Approved);
    assert_eq!(
        store.load_settings().await.unwrap(),
        SecurityTrustSettings {
            require_worker_approval: true,
        },
        "global approval policy is unchanged"
    );

    // A later ordinary code still creates a pending Worker.
    let ordinary = store
        .create_enrollment_code(Some(600), None, false, T0)
        .await
        .unwrap();
    assert!(!ordinary.auto_approve);
    let request: PairWorkerRequest = serde_json::from_value(serde_json::json!({
        "enrollmentCode": ordinary.enrollment_code,
        "workerId": "1111111111110000",
    }))
    .unwrap();
    store.redeem_pairing_code(request, T0).await.unwrap();
    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    let other = snapshot
        .iter()
        .find(|entry| entry.worker_id.as_str() == "1111111111110000")
        .unwrap();
    assert_eq!(other.approval, WorkerApprovalStatus::Pending);
}
