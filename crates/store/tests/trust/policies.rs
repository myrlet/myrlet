//! The Security & Trust policy matrix: approval can be defaulted off, and a policy change
//! never acts retroactively on an existing decision.

use std::collections::HashSet;

use protocol::WorkerApprovalStatus;
use store::HubStore;

use super::helpers::{pair, set_policy, T0};

#[tokio::test]
async fn disabling_approval_admits_a_new_pairing_immediately() {
    let store = HubStore::open_in_memory().unwrap();
    set_policy(&store, false).await;
    pair(&store).await;
    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(snapshot[0].approval, WorkerApprovalStatus::Approved);
}

#[tokio::test]
async fn toggling_approval_never_changes_an_existing_decision() {
    let store = HubStore::open_in_memory().unwrap();
    pair(&store).await;
    assert_eq!(
        store
            .list_workers(HashSet::new(), Default::default())
            .await
            .unwrap()[0]
            .approval,
        WorkerApprovalStatus::Pending
    );

    // Enabling or disabling the policy leaves the already-paired Worker untouched.
    set_policy(&store, false).await;
    assert_eq!(
        store
            .list_workers(HashSet::new(), Default::default())
            .await
            .unwrap()[0]
            .approval,
        WorkerApprovalStatus::Pending
    );
    store
        .approve_worker(super::helpers::worker(), T0)
        .await
        .unwrap();
    set_policy(&store, true).await;
    assert_eq!(
        store
            .list_workers(HashSet::new(), Default::default())
            .await
            .unwrap()[0]
            .approval,
        WorkerApprovalStatus::Approved
    );
}
