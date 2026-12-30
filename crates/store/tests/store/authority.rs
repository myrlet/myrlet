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
            Coordinator::worker(worker(), &token),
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
            Coordinator::worker(worker(), &token),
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
            Coordinator::worker(other(), &other_token),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!replay, "a different caller performs its own takeover");
    assert_eq!(b_takeover.owner_worker_id, Some(other()));
    assert_eq!(events.len(), 1, "its own takeover emits its own event");
}

#[tokio::test]
async fn a_pending_owner_cannot_use_task_management_authority() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = pair_as(&store, WORKER).await;
    store
        .update_worker_attributes(
            worker(),
            protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    let task = submit(&store, "pending-owner", definition("pending-owner")).await;
    let caller = Coordinator::worker(worker(), &token);

    let denied = store
        .cancel_task(
            "pending-owner-cancel".into(),
            task.id.clone(),
            cancel_request(),
            caller.clone(),
            T0 + 1,
        )
        .await;
    assert!(
        matches!(denied, Err(StoreError::OwnerTierRequired)),
        "{denied:?}"
    );

    store.approve_worker(worker(), T0 + 2).await.unwrap();
    store
        .cancel_task(
            "approved-owner-cancel".into(),
            task.id,
            cancel_request(),
            caller,
            T0 + 3,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn pairing_rotation_and_revocation_fence_credentials() {
    let store = HubStore::open_in_memory().unwrap();
    let issued = store
        .create_enrollment_code(Some(60), None, false, T0)
        .await
        .unwrap();
    assert_eq!(issued.expires_at_ms, T0 + 60_000);
    let request = pair_request_for(issued.enrollment_code, WORKER);
    let (paired, event) = store
        .redeem_pairing_code(request.clone(), T0)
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
    let reuse = store.redeem_pairing_code(request, T0).await;
    assert!(matches!(reuse, Err(StoreError::Unauthorized)));
    let rotated = store
        .rotate_worker_credential(worker(), T0)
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
    let workers = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    assert!(workers[0].revoked && !workers[0].online);
}

#[tokio::test]
async fn worker_credentials_are_unique_and_authenticated_by_their_hashed_verifier() {
    let store = HubStore::open_in_memory().unwrap();
    let first = WorkerId::new("2222222222220010").unwrap();
    let second = WorkerId::new("2222222222220011").unwrap();
    store
        .pair_with_credential(first.clone(), "shared-token".into(), T0)
        .await
        .unwrap();

    let authenticated = store
        .authenticate_worker("shared-token".into())
        .await
        .unwrap();
    assert_eq!(authenticated.worker_id, first);

    // A bearer token is hashed before lookup; the stored verifier is not itself a credential.
    let stored_verifier = protocol::sha256_hex(b"shared-token");
    assert!(matches!(
        store.authenticate_worker(stored_verifier).await,
        Err(StoreError::Unauthorized)
    ));
    assert!(matches!(
        store.authenticate_worker("unknown-token".into()).await,
        Err(StoreError::Unauthorized)
    ));
    assert!(matches!(
        store.authenticate_worker(String::new()).await,
        Err(StoreError::Unauthorized)
    ));

    let duplicate = store
        .pair_with_credential(second, "shared-token".into(), T0 + 1)
        .await;
    assert!(
        duplicate.is_err(),
        "the unique verifier index must reject two Workers sharing one credential"
    );
}

#[tokio::test]
async fn pairing_codes_are_redeemed_by_exact_key_and_consumed_once() {
    let store = HubStore::open_in_memory().unwrap();
    let first_worker = WorkerId::new("2222222222220020").unwrap();
    let second_worker = WorkerId::new("2222222222220021").unwrap();
    let first = store
        .create_enrollment_code(Some(600), Some(first_worker.clone()), false, T0)
        .await
        .unwrap();
    let second = store
        .create_enrollment_code(Some(600), Some(second_worker.clone()), false, T0)
        .await
        .unwrap();

    let wrong = store
        .redeem_pairing_code(
            pair_request_for("not-a-real-code".into(), first_worker.as_str()),
            T0,
        )
        .await;
    assert!(matches!(wrong, Err(StoreError::Unauthorized)));

    let first_request = pair_request_for(first.enrollment_code, first_worker.as_str());
    let (paired, _) = store
        .redeem_pairing_code(first_request.clone(), T0)
        .await
        .unwrap();
    assert_eq!(paired.worker_id, first_worker);
    assert!(matches!(
        store.redeem_pairing_code(first_request, T0).await,
        Err(StoreError::Unauthorized)
    ));

    // The other code remains addressable by its own primary key after the first is consumed.
    let (other, _) = store
        .redeem_pairing_code(
            pair_request_for(second.enrollment_code, second_worker.as_str()),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(other.worker_id, second_worker);

    let expired = store
        .create_enrollment_code(Some(1), None, false, T0 + 10_000)
        .await
        .unwrap();
    let denied = store
        .redeem_pairing_code(
            pair_request_for(expired.enrollment_code, "3333333333330000"),
            T0 + 11_000,
        )
        .await;
    assert!(
        matches!(denied, Err(StoreError::Unauthorized)),
        "an expired code must not redeem: {denied:?}"
    );
}

#[tokio::test]
async fn concurrent_pairing_code_redemptions_have_one_winner() {
    let store = HubStore::open_in_memory().unwrap();
    let issued = store
        .create_enrollment_code(Some(600), None, false, T0)
        .await
        .unwrap();
    let request = pair_request_for(issued.enrollment_code, WORKER);

    let (first, second) = tokio::join!(
        store.redeem_pairing_code(request.clone(), T0),
        store.redeem_pairing_code(request, T0),
    );
    assert_eq!(
        usize::from(first.is_ok()) + usize::from(second.is_ok()),
        1,
        "a one-time pairing code must admit exactly one concurrent redemption"
    );
    let credentials = match (first, second) {
        (Ok((credentials, _)), Err(StoreError::Unauthorized))
        | (Err(StoreError::Unauthorized), Ok((credentials, _))) => credentials,
        other => panic!("expected one winner and one Unauthorized rejection, got {other:?}"),
    };
    assert_eq!(credentials.worker_id, worker());
    assert_eq!(
        store
            .authenticate_worker(credentials.credential)
            .await
            .unwrap()
            .worker_id,
        worker()
    );
    let workers = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(
        workers.len(),
        1,
        "only the winning redemption enrolls a Worker"
    );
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
        .worker_result(worker(), TaskId::new("DDDD000000000001").unwrap())
        .await;
    assert!(matches!(unknown, Err(StoreError::Unauthorized)));
    let foreign = store
        .worker_result(WorkerId::new("ZZZZZZZZZZZZ0000").unwrap(), record.id)
        .await;
    assert!(matches!(foreign, Err(StoreError::Unauthorized)));
}

#[tokio::test]
async fn a_worker_submission_records_owner_and_creator_provenance() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    store
        .update_worker_attributes(
            worker(),
            protocol::WorkerUpdateRequest {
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
        Coordinator::worker(worker(), &token),
    )
    .await;
    assert_eq!(owned.owner_worker_id, Some(worker()));
    let admin_task = submit(&store, "admin", definition("admin")).await;
    assert!(admin_task.owner_worker_id.is_none());
}

#[tokio::test]
async fn task_owner_assignment_is_ownership_metadata_not_authorization() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    let (_, other_token) = enrolled_other(&store).await;
    promote(&store, worker()).await;
    promote(&store, other()).await;
    let root = submit_as(
        &store,
        "root",
        definition("root"),
        Coordinator::worker(worker(), &token),
    )
    .await;
    let child_record = submit_as(
        &store,
        "child",
        child("child", &root.id),
        Coordinator::worker(other(), &other_token),
    )
    .await;
    // Provenance records the creator independently of the mutable owner assignment.
    let stored = store.get_task(child_record.id.clone()).await.unwrap();
    assert_eq!(stored.created_by_worker_id, Some(other()));
    assert_eq!(stored.owner_worker_id, Some(other()));

    // Owner-tier authority is global Task authority: the other owner-tier Worker can
    // edit and cancel a Task owned by a different Worker; owner assignment grants nothing
    // extra and removes nothing.
    store
        .update_task(
            "edit".into(),
            child_record.id.clone(),
            update_request(Vec::new()),
            Coordinator::worker(worker(), &token),
            T0,
        )
        .await
        .unwrap();
    store
        .cancel_task(
            "cancel".into(),
            child_record.id.clone(),
            cancel_request(),
            Coordinator::worker(worker(), &token),
            T0,
        )
        .await
        .unwrap();

    // Changing the Task owner never grants access: a demoted Worker keeps the stored owner
    // field but has no Task management authority, and a Worker-tier credential is refused.
    let owned = submit_as(
        &store,
        "owned",
        definition("owned"),
        Coordinator::worker(other(), &other_token),
    )
    .await;
    store
        .take_ownership(
            "take".into(),
            owned.id.clone(),
            Coordinator::worker(worker(), &token),
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .update_worker_attributes(
            worker(),
            protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Worker),
                ..Default::default()
            },
            T0 + 2,
        )
        .await
        .unwrap();
    let demoted = store
        .cancel_task(
            "demoted".into(),
            owned.id.clone(),
            cancel_request(),
            Coordinator::worker(worker(), &token),
            T0 + 3,
        )
        .await;
    assert!(
        matches!(demoted, Err(StoreError::OwnerTierRequired)),
        "{demoted:?}"
    );
}
#[tokio::test]
async fn task_tree_ancestry_does_not_inherit_authorization() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    store
        .update_worker_attributes(
            worker(),
            protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    // Create an Admin-submitted parent and a child under it; owner-tier Task management
    // authority is global and does not depend on owning the parent or any ancestor.
    let parent = submit(&store, "unowned", definition("unowned")).await;
    let child_task = submit(&store, "child", child("child", &parent.id)).await;
    store
        .update_task(
            "u".into(),
            child_task.id.clone(),
            update_request(Vec::new()),
            Coordinator::worker(worker(), &token),
            T0,
        )
        .await
        .unwrap();
    // A Worker-tier credential is refused with OwnerTierRequired, whatever it owns.
    let (_, worker_token) = enrolled_other(&store).await;
    let denied = store
        .cancel_task(
            "c".into(),
            child_task.id,
            cancel_request(),
            Coordinator::worker(other(), &worker_token),
            T0,
        )
        .await;
    assert!(
        matches!(denied, Err(StoreError::OwnerTierRequired)),
        "{denied:?}"
    );
    // The Admin may still act on any Task.
    store
        .cancel_task(
            "admin".into(),
            parent.id,
            cancel_request(),
            store::access::Coordinator::admin(),
            T0,
        )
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
            Coordinator::worker(other(), &other_token),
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
            Coordinator::worker(worker(), &token),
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
    let add: protocol::CreateCapabilityRequest = serde_json::from_value(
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
        .cancel_task(
            "c".into(),
            task.id,
            cancel_request(),
            store::access::Coordinator::admin(),
            T0,
        )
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

#[tokio::test]
async fn task_owner_transfer_is_metadata_only() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    let (_, other_token) = enrolled_other(&store).await;
    promote(&store, worker()).await;
    promote(&store, other()).await;
    let task = submit_as(
        &store,
        "meta",
        definition("meta"),
        Coordinator::worker(worker(), &token),
    )
    .await;
    let before = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(before.owner_worker_id, Some(worker()));
    assert_eq!(before.created_by_worker_id, Some(worker()));
    let (receipt, _, _) = store
        .take_ownership(
            "transfer".into(),
            task.id.clone(),
            Coordinator::worker(other(), &other_token),
            T0 + 1,
        )
        .await
        .unwrap();
    assert_eq!(receipt.owner_worker_id, Some(other()));
    let after = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(after.owner_worker_id, Some(other()));
    assert_eq!(
        after.created_by_worker_id,
        Some(worker()),
        "creator provenance is immutable across ownership transfer"
    );
}
