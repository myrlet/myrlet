//! In-transaction authorization: a coordination write or execution report rechecks the
//! Worker's current revocation and tier with the write it guards, so a request authorized
//! before a revoke, rotate, or demotion cannot commit afterwards.

use protocol::{
    ActivityItem, ActivityUploadRequest, LifecycleEvent, LifecycleReport, LinkRegistrationRequest,
    PermissionTier, ProgressReportRequest, ResultReportRequest, RoundResultReport,
    TaskCancelledPayload, TaskDefinition, TaskId, WorkerUpdateRequest,
};
use store::{HubStore, StoreError};

use super::helpers::{
    approve, claim, connect, definition, inventory, list_capability, pair, set_policy, T0,
};
use crate::common::worker::{pair_as, OTHER};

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
        "roundNumber": 1,
        "progress": [{ "index": 1, "title": "step", "status": "running", "estimateMin": 1 }],
    }))
    .unwrap()
}

fn result(observed_at_ms: i64) -> ResultReportRequest {
    serde_json::from_value(serde_json::json!({ "observedAtMs": observed_at_ms, "text": "# done" }))
        .unwrap()
}

fn finish() -> LifecycleReport {
    LifecycleReport {
        seq: 1,
        observed_at_ms: T0,
        event: LifecycleEvent::Finish,
    }
}

fn activity() -> ActivityUploadRequest {
    ActivityUploadRequest {
        run: None,
        items: vec![ActivityItem::new(
            0,
            protocol::ActivityData::Message(protocol::MessageData {
                role: protocol::MessageRole::User,
                status: protocol::ActivityStatus::Completed,
                text: "prompt".into(),
                is_synthetic: None,
            }),
        )],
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
async fn owner_worker(store: &HubStore) -> (protocol::WorkerId, String) {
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
    let caller = store::access::Coordinator::worker(worker_id.clone(), &credential);

    // Baseline: an owner-tier Worker creates root and child Tasks before revocation.
    let (root, _, _) = store
        .create_task("root".into(), definition("shell"), caller.clone(), T0)
        .await
        .unwrap();
    store
        .create_task("child".into(), child(&root.id), caller.clone(), T0)
        .await
        .unwrap();

    store.revoke_worker(worker_id.clone(), T0).await.unwrap();

    // Both a child write and a new root are refused inside the write transaction, even
    // though the request authenticated before the revoke committed.
    let denied_child = store
        .create_task("child-2".into(), child(&root.id), caller.clone(), T0)
        .await;
    assert!(
        matches!(denied_child, Err(StoreError::Unauthorized)),
        "{denied_child:?}"
    );
    let denied_root = store
        .create_task("root-2".into(), definition("shell"), caller.clone(), T0)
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
    let caller = store::access::Coordinator::worker(worker_id.clone(), &credential);
    let (root, _, _) = store
        .create_task("root".into(), definition("shell"), caller.clone(), T0)
        .await
        .unwrap();

    // Demotion keeps the stored `ownerWorkerId` but removes coordination authority.
    store
        .update_worker_attributes(worker_id.clone(), tier(PermissionTier::Worker), T0)
        .await
        .unwrap();

    let denied = store
        .create_task("child".into(), child(&root.id), caller.clone(), T0)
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
    connect(&store, inventory(&["shell"])).await;
    approve(&store).await;

    let (task, _, _) = store
        .create_task(
            "execute".into(),
            definition("shell"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    store
        .claim_task(worker_id.clone(), claim(&task.id), T0)
        .await
        .unwrap();

    // Baseline: every execution report is accepted for the claimant. The Task must open a
    // Round before Progress can be stored against it.
    store
        .report_lifecycle(
            worker_id.clone(),
            task.id.clone(),
            LifecycleReport {
                seq: 1,
                observed_at_ms: T0,
                event: LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
            },
            T0,
        )
        .await
        .unwrap();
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
        .report_lifecycle(worker_id.clone(), task.id.clone(), finish(), T0)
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
    assert!(
        store
            .worker_task_read(worker_id.clone(), task.id.clone())
            .await
            .unwrap()
            .is_none(),
        "a revoked Worker's retained claim grants no read visibility"
    );
    let missing = TaskId::new("0000000000000000").unwrap();
    for id in [&task.id, &missing] {
        let claim = store.claim_task(worker_id.clone(), claim(id), T0).await;
        assert!(
            matches!(claim, Err(StoreError::Unauthorized)),
            "{id}: {claim:?}"
        );
        let upload = store.require_upload(worker_id.clone(), id.clone()).await;
        assert!(
            matches!(upload, Err(StoreError::Unauthorized)),
            "{id}: {upload:?}"
        );
    }

    // Nothing was committed after revocation.
    let stored = store.get_task(task.id).await.unwrap();
    assert_eq!(
        stored.state,
        protocol::TaskState::Execution(protocol::TaskStatus::Running)
    );
    assert_eq!(stored.cancel_state, None);
}

#[tokio::test]
async fn queued_coordination_with_rotated_credential_cannot_write_or_replay() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    let (worker_id, credential) = owner_worker(&store).await;
    let old = store::access::Coordinator::worker(worker_id.clone(), &credential);
    let task = store
        .create_task("before".into(), definition("shell"), old.clone(), T0)
        .await
        .unwrap()
        .0;
    let (rotated, _) = store
        .rotate_worker_credential(worker_id.clone(), T0 + 1)
        .await
        .unwrap();
    for key in ["before", "after"] {
        let denied = store
            .create_task(key.into(), definition("shell"), old.clone(), T0)
            .await;
        assert!(matches!(denied, Err(StoreError::Unauthorized)));
    }
    let current = store::access::Coordinator::worker(worker_id, &rotated.credential);
    let replay = store
        .create_task("before".into(), definition("shell"), current, T0)
        .await
        .unwrap();
    assert!(replay.2);
    assert_eq!(replay.0.id, task.id);
}

#[tokio::test]
async fn missing_tasks_and_foreign_claims_are_indistinguishable_for_reports() {
    let store = HubStore::open_in_memory().unwrap();
    set_policy(&store, false).await;
    list_capability(&store, "shell").await;
    let (worker_id, _credential) = pair(&store).await;
    connect(&store, inventory(&["shell"])).await;
    approve(&store).await;
    let (task, _, _) = store
        .create_task(
            "execute".into(),
            definition("shell"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    store
        .claim_task(worker_id, claim(&task.id), T0)
        .await
        .unwrap();
    let (other_worker, _) = pair_as(&store, OTHER).await;
    let missing = TaskId::new("0000000000000000").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let artifact_root = dir.path().join("artifacts");

    for id in [&task.id, &missing] {
        let call = store
            .record_progress(other_worker.clone(), id.clone(), progress(1), T0)
            .await;
        assert!(
            matches!(call, Err(StoreError::Unauthorized)),
            "{id}: {call:?}"
        );
        let call = store
            .record_result(other_worker.clone(), id.clone(), result(1), T0)
            .await;
        assert!(
            matches!(call, Err(StoreError::Unauthorized)),
            "{id}: {call:?}"
        );
        let call = store
            .report_lifecycle(other_worker.clone(), id.clone(), finish(), T0)
            .await;
        assert!(
            matches!(call, Err(StoreError::Unauthorized)),
            "{id}: {call:?}"
        );
        let call = store
            .record_activity(other_worker.clone(), id.clone(), activity(), T0)
            .await;
        assert!(
            matches!(call, Err(StoreError::Unauthorized)),
            "{id}: {call:?}"
        );
        let call = store
            .record_round_result(
                other_worker.clone(),
                id.clone(),
                1,
                RoundResultReport {
                    observed_at_ms: T0,
                    text: Some("x".into()),
                    usage: None,
                    tool_duration_ms: None,
                    tool_call_count: None,
                    tool_error_count: None,
                },
                T0,
            )
            .await;
        assert!(
            matches!(call, Err(StoreError::Unauthorized)),
            "{id}: {call:?}"
        );
        let call = store.worker_result(other_worker.clone(), id.clone()).await;
        assert!(
            matches!(call, Err(StoreError::Unauthorized)),
            "{id}: {call:?}"
        );
        let call = store.require_upload(other_worker.clone(), id.clone()).await;
        assert!(
            matches!(call, Err(StoreError::Unauthorized)),
            "{id}: {call:?}"
        );
        let call = store
            .register_link(
                other_worker.clone(),
                id.clone(),
                "lnk_1".into(),
                LinkRegistrationRequest {
                    title: None,
                    url: "https://example.com".into(),
                    source_round_number: None,
                },
                T0,
            )
            .await;
        assert!(
            matches!(call, Err(StoreError::Unauthorized)),
            "{id}: {call:?}"
        );
        let call = store
            .delete_link(other_worker.clone(), id.clone(), "lnk_1".into(), T0)
            .await;
        assert!(
            matches!(call, Err(StoreError::Unauthorized)),
            "{id}: {call:?}"
        );
        let call = store
            .delete_artifact(
                artifact_root.clone(),
                other_worker.clone(),
                id.clone(),
                "art_1".into(),
                T0,
            )
            .await;
        assert!(
            matches!(call, Err(StoreError::Unauthorized)),
            "{id}: {call:?}"
        );
    }
}

#[tokio::test]
async fn a_rotated_worker_proof_is_rejected_at_the_execution_write_boundary() {
    let store = HubStore::open_in_memory().unwrap();
    set_policy(&store, false).await;
    list_capability(&store, "shell").await;
    let (worker_id, credential) = pair(&store).await;
    connect(&store, inventory(&["shell"])).await;
    approve(&store).await;

    let proof = store::access::WorkerProof::new(worker_id.clone(), &credential);
    store
        .verify_worker_credential(proof.clone())
        .await
        .expect("the current credential proof verifies");
    let (rotated, _) = store
        .rotate_worker_credential(worker_id.clone(), T0 + 1)
        .await
        .unwrap();
    let denied = store.verify_worker_credential(proof).await;
    assert!(
        matches!(denied, Err(StoreError::Unauthorized)),
        "{denied:?}"
    );
    let current = store::access::WorkerProof::new(worker_id, &rotated.credential);
    store
        .verify_worker_credential(current)
        .await
        .expect("the rotated credential verifies");
}
