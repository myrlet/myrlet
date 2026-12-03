//! Ownership, takeover, pairing, and capability authority.

use crate::support::*;

#[tokio::test]
async fn takeover_idempotency_never_leaks_a_cross_caller_success() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let (_, other_token) = enrolled_other(&store).await;
    promote(&store, other()).await;
    let task = submit(&store, "take-scope", definition("take-scope")).await;

    // Worker A takes ownership under a key; replaying it returns the same result.
    let (taken, _, replay) = store
        .take_ownership(
            "take-key".into(),
            task.id.clone(),
            Some(CoordinationCredential::new(worker(), &token)),
            T0,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(taken.owner_worker_id, Some(worker()));
    let (replayed, _, replay) = store
        .take_ownership(
            "take-key".into(),
            task.id.clone(),
            Some(CoordinationCredential::new(worker(), &token)),
            T0,
        )
        .await
        .unwrap();
    assert!(replay);
    assert_eq!(replayed.owner_worker_id, Some(worker()));

    // Worker B reusing the same key actually performs its own (unconditional) takeover
    // instead of being handed Worker A's cached response.
    let (b_takeover, events, replay) = store
        .take_ownership(
            "take-key".into(),
            task.id.clone(),
            Some(CoordinationCredential::new(other(), &other_token)),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!replay, "a different caller performs its own takeover");
    assert_eq!(b_takeover.owner_worker_id, Some(other()));
    assert_eq!(events.len(), 1, "its own takeover emits its own event");
}

#[tokio::test]
async fn pairing_rotation_and_revocation_fence_credentials() {
    let store = HubStore::open_in_memory().unwrap();
    let issued = store
        .create_enrollment_code(Some(60), None, T0)
        .await
        .unwrap();
    assert_eq!(issued.expires_at_ms, T0 + 60_000);
    let request = pair_request_for(issued.enrollment_code, WORKER);
    let (paired, event) = store
        .redeem_pairing_code("hub_1".into(), request.clone(), T0)
        .await
        .unwrap();
    assert_eq!(event.kind, "worker.paired");
    assert_eq!(
        event.payload["approval"], "pending",
        "the shared approval token is used for the pairing event"
    );
    assert_eq!(
        (paired.worker_id.clone(), paired.credential.len()),
        (worker(), 64)
    );
    let authenticated = store
        .authenticate_worker(paired.credential.clone())
        .await
        .unwrap();
    assert_eq!(authenticated.worker_id, worker());
    assert_eq!(authenticated.permission_tier, PermissionTier::Worker);
    let reuse = store.redeem_pairing_code("hub_1".into(), request, T0).await;
    assert!(matches!(reuse, Err(StoreError::Unauthorized)));
    let rotated = store
        .rotate_worker_credential("hub_1".into(), worker(), T0)
        .await
        .unwrap()
        .0;
    let old = store.authenticate_worker(paired.credential).await;
    assert!(matches!(old, Err(StoreError::Unauthorized)));
    assert_eq!(
        store
            .authenticate_worker(rotated.credential.clone())
            .await
            .unwrap()
            .worker_id,
        worker()
    );
    assert_eq!(
        store.revoke_worker(worker(), T0).await.unwrap().kind,
        "worker.revoked"
    );
    let revoked = store.authenticate_worker(rotated.credential).await;
    assert!(matches!(revoked, Err(StoreError::Unauthorized)));
    let workers = store.list_workers(HashSet::new()).await.unwrap();
    assert!(workers[0].revoked && !workers[0].online);
}

#[tokio::test]
async fn a_worker_reads_only_a_result_for_a_task_it_claimed() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("known"), "known").await;
    let view = store
        .worker_result(worker(), record.id.clone())
        .await
        .unwrap();
    assert_eq!(view.task_id, record.id);
    assert!(view.text.is_none());
    let unknown = store
        .worker_result(worker(), TaskId::new("task_missing"))
        .await;
    assert!(matches!(unknown, Err(StoreError::NotFound)));
    let foreign = store
        .worker_result(WorkerId::new("wkr_ZZZZZZZZZZZZ"), record.id)
        .await;
    assert!(matches!(foreign, Err(StoreError::Unauthorized)));
}

#[tokio::test]
async fn a_worker_submission_is_owned_and_an_admin_submission_is_not() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    store
        .update_worker_attributes(
            worker(),
            myrlet_protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    let owned = submit_as(
        &store,
        "owned",
        definition("owned"),
        Some(CoordinationCredential::new(worker(), &token)),
    )
    .await;
    assert_eq!(owned.owner_worker_id, Some(worker()));
    let admin_task = submit(&store, "admin", definition("admin")).await;
    assert!(admin_task.owner_worker_id.is_none());
}

#[tokio::test]
async fn ownership_authority_inherits_down_the_tree() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    store
        .update_worker_attributes(
            worker(),
            myrlet_protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    let root = submit_as(
        &store,
        "root",
        definition("root"),
        Some(CoordinationCredential::new(worker(), &token)),
    )
    .await;
    // A child created by the owner under its own root inherits authority.
    let child_record = submit_as(
        &store,
        "child",
        child("child", &root.id),
        Some(CoordinationCredential::new(worker(), &token)),
    )
    .await;

    // The owner may edit and cancel the child it owns through its ancestor.
    store
        .update_task(
            "edit".into(),
            child_record.id.clone(),
            update_request(Vec::new()),
            Some(CoordinationCredential::new(worker(), &token)),
            T0,
        )
        .await
        .unwrap();
    store
        .cancel_task(
            "cancel".into(),
            child_record.id.clone(),
            cancel_request(),
            Some(CoordinationCredential::new(worker(), &token)),
            T0,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_worker_without_authority_is_denied_with_not_task_owner() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    store
        .update_worker_attributes(
            worker(),
            myrlet_protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    // An Admin-submitted Task has no owner, so an owner-tier Worker cannot edit it.
    let task = submit(&store, "unowned", definition("unowned")).await;
    for outcome in [
        store
            .update_task(
                "u".into(),
                task.id.clone(),
                update_request(Vec::new()),
                Some(CoordinationCredential::new(worker(), &token)),
                T0,
            )
            .await
            .map(|_| ()),
        store
            .cancel_task(
                "c".into(),
                task.id.clone(),
                cancel_request(),
                Some(CoordinationCredential::new(worker(), &token)),
                T0,
            )
            .await
            .map(|_| ()),
        store
            .finish_coordination_task(
                "f".into(),
                task.id.clone(),
                finish_request(),
                Some(CoordinationCredential::new(worker(), &token)),
                T0,
            )
            .await
            .map(|_| ()),
        store
            .create_task(
                "child".into(),
                child("child", &task.id),
                Some(CoordinationCredential::new(worker(), &token)),
                T0,
            )
            .await
            .map(|_| ()),
    ] {
        assert!(matches!(outcome, Err(StoreError::NotTaskOwner)));
    }
    // The Admin may still act on the unowned Task.
    store
        .cancel_task("admin".into(), task.id, cancel_request(), None, T0)
        .await
        .unwrap();
}

#[tokio::test]
async fn takeover_is_unconditional_and_emits_owner_changed() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let (_, other_token) = enrolled_other(&store).await;
    promote(&store, other()).await;
    let task = submit(&store, "take", definition("take")).await;
    let (record, event, _) = store
        .take_ownership(
            "takeover".into(),
            task.id.clone(),
            Some(CoordinationCredential::new(other(), &other_token)),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(record.owner_worker_id, Some(other()));
    let event = event.into_iter().next().expect("one owner_changed event");
    assert_eq!(event.kind, "task.owner_changed");
    let payload: TaskOwnerChangedPayload = serde_json::from_value(event.payload).unwrap();
    assert_eq!(payload.task_id, task.id);
    assert_eq!(payload.previous_owner_worker_id, None);
    assert_eq!(payload.owner_worker_id, Some(other()));
    assert!(!payload.by_admin);

    // A second takeover records the previous owner.
    let (_record, event, _) = store
        .take_ownership(
            "takeover-2".into(),
            task.id.clone(),
            Some(CoordinationCredential::new(worker(), &token)),
            T0 + 1,
        )
        .await
        .unwrap();
    let payload: TaskOwnerChangedPayload =
        serde_json::from_value(event.into_iter().next().unwrap().payload).unwrap();
    assert_eq!(payload.previous_owner_worker_id, Some(other()));
    assert_eq!(payload.owner_worker_id, Some(worker()));
}

#[tokio::test]
async fn capabilities_add_remove_and_guard_live_tasks() {
    let store = HubStore::open_in_memory().unwrap();
    let add: myrlet_protocol::CreateCapabilityRequest = serde_json::from_value(
        serde_json::json!({ "name": "docker", "description": "runs containers" }),
    )
    .unwrap();
    let (created, event) = store.add_capability(add.clone(), T0).await.unwrap();
    assert_eq!(created.capability.name, "docker");
    assert_eq!(event.kind, "capability.changed");
    assert!(!event.payload["removed"].as_bool().unwrap());
    let duplicate = store.add_capability(add, T0).await;
    assert!(matches!(duplicate, Err(StoreError::CapabilityExists)));

    // A non-terminal Task requiring the name blocks removal.
    let demanding: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "needs docker",
        "prompt": "p",
        "routing": { "requiredCapabilities": ["docker"] },
    }))
    .unwrap();
    let task = submit(&store, "docker-task", demanding).await;
    let in_use = store.remove_capability("docker".into(), T0).await;
    assert!(matches!(in_use, Err(StoreError::CapabilityInUse)));
    assert_eq!(
        store.list_capabilities().await.unwrap().capabilities.len(),
        1
    );

    // Once the Task is terminal, removal succeeds and emits a removal event.
    store
        .cancel_task("c".into(), task.id, cancel_request(), None, T0)
        .await
        .unwrap();
    let (removed, event) = store.remove_capability("docker".into(), T0).await.unwrap();
    assert!(removed.removed);
    assert!(event.payload["removed"].as_bool().unwrap());
    assert!(store
        .list_capabilities()
        .await
        .unwrap()
        .capabilities
        .is_empty());
}
