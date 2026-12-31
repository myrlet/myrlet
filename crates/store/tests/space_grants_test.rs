//! Space-scoped Worker grants, claim admission, and revocation safety.

use std::collections::HashSet;
use std::sync::Arc;

use protocol::{
    Dependency, LifecycleEvent, PendingTaskUpdate, PutSpaceGrantRequest, SpaceAccessLevel, SpaceId,
    TaskBundleImportRequest, TaskId, TaskListQuery, TaskReadResponse, TaskStatus, WorkerId,
};
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::rounds::report;
use common::space::{create_named, create_space};
use common::task::{child, claim, definition, submit};
use common::worker::{connect, enrolled, pair_as, OTHER};
use common::T0;

fn grant(level: SpaceAccessLevel) -> PutSpaceGrantRequest {
    PutSpaceGrantRequest { level }
}

#[tokio::test]
async fn recreating_a_space_does_not_restore_its_grants() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _) = enrolled(&store).await;
    for id in ["ops", "dev"] {
        create_space(&store, id).await;
        store
            .put_space_grant(
                SpaceId::new(id),
                worker.clone(),
                grant(SpaceAccessLevel::Read),
                T0,
            )
            .await
            .unwrap();
    }

    let ops = SpaceId::new("ops");
    let (removed, event) = store.remove_space(ops.clone(), T0 + 1).await.unwrap();
    assert!(removed.removed);
    assert_eq!(event.kind, "space.changed");
    assert_eq!(event.payload["id"], "ops");
    assert_eq!(event.payload["removed"], true);
    create_space(&store, "ops").await;

    assert!(store
        .list_space_grants(ops)
        .await
        .unwrap()
        .grants
        .is_empty());
    assert!(store
        .worker_space_access(worker, SpaceId::new("dev"), SpaceAccessLevel::Read)
        .await
        .unwrap());
}

#[tokio::test]
async fn explicit_grants_are_worker_scoped_ordered_and_isolate_reads() {
    let store = HubStore::open_in_memory().unwrap();
    let worker_a = WorkerId::new("0000000000000001").unwrap();
    let worker_b = WorkerId::new("0000000000000002").unwrap();
    let worker_c = WorkerId::new("0000000000000003").unwrap();
    let worker_d = WorkerId::new("0000000000000004").unwrap();
    for worker in [&worker_a, &worker_b, &worker_c, &worker_d] {
        let (paired, _credential) = pair_as(&store, worker.as_str()).await;
        assert_eq!(&paired, worker);
        connect(&store, &paired, &[]).await;
    }
    create_space(&store, "ops").await;
    let general = SpaceId::new("general");
    let ops = SpaceId::new("ops");

    // Explicit grants are keyed by (space, worker) and listed in Worker-ID order.
    for (worker, level) in [
        (&worker_c, SpaceAccessLevel::Read),
        (&worker_a, SpaceAccessLevel::Collaborate),
        (&worker_b, SpaceAccessLevel::Read),
    ] {
        store
            .put_space_grant(ops.clone(), worker.clone(), grant(level), T0)
            .await
            .unwrap();
    }
    let listed = store.list_space_grants(ops.clone()).await.unwrap();
    assert_eq!(listed.space_id, ops);
    let ordered: Vec<(&str, SpaceAccessLevel)> = listed
        .grants
        .iter()
        .map(|grant| (grant.worker_id.as_str(), grant.level))
        .collect();
    assert_eq!(
        ordered,
        vec![
            (worker_a.as_str(), SpaceAccessLevel::Collaborate),
            (worker_b.as_str(), SpaceAccessLevel::Read),
            (worker_c.as_str(), SpaceAccessLevel::Read),
        ]
    );
    assert!(store
        .list_space_grants(general.clone())
        .await
        .unwrap()
        .grants
        .is_empty());

    // One Worker's grant never opens the Space or its Tasks to another Worker.
    let mut task = definition("restricted");
    task.space_id = ops.clone();
    let task_id = submit(&store, "restricted", task).await;
    for reader in [&worker_a, &worker_b, &worker_c] {
        assert!(store
            .worker_task_read(reader.clone(), task_id.clone())
            .await
            .unwrap()
            .is_some());
    }
    assert!(store
        .worker_task_read(worker_d.clone(), task_id.clone())
        .await
        .unwrap()
        .is_none());
    let spaces = |listed: protocol::SpaceListResponse| -> Vec<SpaceId> {
        listed.spaces.into_iter().map(|space| space.id).collect()
    };
    assert_eq!(
        spaces(
            store
                .list_spaces_for_worker(worker_a.clone())
                .await
                .unwrap()
        ),
        vec![general.clone(), ops.clone()]
    );
    assert_eq!(
        spaces(
            store
                .list_spaces_for_worker(worker_d.clone())
                .await
                .unwrap()
        ),
        vec![general.clone()]
    );
    assert!(store
        .worker_get_space(worker_d.clone(), ops.clone())
        .await
        .unwrap()
        .is_none());

    // Revoking Worker A leaves B and C untouched and keeps D outside.
    store
        .delete_space_grant(ops.clone(), worker_a.clone(), T0 + 1)
        .await
        .unwrap();
    assert!(store
        .worker_task_read(worker_a.clone(), task_id.clone())
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        spaces(
            store
                .list_spaces_for_worker(worker_a.clone())
                .await
                .unwrap()
        ),
        vec![general.clone()]
    );
    for reader in [&worker_b, &worker_c] {
        assert!(store
            .worker_task_read(reader.clone(), task_id.clone())
            .await
            .unwrap()
            .is_some());
    }
    assert!(store
        .worker_task_read(worker_d.clone(), task_id)
        .await
        .unwrap()
        .is_none());

    // The wakeup/eligibility grant boundary matches claim admission.
    let mut readers: Vec<WorkerId> = store
        .workers_with_space_access(ops.clone(), SpaceAccessLevel::Read)
        .await
        .unwrap()
        .into_iter()
        .collect();
    readers.sort();
    assert_eq!(readers, vec![worker_b.clone(), worker_c.clone()]);
    assert!(store
        .workers_with_space_access(ops.clone(), SpaceAccessLevel::Collaborate)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        store
            .workers_with_space_access(general, SpaceAccessLevel::Collaborate)
            .await
            .unwrap()
            .len(),
        4
    );
    store
        .put_space_grant(
            ops.clone(),
            worker_b.clone(),
            grant(SpaceAccessLevel::Collaborate),
            T0 + 2,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .workers_with_space_access(ops, SpaceAccessLevel::Collaborate)
            .await
            .unwrap(),
        HashSet::from([worker_b])
    );
}

#[tokio::test]
async fn grants_are_ordered_admin_managed_and_general_is_implicit() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let pending = pair_as(&store, OTHER).await.0;
    create_named(&store, "ops", "Operations").await;
    let general = SpaceId::new("general");
    let ops = SpaceId::new("ops");

    // Approved Workers implicitly collaborate on general; a pending Worker does not.
    for level in [
        SpaceAccessLevel::Read,
        SpaceAccessLevel::Collaborate,
        SpaceAccessLevel::Collaborate,
    ] {
        assert!(store
            .worker_space_access(worker.clone(), general.clone(), level)
            .await
            .unwrap());
        assert!(!store
            .worker_space_access(pending.clone(), general.clone(), level)
            .await
            .unwrap());
    }
    let approved_spaces = store.list_spaces_for_worker(worker.clone()).await.unwrap();
    assert_eq!(
        approved_spaces
            .spaces
            .iter()
            .map(|space| space.id.clone())
            .collect::<Vec<_>>(),
        vec![general.clone()]
    );
    assert!(store
        .list_spaces_for_worker(pending.clone())
        .await
        .unwrap()
        .spaces
        .is_empty());

    // Another Space is restricted until an explicit grant.
    for level in [
        SpaceAccessLevel::Read,
        SpaceAccessLevel::Collaborate,
        SpaceAccessLevel::Collaborate,
    ] {
        assert!(!store
            .worker_space_access(worker.clone(), ops.clone(), level)
            .await
            .unwrap());
    }
    assert!(store
        .worker_get_space(worker.clone(), ops.clone())
        .await
        .unwrap()
        .is_none());

    let (read, event) = store
        .put_space_grant(
            ops.clone(),
            worker.clone(),
            grant(SpaceAccessLevel::Read),
            T0 + 1,
        )
        .await
        .unwrap();
    assert_eq!(read.level, SpaceAccessLevel::Read);
    assert_eq!(event.unwrap().kind, "space.changed");
    assert!(store
        .worker_space_access(worker.clone(), ops.clone(), SpaceAccessLevel::Read)
        .await
        .unwrap());
    assert!(!store
        .worker_space_access(worker.clone(), ops.clone(), SpaceAccessLevel::Collaborate)
        .await
        .unwrap());
    assert!(!store
        .worker_space_access(worker.clone(), ops.clone(), SpaceAccessLevel::Collaborate)
        .await
        .unwrap());
    assert!(store
        .worker_get_space(worker.clone(), ops.clone())
        .await
        .unwrap()
        .is_some());

    // Repeating the same grant is an idempotent read with no event.
    let (same, event) = store
        .put_space_grant(
            ops.clone(),
            worker.clone(),
            grant(SpaceAccessLevel::Read),
            T0 + 2,
        )
        .await
        .unwrap();
    assert_eq!(same, read);
    assert!(event.is_none());

    // The ordered levels include everything below them.
    store
        .put_space_grant(
            ops.clone(),
            worker.clone(),
            grant(SpaceAccessLevel::Collaborate),
            T0 + 3,
        )
        .await
        .unwrap();
    assert!(store
        .worker_space_access(worker.clone(), ops.clone(), SpaceAccessLevel::Read)
        .await
        .unwrap());
    assert!(store
        .worker_space_access(worker.clone(), ops.clone(), SpaceAccessLevel::Collaborate)
        .await
        .unwrap());
    for level in [SpaceAccessLevel::Read, SpaceAccessLevel::Collaborate] {
        assert!(store
            .worker_space_access(worker.clone(), ops.clone(), level)
            .await
            .unwrap());
    }
    let listed = store.list_space_grants(ops.clone()).await.unwrap();
    assert_eq!(listed.space_id, ops);
    assert_eq!(listed.grants.len(), 1);
    assert_eq!(listed.grants[0].worker_id, worker);
    assert_eq!(listed.grants[0].level, SpaceAccessLevel::Collaborate);
    assert_eq!(listed.grants[0].created_at_ms, T0 + 1);
    assert_eq!(listed.grants[0].updated_at_ms, T0 + 3);

    // General cannot be overridden or revoked; unknown identities are not found.
    for error in [
        store
            .put_space_grant(
                general.clone(),
                worker.clone(),
                grant(SpaceAccessLevel::Read),
                T0 + 5,
            )
            .await
            .unwrap_err(),
        store
            .delete_space_grant(general.clone(), worker.clone(), T0 + 5)
            .await
            .unwrap_err(),
    ] {
        assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");
    }
    assert!(matches!(
        store
            .put_space_grant(
                SpaceId::new("missing"),
                worker.clone(),
                grant(SpaceAccessLevel::Read),
                T0,
            )
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
    assert!(matches!(
        store
            .put_space_grant(
                ops.clone(),
                WorkerId::new("ZZZZZZZZZZZZZZZZ").unwrap(),
                grant(SpaceAccessLevel::Read),
                T0,
            )
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
    let (revoked, event) = store
        .delete_space_grant(ops.clone(), worker.clone(), T0 + 6)
        .await
        .unwrap();
    assert!(revoked.removed);
    assert_eq!(event.kind, "space.changed");
    assert!(!store
        .worker_space_access(worker.clone(), ops.clone(), SpaceAccessLevel::Read)
        .await
        .unwrap());
    assert!(matches!(
        store
            .delete_space_grant(ops, worker, T0 + 7)
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
}

#[tokio::test]
async fn shared_space_capabilities_cannot_bypass_claim_admission() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let (other_worker, _) = pair_as(&store, OTHER).await;
    connect(&store, &other_worker, &[]).await;
    create_named(&store, "ops", "Operations").await;
    let ops = SpaceId::new("ops");

    let mut task = definition("restricted");
    task.space_id = ops.clone();
    let task_id = submit(&store, "restricted", task).await;
    // Both Workers have compatible inventory and capabilities; neither can see the Task,
    // so a claim is concealed as missing rather than revealing the Task's Space.
    for claimant in [worker.clone(), other_worker.clone()] {
        let error = store
            .claim_task(claimant, claim(&task_id), T0)
            .await
            .unwrap_err();
        assert!(matches!(error, StoreError::NotFound), "{error:?}");
    }
    let missing = TaskId::new("0000000000000000").unwrap();
    let error = store
        .claim_task(worker.clone(), claim(&missing), T0)
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::NotFound), "{error:?}");
    assert_eq!(
        store.get_task(task_id.clone()).await.unwrap().status,
        TaskStatus::Queued
    );

    // A read grant still does not admit a claim; collaborate does.
    store
        .put_space_grant(
            ops.clone(),
            worker.clone(),
            grant(SpaceAccessLevel::Read),
            T0,
        )
        .await
        .unwrap();
    let error = store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::SpaceAccessDenied), "{error:?}");
    store
        .put_space_grant(
            ops.clone(),
            worker.clone(),
            grant(SpaceAccessLevel::Collaborate),
            T0,
        )
        .await
        .unwrap();
    let claimed = store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap()
        .0;
    assert_eq!(claimed.task_id, task_id);

    // Revoking the grant does not strand the committed claim: replay and lifecycle still work.
    store
        .delete_space_grant(ops.clone(), worker.clone(), T0 + 1)
        .await
        .unwrap();
    let replay = store
        .claim_task(worker.clone(), claim(&task_id), T0 + 2)
        .await
        .expect("a committed claim replay stays recoverable")
        .0;
    assert_eq!(replay.task_id, task_id);

    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            report(
                1,
                T0 + 3,
                LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
            ),
            T0 + 3,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            report(
                2,
                T0 + 4,
                LifecycleEvent::Settle {
                    round_number: 1,
                    reason: protocol::RoundEndReason::Closed,
                },
            ),
            T0 + 4,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            report(3, T0 + 5, LifecycleEvent::Finish),
            T0 + 5,
        )
        .await
        .unwrap();
    let finished = store.get_task(task_id.clone()).await.unwrap();
    assert_eq!(finished.status, TaskStatus::Finished);
    assert!(store
        .worker_task_read(worker.clone(), task_id.clone())
        .await
        .unwrap()
        .is_some());

    // A later queued Task in the restricted Space rejects the revoked Worker again even
    // though its capabilities still match.
    let next = submit(&store, "next", {
        let mut def = definition("next");
        def.space_id = ops.clone();
        def
    })
    .await;
    let error = store
        .claim_task(worker, claim(&next), T0 + 6)
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::NotFound), "{error:?}");
    assert_eq!(
        store.get_task(next).await.unwrap().status,
        TaskStatus::Queued
    );
}

#[tokio::test]
async fn cross_space_dependencies_and_edges_are_rejected_or_concealed() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, credential) = enrolled(&store).await;
    create_named(&store, "ops", "Operations").await;
    let ops = SpaceId::new("ops");
    let root = submit(&store, "root", definition("Root")).await;
    let general_child = submit(&store, "general", child("General", &root)).await;
    let mut ops_def = child("Ops", &root);
    ops_def.space_id = ops.clone();
    let ops_child = submit(&store, "ops-child", ops_def).await;

    // A new sibling dependency cannot cross Spaces.
    let mut cross = child("Cross", &root);
    cross.dependencies = vec![Dependency::finished(ops_child.clone())];
    let error = store
        .create_task(
            "cross".into(),
            cross,
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");

    // Editing an existing dependency onto another Space is refused as well.
    let edit: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
        "dependencies": [{ "taskId": ops_child.as_str(), "condition": "idle" }]
    }))
    .unwrap();
    let error = store
        .update_task(
            "edit".into(),
            general_child.clone(),
            edit,
            store::access::Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");

    // Bundle import rejects an in-bundle cross-Space dependency.
    let bundle: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [
            { "clientRef": "a", "title": "A", "prompt": "p", "spaceId": "general" },
            {
                "clientRef": "b",
                "title": "B",
                "prompt": "p",
                "spaceId": "ops",
                "dependencies": [{ "taskId": "a" }]
            }
        ]
    }))
    .unwrap();
    let error = store
        .import_bundle(
            "bundle".into(),
            bundle,
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");

    // The general graph stays readable, but the ops child stays hidden and is not exposed
    // through its parent/child relationship.
    let read = store
        .worker_task_read(worker.clone(), root.clone())
        .await
        .unwrap()
        .unwrap();
    let protocol::TaskReadResponse::Full { related, .. } = read;
    assert!(related.iter().any(|task| task.id == general_child));
    assert!(!related.iter().any(|task| task.id == ops_child));
    assert!(store
        .worker_task_read(worker.clone(), ops_child.clone())
        .await
        .unwrap()
        .is_none());
    let ops_task = store.get_task(ops_child.clone()).await.unwrap();
    assert_eq!(ops_task.task.space_id, ops);

    // Live control follows the Task's own Space: general collaborates, restricted denies
    // unless the Worker holds collaborate there.
    let control_worker = store::access::Coordinator::worker(worker.clone(), &credential);
    store
        .control_target(root.clone(), control_worker.clone())
        .await
        .expect("general collaborate");
    let hidden = store
        .control_target(ops_child.clone(), control_worker.clone())
        .await
        .unwrap_err();
    assert!(matches!(hidden, StoreError::NotFound), "{hidden:?}");

    // A read grant makes the Task visible but is still insufficient for live control;
    // collaborate admits it.
    store
        .put_space_grant(
            ops.clone(),
            worker.clone(),
            grant(SpaceAccessLevel::Read),
            T0,
        )
        .await
        .unwrap();
    let denied = store
        .control_target(ops_child.clone(), control_worker.clone())
        .await
        .unwrap_err();
    assert!(matches!(denied, StoreError::NotTaskOwner), "{denied:?}");
    store
        .put_space_grant(ops, worker, grant(SpaceAccessLevel::Collaborate), T0)
        .await
        .unwrap();
    store
        .control_target(ops_child, control_worker.clone())
        .await
        .expect("collaborate on the Task's Space");
}

#[tokio::test]
async fn collaborate_requires_worker_approval_for_live_control() {
    let store = HubStore::open_in_memory().unwrap();
    create_space(&store, "ops").await;
    let mut task = definition("Operations");
    task.space_id = SpaceId::new("ops");
    let (worker, credential) = pair_as(&store, OTHER).await;
    store
        .put_space_grant(
            task.space_id.clone(),
            worker.clone(),
            grant(SpaceAccessLevel::Collaborate),
            T0,
        )
        .await
        .unwrap();
    let id = submit(&store, "ops-task", task).await;
    let caller = store::access::Coordinator::worker(worker.clone(), &credential);
    assert!(matches!(
        store
            .control_target(id.clone(), caller.clone())
            .await
            .unwrap_err(),
        StoreError::NotTaskOwner
    ));

    connect(&store, &worker, &[]).await;
    store.control_target(id, caller).await.unwrap();
}

#[tokio::test]
async fn a_revoked_worker_cannot_be_granted_a_space() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    create_named(&store, "ops", "Operations").await;
    store.revoke_worker(worker.clone(), T0 + 1).await.unwrap();
    let error = store
        .put_space_grant(
            SpaceId::new("ops"),
            worker,
            grant(SpaceAccessLevel::Read),
            T0 + 2,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::NotFound), "{error:?}");
}

#[tokio::test]
async fn re_pairing_a_revoked_worker_clears_explicit_space_grants() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    create_named(&store, "ops", "Operations").await;
    let ops = SpaceId::new("ops");
    store
        .put_space_grant(
            ops.clone(),
            worker.clone(),
            grant(SpaceAccessLevel::Collaborate),
            T0,
        )
        .await
        .unwrap();
    store.revoke_worker(worker.clone(), T0 + 1).await.unwrap();
    assert!(!store
        .worker_space_access(worker.clone(), ops.clone(), SpaceAccessLevel::Read)
        .await
        .unwrap());
    assert!(store
        .list_spaces_for_worker(worker.clone())
        .await
        .unwrap()
        .spaces
        .is_empty());

    // Re-pair the revoked identity: the fresh trust decision clears explicit grants.
    let (repaired, _credential) = pair_as(&store, common::worker::WORKER).await;
    assert_eq!(repaired, worker);
    assert!(store
        .list_space_grants(ops.clone())
        .await
        .unwrap()
        .grants
        .is_empty());
    assert!(!store
        .worker_space_access(worker, ops, SpaceAccessLevel::Read)
        .await
        .unwrap());
}

#[tokio::test]
async fn space_read_predicate_agrees_across_list_spaces_list_tasks_and_related_reads() {
    let store = HubStore::open_in_memory().unwrap();
    create_named(&store, "ops", "Operations").await;
    let ops = SpaceId::new("ops");
    let root = submit(&store, "root", definition("Root")).await;
    let mut ops_def = child("Ops child", &root);
    ops_def.space_id = ops.clone();
    let ops_child = submit(&store, "ops-child", ops_def).await;

    let (worker, _credential) = pair_as(&store, OTHER).await;
    // A pending Worker may receive an explicit grant, but receives no implicit general access.
    store
        .put_space_grant(
            ops.clone(),
            worker.clone(),
            grant(SpaceAccessLevel::Read),
            T0,
        )
        .await
        .unwrap();
    let listed = store
        .list_tasks_for_worker(worker.clone(), protocol::TaskListQuery::default())
        .await
        .unwrap();
    assert_eq!(listed.total_tasks, 1);
    assert_eq!(listed.tasks[0].id, ops_child);
    assert_eq!(
        store
            .list_spaces_for_worker(worker.clone())
            .await
            .unwrap()
            .spaces
            .iter()
            .map(|space| space.id.clone())
            .collect::<Vec<_>>(),
        vec![ops.clone()]
    );
    let read = store
        .worker_task_read(worker.clone(), ops_child.clone())
        .await
        .unwrap()
        .expect("explicit grant opens the restricted Task");
    let protocol::TaskReadResponse::Full { related, .. } = read;
    assert!(
        related.is_empty(),
        "a pending Worker has no implicit general related visibility: {related:?}"
    );
    assert!(store
        .worker_task_read(worker.clone(), root.clone())
        .await
        .unwrap()
        .is_none());

    // Approval adds the implicit general grant while keeping the explicit restricted one.
    store.approve_worker(worker.clone(), T0 + 1).await.unwrap();
    let listed = store
        .list_tasks_for_worker(worker.clone(), protocol::TaskListQuery::default())
        .await
        .unwrap();
    assert_eq!(listed.total_tasks, 2);
    assert_eq!(
        store
            .list_spaces_for_worker(worker.clone())
            .await
            .unwrap()
            .spaces
            .iter()
            .map(|space| space.id.clone())
            .collect::<Vec<_>>(),
        vec![SpaceId::new("general"), ops.clone()]
    );
    let read = store
        .worker_task_read(worker.clone(), root.clone())
        .await
        .unwrap()
        .expect("approved Worker reads general");
    let protocol::TaskReadResponse::Full { related, .. } = read;
    assert!(
        related.iter().any(|task| task.id == ops_child),
        "explicitly granted related Space stays visible: {related:?}"
    );

    // Revocation hides both the implicit and stored explicit grants everywhere.
    store.revoke_worker(worker.clone(), T0 + 2).await.unwrap();
    assert_eq!(
        store
            .list_space_grants(ops.clone())
            .await
            .unwrap()
            .grants
            .len(),
        1,
        "revocation retains the grant row until re-pairing"
    );
    assert!(store
        .list_spaces_for_worker(worker.clone())
        .await
        .unwrap()
        .spaces
        .is_empty());
    assert_eq!(
        store
            .list_tasks_for_worker(worker.clone(), protocol::TaskListQuery::default())
            .await
            .unwrap()
            .total_tasks,
        0
    );
    assert!(store
        .worker_task_read(worker.clone(), ops_child)
        .await
        .unwrap()
        .is_none());

    // An unknown Worker matches the same closed boundary without touching task rows.
    let missing = WorkerId::new("9999999999990000").unwrap();
    assert!(store
        .list_spaces_for_worker(missing.clone())
        .await
        .unwrap()
        .spaces
        .is_empty());
    assert_eq!(
        store
            .list_tasks_for_worker(missing, protocol::TaskListQuery::default())
            .await
            .unwrap()
            .total_tasks,
        0
    );
}

/// A read that linearizes before revocation may return the granted Task; a read that
/// linearizes after it must conceal that Task consistently across all Worker-scoped read
/// surfaces. No scheduling order may produce a partial or stale post-revocation view.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoking_a_grant_during_active_reads_keeps_one_visibility_boundary() {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let (worker, _credential) = pair_as(&store, OTHER).await;
    create_space(&store, "ops").await;
    let ops = SpaceId::new("ops");
    store
        .put_space_grant(
            ops.clone(),
            worker.clone(),
            grant(SpaceAccessLevel::Read),
            T0,
        )
        .await
        .unwrap();
    let mut restricted = definition("restricted");
    restricted.space_id = ops.clone();
    let task_id = submit(&store, "restricted-read", restricted).await;
    let online: HashSet<WorkerId> = [worker.clone()].into_iter().collect();

    assert!(store
        .worker_task_read(worker.clone(), task_id.clone())
        .await
        .unwrap()
        .is_some());
    assert_eq!(
        store
            .list_tasks_for_worker(worker.clone(), TaskListQuery::default())
            .await
            .unwrap()
            .total_tasks,
        1
    );

    let barrier = Arc::new(tokio::sync::Barrier::new(4));

    let read_store = Arc::clone(&store);
    let read_barrier = Arc::clone(&barrier);
    let read_worker = worker.clone();
    let read_task = task_id.clone();
    let read_job = tokio::spawn(async move {
        read_barrier.wait().await;
        read_store.worker_task_read(read_worker, read_task).await
    });

    let tree_store = Arc::clone(&store);
    let tree_barrier = Arc::clone(&barrier);
    let tree_worker = worker.clone();
    let tree_task = task_id.clone();
    let tree_job = tokio::spawn(async move {
        tree_barrier.wait().await;
        tree_store.worker_task_tree(tree_worker, tree_task).await
    });

    let list_store = Arc::clone(&store);
    let list_barrier = Arc::clone(&barrier);
    let list_worker = worker.clone();
    let list_job = tokio::spawn(async move {
        list_barrier.wait().await;
        list_store
            .list_tasks_for_worker(list_worker, TaskListQuery::default())
            .await
    });

    let revoke_store = Arc::clone(&store);
    let revoke_ops = ops.clone();
    let revoke_worker = worker.clone();
    let revoke_job = tokio::spawn(async move {
        barrier.wait().await;
        revoke_store
            .delete_space_grant(revoke_ops, revoke_worker, T0 + 1)
            .await
    });

    match read_job.await.unwrap().unwrap() {
        None => {}
        Some(TaskReadResponse::Full { task, .. }) => assert_eq!(task.id, task_id),
    }
    if let Some(tree) = tree_job.await.unwrap().unwrap() {
        assert_eq!(tree.root_task_id, task_id);
    }
    let listed = list_job.await.unwrap().unwrap();
    assert!(listed.total_tasks <= 1);
    if listed.total_tasks == 1 {
        assert_eq!(listed.tasks[0].id, task_id);
    }
    let (removed, event) = revoke_job.await.unwrap().unwrap();
    assert!(removed.removed);
    assert_eq!(event.kind, "space.changed");
    assert_eq!(event.payload["id"], "ops");

    assert!(store
        .worker_task_read(worker.clone(), task_id.clone())
        .await
        .unwrap()
        .is_none());
    assert!(store
        .worker_task_tree(worker.clone(), task_id.clone())
        .await
        .unwrap()
        .is_none());
    assert!(store
        .worker_task_activity(worker.clone(), task_id.clone(), None, 50)
        .await
        .unwrap()
        .is_none());
    assert!(store
        .worker_task_rounds(worker.clone(), task_id.clone(), None, 50)
        .await
        .unwrap()
        .is_none());
    assert!(store
        .worker_task_eligibility(worker.clone(), task_id, online, T0 + 2)
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        store
            .list_tasks_for_worker(worker.clone(), TaskListQuery::default())
            .await
            .unwrap()
            .total_tasks,
        0
    );
    assert!(store
        .list_spaces_for_worker(worker.clone())
        .await
        .unwrap()
        .spaces
        .is_empty());
    assert!(store.worker_get_space(worker, ops).await.unwrap().is_none());
}

#[tokio::test]
async fn changing_space_is_rejected_while_dependency_edges_exist() {
    let store = HubStore::open_in_memory().unwrap();
    create_named(&store, "ops", "Operations").await;
    let root = submit(&store, "root", definition("Root")).await;
    let prereq = submit(&store, "prereq", child("Prereq", &root)).await;
    let mut dependent = child("Dependent", &root);
    dependent.dependencies = vec![Dependency::finished(prereq.clone())];
    let dependent = submit(&store, "dependent", dependent).await;

    let move_prereq: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "spaceId": "ops" })).unwrap();
    for task in [&prereq, &dependent] {
        let error = store
            .update_task(
                "move".into(),
                task.clone(),
                move_prereq.clone(),
                store::access::Coordinator::admin(),
                T0 + 1,
            )
            .await
            .unwrap_err();
        assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");
    }
    // Removing the edge first allows the Space change.
    let clear: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "dependencies": [] })).unwrap();
    store
        .update_task(
            "clear".into(),
            dependent.clone(),
            clear,
            store::access::Coordinator::admin(),
            T0 + 2,
        )
        .await
        .unwrap();
    store
        .update_task(
            "move".into(),
            dependent,
            move_prereq,
            store::access::Coordinator::admin(),
            T0 + 3,
        )
        .await
        .unwrap();
}
