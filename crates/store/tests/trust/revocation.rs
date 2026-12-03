//! In-transaction authorization: a coordination write or execution report rechecks the
//! Worker's current revocation and tier with the write it guards, so a request authorized
//! before a revoke, rotate, or demotion cannot commit afterwards.

use myrlet_protocol::{
    ActivityItem, ActivityUploadRequest, FinishReportRequest, PermissionTier,
    ProgressReportRequest, ResultReportRequest, TaskCancelledPayload, TaskDefinition, TaskId,
    WorkerUpdateRequest,
};
use myrlet_store::{HubStore, StoreError};

use super::helpers::{
    approve, claim, connect, definition, inventory, list_capability, pair, set_policy, T0,
};

fn tier(tier: PermissionTier) -> WorkerUpdateRequest {
    WorkerUpdateRequest {
        permission_tier: Some(tier),
        ..Default::default()
    }
}

fn child(parent: &TaskId) -> TaskDefinition {
    let mut definition = definition("shell");
    definition.parent_task_id = Some(parent.clone());
    definition
}

fn progress(observed_at_ms: i64) -> ProgressReportRequest {
    serde_json::from_value(serde_json::json!({
        "observedAtMs": observed_at_ms,
        "progress": [{ "index": 1, "title": "step", "status": "running" }],
    }))
    .unwrap()
}

fn result(observed_at_ms: i64) -> ResultReportRequest {
    serde_json::from_value(serde_json::json!({ "observedAtMs": observed_at_ms, "text": "# done" }))
        .unwrap()
}

fn finish() -> FinishReportRequest {
    serde_json::from_value(serde_json::json!({})).unwrap()
}

fn activity() -> ActivityUploadRequest {
    ActivityUploadRequest {
        run: None,
        items: vec![ActivityItem {
            seq: 0,
            kind: myrlet_protocol::ActivityKind::Prompt,
            text: Some("prompt".into()),
            name: None,
            input: None,
            output: None,
            is_error: None,
            status: None,
        }],
        harness_summary: None,
    }
}

fn cancellation(task_id: &TaskId) -> TaskCancelledPayload {
    serde_json::from_value(serde_json::json!({
        "taskId": task_id.as_str(),
        "state": "confirmed",
        "reason": null,
    }))
    .unwrap()
}

/// Pair a Worker and promote it to `owner`, the tier Task coordination requires.
async fn owner_worker(store: &HubStore) -> (myrlet_protocol::WorkerId, String) {
    set_policy(store, false).await;
    let (worker_id, credential) = pair(store).await;
    store
        .update_worker_attributes(worker_id.clone(), tier(PermissionTier::Owner), T0)
        .await
        .unwrap();
    (worker_id, credential)
}

#[tokio::test]
async fn a_revoked_owner_can_no_longer_create_tasks() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    let (worker_id, credential) = owner_worker(&store).await;
    let caller = myrlet_store::access::CoordinationCredential::new(worker_id.clone(), &credential);

    // Baseline: an owner-tier Worker creates root and child Tasks before revocation.
    let (root, _, _) = store
        .create_task(
            "root".into(),
            definition("shell"),
            Some(caller.clone()),
            T0,
        )
        .await
        .unwrap();
    store
        .create_task("child".into(), child(&root.id), Some(caller.clone()), T0)
        .await
        .unwrap();

    store.revoke_worker(worker_id.clone(), T0).await.unwrap();

    // Both a child write and a new root are refused inside the write transaction, even
    // though the request authenticated before the revoke committed.
    let denied_child = store
        .create_task(
            "child-2".into(),
            child(&root.id),
            Some(caller.clone()),
            T0,
        )
        .await;
    assert!(
        matches!(denied_child, Err(StoreError::Unauthorized)),
        "{denied_child:?}"
    );
    let denied_root = store
        .create_task(
            "root-2".into(),
            definition("shell"),
            Some(caller.clone()),
            T0,
        )
        .await;
    assert!(
        matches!(denied_root, Err(StoreError::Unauthorized)),
        "{denied_root:?}"
    );
}

#[tokio::test]
async fn a_demoted_owner_can_no_longer_coordinate_tasks() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    let (worker_id, credential) = owner_worker(&store).await;
    let caller = myrlet_store::access::CoordinationCredential::new(worker_id.clone(), &credential);
    let (root, _, _) = store
        .create_task(
            "root".into(),
            definition("shell"),
            Some(caller.clone()),
            T0,
        )
        .await
        .unwrap();

    // Demotion keeps the stored `ownerWorkerId` but removes coordination authority.
    store
        .update_worker_attributes(worker_id.clone(), tier(PermissionTier::Worker), T0)
        .await
        .unwrap();

    let denied = store
        .create_task("child".into(), child(&root.id), Some(caller.clone()), T0)
        .await;
    assert!(
        matches!(denied, Err(StoreError::OwnerTierRequired)),
        "{denied:?}"
    );
}

#[tokio::test]
async fn a_revoked_worker_can_no_longer_report_on_its_claim() {
    let store = HubStore::open_in_memory().unwrap();
    set_policy(&store, false).await;
    list_capability(&store, "shell").await;
    let (worker_id, _credential) = pair(&store).await;
    connect(&store, inventory("shell")).await;
    approve(&store).await;

    let (task, _, _) = store
        .create_task("execute".into(), definition("shell"), None, T0)
        .await
        .unwrap();
    store
        .claim_task(worker_id.clone(), claim(task.id.as_str()), T0)
        .await
        .unwrap();

    // Baseline: every execution report is accepted for the claimant.
    store
        .record_progress(worker_id.clone(), task.id.clone(), progress(1), T0)
        .await
        .unwrap();

    store.revoke_worker(worker_id.clone(), T0).await.unwrap();

    let report = store
        .record_progress(worker_id.clone(), task.id.clone(), progress(2), T0)
        .await;
    assert!(
        matches!(report, Err(StoreError::Unauthorized)),
        "{report:?}"
    );
    let result = store
        .record_result(worker_id.clone(), task.id.clone(), result(2), T0)
        .await;
    assert!(
        matches!(result, Err(StoreError::Unauthorized)),
        "{result:?}"
    );
    let finish = store
        .record_finish(worker_id.clone(), task.id.clone(), finish(), T0)
        .await;
    assert!(
        matches!(finish, Err(StoreError::Unauthorized)),
        "{finish:?}"
    );
    let activity = store
        .record_activity(worker_id.clone(), task.id.clone(), activity(), T0)
        .await;
    assert!(
        matches!(activity, Err(StoreError::Unauthorized)),
        "{activity:?}"
    );
    let cancellation = store
        .record_cancellation_report(worker_id.clone(), cancellation(&task.id), T0)
        .await;
    assert!(
        matches!(cancellation, Err(StoreError::Unauthorized)),
        "{cancellation:?}"
    );
    let read = store
        .worker_result(worker_id.clone(), task.id.clone())
        .await;
    assert!(matches!(read, Err(StoreError::Unauthorized)), "{read:?}");

    // Nothing was committed after revocation.
    let stored = store.get_task(task.id).await.unwrap();
    assert_eq!(stored.status, myrlet_protocol::TaskStatus::Dispatched);
    assert_eq!(stored.cancel_state, None);
}

#[tokio::test]
async fn queued_coordination_with_rotated_credential_cannot_write_or_replay() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    let (worker_id, credential) = owner_worker(&store).await;
    let old = myrlet_store::access::CoordinationCredential::new(worker_id.clone(), &credential);
    let task = store
        .create_task("before".into(), definition("shell"), Some(old.clone()), T0)
        .await
        .unwrap()
        .0;
    let (rotated, _) = store
        .rotate_worker_credential("hub_1".into(), worker_id.clone(), T0 + 1)
        .await
        .unwrap();
    let seq = store.latest_seq().await.unwrap();
    for key in ["before", "after"] {
        let denied = store
            .create_task(key.into(), definition("shell"), Some(old.clone()), T0)
            .await;
        assert!(matches!(denied, Err(StoreError::Unauthorized)));
    }
    assert_eq!(store.latest_seq().await.unwrap(), seq);
    let current =
        myrlet_store::access::CoordinationCredential::new(worker_id, &rotated.credential);
    let replay = store
        .create_task("before".into(), definition("shell"), Some(current), T0)
        .await
        .unwrap();
    assert!(replay.2);
    assert_eq!(replay.0.id, task.id);
    assert_eq!(store.latest_seq().await.unwrap(), seq);
}
