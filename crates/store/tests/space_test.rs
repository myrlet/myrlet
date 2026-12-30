//! Space catalog and Task reference tests over an in-memory Hub.

use protocol::{
    CreateScheduleRequest, PendingTaskUpdate, PutRoleRequest, RoleName, SpaceId,
    TaskBundleImportRequest, UpdateScheduleRequest, UpdateSpaceRequest,
};
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::rounds::cancel_request;
use common::space::request as space_request;
use common::task::{claim, definition, submit};
use common::worker::enrolled;
use common::T0;

#[tokio::test]
async fn direct_store_calls_cannot_bypass_space_validation() {
    let store = HubStore::open_in_memory().unwrap();
    for id in [".", "..", "not valid"] {
        let error = store
            .create_space(space_request(id, "Name"), T0)
            .await
            .unwrap_err();
        assert!(matches!(error, StoreError::InvalidInput(_)), "{id}");
    }
    let empty = UpdateSpaceRequest::default();
    let error = store
        .update_space(SpaceId::new("general"), empty, T0)
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)));
}

#[tokio::test]
async fn space_names_are_validated_on_create_and_rename() {
    let store = HubStore::open_in_memory().unwrap();

    for name in ["", " \t ", &"x".repeat(129)] {
        let error = store
            .create_space(space_request("ops", name), T0)
            .await
            .unwrap_err();
        assert!(matches!(error, StoreError::InvalidInput(_)), "{name:?}");
    }
    assert_eq!(store.list_spaces().await.unwrap().spaces.len(), 1);

    let max_name = "n".repeat(128);
    let (created, created_event) = store
        .create_space(space_request("ops", &max_name), T0)
        .await
        .unwrap();
    assert_eq!(created.name, max_name);
    assert_eq!(created_event.kind, "space.changed");
    assert_eq!(created_event.payload["id"], "ops");
    assert_eq!(created_event.payload["removed"], false);

    for name in ["", "  ", &"y".repeat(129)] {
        let request: UpdateSpaceRequest =
            serde_json::from_value(serde_json::json!({ "name": name })).unwrap();
        let error = store
            .update_space(SpaceId::new("ops"), request, T0 + 1)
            .await
            .unwrap_err();
        assert!(matches!(error, StoreError::InvalidInput(_)), "{name:?}");
    }
    assert_eq!(
        store.get_space(SpaceId::new("ops")).await.unwrap().name,
        max_name
    );

    let rename: UpdateSpaceRequest =
        serde_json::from_value(serde_json::json!({ "name": "Operations" })).unwrap();
    let (renamed, rename_event) = store
        .update_space(SpaceId::new("ops"), rename, T0 + 2)
        .await
        .unwrap();
    assert_eq!(renamed.id, SpaceId::new("ops"));
    assert_eq!(renamed.name, "Operations");
    assert_eq!(renamed.created_at_ms, T0);
    assert_eq!(renamed.updated_at_ms, T0 + 2);
    assert_eq!(rename_event.kind, "space.changed");
    assert_eq!(rename_event.payload["id"], "ops");
    assert_eq!(rename_event.payload["removed"], false);
    assert_eq!(rename_event.created_at_ms, T0 + 2);

    store
        .create_space(space_request("alpha", "Alpha"), T0 + 3)
        .await
        .unwrap();
    let ids: Vec<SpaceId> = store
        .list_spaces()
        .await
        .unwrap()
        .spaces
        .into_iter()
        .map(|space| space.id)
        .collect();
    assert_eq!(
        ids,
        vec![
            SpaceId::new("alpha"),
            SpaceId::new("general"),
            SpaceId::new("ops")
        ]
    );

    let missing = SpaceId::new("missing");
    let rename: UpdateSpaceRequest =
        serde_json::from_value(serde_json::json!({ "name": "Nope" })).unwrap();
    assert!(matches!(
        store
            .update_space(missing.clone(), rename, T0 + 4)
            .await
            .unwrap_err(),
        StoreError::NotFound
    ));
    assert!(matches!(
        store.remove_space(missing, T0 + 5).await.unwrap_err(),
        StoreError::NotFound
    ));
}

#[tokio::test]
async fn space_deletion_rejects_draft_tasks_and_emits_removed_event() {
    let store = HubStore::open_in_memory().unwrap();
    let drafts = SpaceId::new("drafts");
    store
        .create_space(space_request("drafts", "Drafts"), T0)
        .await
        .unwrap();
    let mut task = definition("drafted");
    task.space_id = drafts.clone();
    let (record, _, _) = store
        .create_draft(
            "draft".into(),
            task,
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(record.id).await.unwrap().status,
        protocol::TaskStatus::Draft
    );
    let in_use = store.remove_space(drafts, T0 + 1).await.unwrap_err();
    assert!(matches!(in_use, StoreError::SpaceInUse), "{in_use:?}");

    let unused = SpaceId::new("unused");
    let (created, create_event) = store
        .create_space(space_request("unused", "Unused"), T0 + 2)
        .await
        .unwrap();
    assert_eq!(created.id, unused);
    assert_eq!(create_event.payload["removed"], false);

    let (deleted, delete_event) = store.remove_space(unused.clone(), T0 + 3).await.unwrap();
    assert_eq!(deleted.id, unused);
    assert!(deleted.removed);
    assert_eq!(delete_event.kind, "space.changed");
    assert_eq!(delete_event.payload["id"], "unused");
    assert_eq!(delete_event.payload["removed"], true);
    assert_eq!(delete_event.created_at_ms, T0 + 3);
    assert!(!store
        .list_spaces()
        .await
        .unwrap()
        .spaces
        .iter()
        .any(|space| space.id == unused));
}

#[tokio::test]
async fn space_catalog_crud_protects_general_and_referenced_entries() {
    let store = HubStore::open_in_memory().unwrap();
    let general = SpaceId::new("general");
    let ops = SpaceId::new("ops");

    let list = store.list_spaces().await.unwrap();
    assert_eq!(list.spaces.len(), 1);
    assert_eq!(list.spaces[0].id, general);

    let created = store
        .create_space(space_request("ops", "Operations"), T0)
        .await
        .unwrap()
        .0;
    assert_eq!(created.name, "Operations");
    assert_eq!(store.get_space(ops.clone()).await.unwrap(), created);

    let duplicate = store
        .create_space(space_request("ops", "Again"), T0)
        .await
        .unwrap_err();
    assert!(matches!(duplicate, StoreError::SpaceExists));

    let update: UpdateSpaceRequest =
        serde_json::from_value(serde_json::json!({ "name": "Build Ops" })).unwrap();
    let updated = store
        .update_space(ops.clone(), update, T0 + 1)
        .await
        .unwrap()
        .0;
    assert_eq!(updated.name, "Build Ops");
    assert_eq!(updated.created_at_ms, T0);

    // Creating a Task in `ops` makes it in use; deletion is refused.
    let mut task = definition("ops task");
    task.space_id = ops.clone();
    let task_id = submit(&store, "ops-task", task).await;
    let in_use = store.remove_space(ops.clone(), T0 + 2).await.unwrap_err();
    assert!(matches!(in_use, StoreError::SpaceInUse));

    // Finishing the Task does not release the reference: in-use means any Task.
    store
        .cancel_task(
            "cancel".into(),
            task_id,
            cancel_request(),
            store::access::Coordinator::admin(),
            T0 + 3,
        )
        .await
        .unwrap();
    let still_in_use = store.remove_space(ops, T0 + 4).await.unwrap_err();
    assert!(matches!(still_in_use, StoreError::SpaceInUse));

    let protected = store.remove_space(general, T0 + 5).await.unwrap_err();
    assert!(matches!(protected, StoreError::SpaceProtected));

    let unused = store
        .create_space(space_request("unused", "Unused"), T0)
        .await
        .unwrap();
    assert!(
        store
            .remove_space(unused.0.id, T0 + 6)
            .await
            .unwrap()
            .0
            .removed
    );
}

#[tokio::test]
async fn space_deletion_rejects_roles_and_schedule_definitions() {
    let store = HubStore::open_in_memory().unwrap();
    for (id, name) in [
        ("role-space", "Role Space"),
        ("schedule-space", "Schedule Space"),
        ("moved-space", "Moved Space"),
    ] {
        store
            .create_space(space_request(id, name), T0)
            .await
            .unwrap();
    }

    let role_request: PutRoleRequest =
        serde_json::from_value(serde_json::json!({"spaceId": "role-space"})).unwrap();
    store
        .put_role(RoleName::new("space-role").unwrap(), role_request, T0)
        .await
        .unwrap();
    let role_ref = store
        .remove_space(SpaceId::new("role-space"), T0 + 1)
        .await
        .unwrap_err();
    assert!(matches!(role_ref, StoreError::SpaceInUse));

    let schedule_request: CreateScheduleRequest = serde_json::from_value(serde_json::json!({
        "name": "space schedule",
        "definition": {
            "title": "Scheduled work",
            "prompt": "do the work",
            "spaceId": "schedule-space"
        },
        "nextTriggerAtMs": T0 + 60_000
    }))
    .unwrap();
    let (schedule, _) = store
        .create_schedule(
            "space-schedule".into(),
            schedule_request,
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    let schedule_ref = store
        .remove_space(SpaceId::new("schedule-space"), T0 + 2)
        .await
        .unwrap_err();
    assert!(matches!(schedule_ref, StoreError::SpaceInUse));

    let mut moved_definition = schedule.definition.clone();
    moved_definition.space_id = SpaceId::new("moved-space");
    let (moved, _) = store
        .update_schedule(
            "move-schedule".into(),
            schedule.id.clone(),
            UpdateScheduleRequest {
                definition: Some(moved_definition),
                ..Default::default()
            },
            store::access::Coordinator::admin(),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(moved.definition.space_id, SpaceId::new("moved-space"));
    assert!(matches!(
        store
            .remove_space(SpaceId::new("moved-space"), T0 + 4)
            .await,
        Err(StoreError::SpaceInUse)
    ));
    assert!(
        store
            .remove_space(SpaceId::new("schedule-space"), T0 + 5)
            .await
            .unwrap()
            .0
            .removed
    );
    store
        .delete_schedule(
            "delete-moved-schedule".into(),
            schedule.id,
            store::access::Coordinator::admin(),
            T0 + 6,
        )
        .await
        .unwrap();
    assert!(
        store
            .remove_space(SpaceId::new("moved-space"), T0 + 7)
            .await
            .unwrap()
            .0
            .removed
    );
}

#[tokio::test]
async fn task_writes_reject_an_unknown_space_reference() {
    let store = HubStore::open_in_memory().unwrap();
    let mut task = definition("bad reference");
    task.space_id = SpaceId::new("missing");

    let create = store
        .create_task("bad".into(), task, store::access::Coordinator::admin(), T0)
        .await
        .unwrap_err();
    assert!(matches!(create, StoreError::InvalidInput(_)));

    let task_id = submit(&store, "good", definition("good")).await;
    let update: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "spaceId": "missing" })).unwrap();
    let edit = store
        .update_task(
            "edit".into(),
            task_id,
            update,
            store::access::Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap_err();
    assert!(matches!(edit, StoreError::InvalidInput(_)));

    let bundle: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [{ "title": "bundle", "prompt": "p", "spaceId": "missing" }]
    }))
    .unwrap();
    let import = store
        .import_bundle(
            "bundle".into(),
            bundle,
            store::access::Coordinator::admin(),
            T0 + 2,
        )
        .await
        .unwrap_err();
    assert!(matches!(import, StoreError::InvalidInput(_)));
}

#[tokio::test]
async fn a_claim_without_prompts_captures_an_empty_immutable_context() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let task_id = submit(&store, "plain-task", definition("plain")).await;
    let (claimed, _) = store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    assert!(claimed.context.hub_prompt.is_none());
    assert!(claimed.context.space_prompt.is_none());
    assert!(claimed.context.worker_prompt.is_none());
    assert_eq!(claimed.context.space_id.as_str(), "general");

    let (replay, _) = store
        .claim_task(worker, claim(&task_id), T0 + 1)
        .await
        .unwrap();
    assert_eq!(replay.context, claimed.context);
}
