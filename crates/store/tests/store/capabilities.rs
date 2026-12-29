//! Capability catalog CRUD, reference validation, and removal protection.

use protocol::{
    CreateCapabilityRequest, CreateScheduleRequest, PendingTaskUpdate, PutRoleRequest, RoleName,
    SpaceId, TaskBundleImportRequest, TaskDefinition, UpdateScheduleRequest,
};

use crate::support::*;

fn capability(name: &str, description: &str) -> CreateCapabilityRequest {
    CreateCapabilityRequest {
        name: name.into(),
        description: description.into(),
    }
}

fn requiring(capabilities: &[&str]) -> TaskDefinition {
    let mut definition = definition("capability consumer");
    definition.routing.required_capabilities =
        capabilities.iter().map(|name| (*name).to_owned()).collect();
    definition
}

fn assert_unlisted<T: std::fmt::Debug>(result: Result<T, StoreError>, name: &str) {
    match result {
        Err(StoreError::InvalidInput(message)) => assert_eq!(
            message,
            format!("requiredCapabilities entry {name:?} is not a listed capability")
        ),
        other => panic!("expected unlisted-capability refusal for {name:?}, got {other:?}"),
    }
}

#[tokio::test]
async fn capability_catalog_orders_entries_and_validates_requests() {
    let store = HubStore::open_in_memory().unwrap();

    let (created, event) = store
        .add_capability(capability("zeta", "last"), T0)
        .await
        .unwrap();
    assert_eq!(created.capability.name, "zeta");
    assert_eq!(created.capability.description, "last");
    assert_eq!(created.capability.created_at_ms, T0);
    assert_eq!(event.kind, "capability.changed");
    assert_eq!(event.created_at_ms, T0);
    assert_eq!(
        event.payload,
        serde_json::json!({ "name": "zeta", "removed": false })
    );

    store
        .add_capability(capability("alpha", "first"), T0 + 1)
        .await
        .unwrap();
    store
        .add_capability(capability("docker", "containers"), T0 + 2)
        .await
        .unwrap();

    let listed = store.list_capabilities().await.unwrap();
    let names: Vec<&str> = listed
        .capabilities
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    let created_at: Vec<i64> = listed
        .capabilities
        .iter()
        .map(|entry| entry.created_at_ms)
        .collect();
    assert_eq!(names, ["alpha", "docker", "zeta"]);
    assert_eq!(created_at, [T0 + 1, T0 + 2, T0]);

    let duplicate = store
        .add_capability(capability("alpha", "replacement"), T0 + 3)
        .await;
    assert!(matches!(duplicate, Err(StoreError::CapabilityExists)));

    let long_description = "d".repeat(protocol::MAX_CAPABILITY_DESCRIPTION_CHARS + 1);
    for invalid in [
        capability("Docker", "uppercase"),
        capability("under_score", "underscore"),
        capability("blank", "  \t "),
        capability("too-long", &long_description),
    ] {
        let rejected = store.add_capability(invalid, T0 + 4).await;
        assert!(
            matches!(rejected, Err(StoreError::InvalidInput(_))),
            "{rejected:?}"
        );
    }
    assert_eq!(
        store.list_capabilities().await.unwrap().capabilities.len(),
        3
    );

    assert!(matches!(
        store.remove_capability("absent".into(), T0 + 5).await,
        Err(StoreError::NotFound)
    ));
    let (removed, event) = store
        .remove_capability("docker".into(), T0 + 6)
        .await
        .unwrap();
    assert_eq!(removed.name, "docker");
    assert!(removed.removed);
    assert_eq!(event.kind, "capability.changed");
    assert_eq!(event.created_at_ms, T0 + 6);
    assert_eq!(
        event.payload,
        serde_json::json!({ "name": "docker", "removed": true })
    );
    let remaining = store.list_capabilities().await.unwrap();
    assert_eq!(
        remaining
            .capabilities
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "zeta"]
    );
}

#[tokio::test]
async fn capability_removal_guards_every_non_terminal_task_and_allows_every_terminal_status() {
    let store = HubStore::open_in_memory().unwrap();
    store
        .add_capability(capability("docker", "containers"), T0)
        .await
        .unwrap();
    let task = submit(&store, "docker", requiring(&["docker"])).await;

    for status in [
        "draft", "held", "queued", "starting", "running", "idle", "closing",
    ] {
        store
            .execute_test_sql(format!(
                "UPDATE tasks SET status = '{status}' WHERE id = '{}'",
                task.id
            ))
            .await
            .unwrap();
        let refused = store.remove_capability("docker".into(), T0).await;
        assert!(
            matches!(refused, Err(StoreError::CapabilityInUse)),
            "{status}: {refused:?}"
        );
        assert_eq!(
            store.list_capabilities().await.unwrap().capabilities.len(),
            1,
            "{status} must keep the capability listed"
        );
    }

    for (index, status) in ["finished", "failed", "cancelled"].into_iter().enumerate() {
        store
            .execute_test_sql(format!(
                "UPDATE tasks SET status = '{status}' WHERE id = '{}'",
                task.id
            ))
            .await
            .unwrap();
        let (removed, event) = store
            .remove_capability("docker".into(), T0 + index as i64 + 1)
            .await
            .unwrap();
        assert!(removed.removed, "{status}");
        assert_eq!(event.payload["removed"], true, "{status}");
        if status != "cancelled" {
            store
                .add_capability(capability("docker", "containers"), T0 + 10)
                .await
                .unwrap();
        }
    }
    assert!(store
        .list_capabilities()
        .await
        .unwrap()
        .capabilities
        .is_empty());
}

#[tokio::test]
async fn task_edits_and_schedule_changes_release_capability_references() {
    let store = HubStore::open_in_memory().unwrap();
    store
        .add_capability(capability("docker", "containers"), T0)
        .await
        .unwrap();
    let task = submit(&store, "docker-task", requiring(&["docker"])).await;
    assert!(matches!(
        store.remove_capability("docker".into(), T0).await,
        Err(StoreError::CapabilityInUse)
    ));

    let clear: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "routing": { "requiredCapabilities": [] } }))
            .unwrap();
    store
        .update_task(
            "clear-task".into(),
            task.id.clone(),
            clear,
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(store
        .get_task(task.id)
        .await
        .unwrap()
        .task
        .routing
        .required_capabilities
        .is_empty());
    assert!(store
        .remove_capability("docker".into(), T0 + 2)
        .await
        .is_ok());

    store
        .add_capability(capability("docker", "containers"), T0 + 3)
        .await
        .unwrap();
    let request: CreateScheduleRequest = serde_json::from_value(serde_json::json!({
        "name": "disabled docker schedule",
        "definition": {
            "title": "scheduled docker work",
            "prompt": "p",
            "routing": { "requiredCapabilities": ["docker"] }
        },
        "nextTriggerAtMs": T0 + 60_000,
        "enabled": false
    }))
    .unwrap();
    let (schedule, _) = store
        .create_schedule(
            "docker-schedule".into(),
            request,
            Coordinator::admin(),
            T0 + 4,
        )
        .await
        .unwrap();
    assert!(matches!(
        store.remove_capability("docker".into(), T0 + 5).await,
        Err(StoreError::CapabilityInUse)
    ));

    let (deleted, _) = store
        .delete_schedule(
            "delete-schedule".into(),
            schedule.id,
            Coordinator::admin(),
            T0 + 6,
        )
        .await
        .unwrap();
    assert!(deleted.removed);
    assert!(store
        .remove_capability("docker".into(), T0 + 7)
        .await
        .is_ok());

    store
        .add_capability(capability("docker", "containers"), T0 + 8)
        .await
        .unwrap();
    let request: CreateScheduleRequest = serde_json::from_value(serde_json::json!({
        "name": "editable schedule",
        "definition": {
            "title": "scheduled docker work",
            "prompt": "p",
            "routing": { "requiredCapabilities": ["docker"] }
        },
        "nextTriggerAtMs": T0 + 120_000
    }))
    .unwrap();
    let (schedule, _) = store
        .create_schedule(
            "editable-schedule".into(),
            request,
            Coordinator::admin(),
            T0 + 9,
        )
        .await
        .unwrap();
    let without_capability: UpdateScheduleRequest = serde_json::from_value(serde_json::json!({
        "definition": { "title": "scheduled work", "prompt": "p" }
    }))
    .unwrap();
    store
        .update_schedule(
            "clear-schedule-capability".into(),
            schedule.id.clone(),
            without_capability,
            Coordinator::admin(),
            T0 + 10,
        )
        .await
        .unwrap();
    assert!(store
        .get_schedule(schedule.id, Coordinator::admin())
        .await
        .unwrap()
        .definition
        .routing
        .required_capabilities
        .is_empty());
    assert!(store
        .remove_capability("docker".into(), T0 + 11)
        .await
        .is_ok());
}

#[tokio::test]
async fn unlisted_capability_references_are_refused_atomically_on_every_write_path() {
    let store = HubStore::open_in_memory().unwrap();

    assert_unlisted(
        store
            .create_task(
                "unlisted-task".into(),
                requiring(&["gpu"]),
                Coordinator::admin(),
                T0,
            )
            .await,
        "gpu",
    );
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        0
    );

    let base = submit(&store, "base", definition("base")).await;
    let update: PendingTaskUpdate = serde_json::from_value(
        serde_json::json!({ "routing": { "requiredCapabilities": ["gpu"] } }),
    )
    .unwrap();
    assert_unlisted(
        store
            .update_task(
                "unlisted-update".into(),
                base.id.clone(),
                update,
                Coordinator::admin(),
                T0 + 1,
            )
            .await,
        "gpu",
    );
    assert!(store
        .get_task(base.id.clone())
        .await
        .unwrap()
        .task
        .routing
        .required_capabilities
        .is_empty());

    let bundle: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [{
            "title": "bundle task",
            "prompt": "p",
            "routing": { "requiredCapabilities": ["gpu"] }
        }]
    }))
    .unwrap();
    assert_unlisted(
        store
            .import_bundle(
                "unlisted-bundle".into(),
                bundle,
                Coordinator::admin(),
                T0 + 2,
            )
            .await,
        "gpu",
    );
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        1
    );

    assert_unlisted(
        store
            .create_draft(
                "unlisted-draft".into(),
                requiring(&["gpu"]),
                Coordinator::admin(),
                T0 + 3,
            )
            .await,
        "gpu",
    );
    let draft = store
        .create_draft(
            "valid-draft".into(),
            definition("valid draft"),
            Coordinator::admin(),
            T0 + 4,
        )
        .await
        .unwrap()
        .0;
    let draft_update: PendingTaskUpdate = serde_json::from_value(
        serde_json::json!({ "routing": { "requiredCapabilities": ["gpu"] } }),
    )
    .unwrap();
    assert_unlisted(
        store
            .update_task(
                "unlisted-draft-update".into(),
                draft.id.clone(),
                draft_update,
                Coordinator::admin(),
                T0 + 5,
            )
            .await,
        "gpu",
    );
    assert_eq!(
        store
            .get_task(draft.id)
            .await
            .unwrap()
            .task
            .routing
            .required_capabilities,
        Vec::<String>::new()
    );
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        2
    );

    let schedule: CreateScheduleRequest = serde_json::from_value(serde_json::json!({
        "name": "unlisted",
        "definition": {
            "title": "scheduled",
            "prompt": "p",
            "routing": { "requiredCapabilities": ["gpu"] }
        },
        "nextTriggerAtMs": T0 + 60_000
    }))
    .unwrap();
    assert_unlisted(
        store
            .create_schedule(
                "unlisted-schedule".into(),
                schedule,
                Coordinator::admin(),
                T0 + 6,
            )
            .await,
        "gpu",
    );
    assert!(store
        .list_schedules(Coordinator::admin())
        .await
        .unwrap()
        .schedules
        .is_empty());

    let valid_schedule: CreateScheduleRequest = serde_json::from_value(serde_json::json!({
        "name": "valid",
        "definition": { "title": "scheduled", "prompt": "p" },
        "nextTriggerAtMs": T0 + 60_000
    }))
    .unwrap();
    let schedule = store
        .create_schedule(
            "valid-schedule".into(),
            valid_schedule,
            Coordinator::admin(),
            T0 + 7,
        )
        .await
        .unwrap()
        .0;
    let schedule_update: UpdateScheduleRequest = serde_json::from_value(serde_json::json!({
        "definition": {
            "title": "scheduled",
            "prompt": "p",
            "routing": { "requiredCapabilities": ["gpu"] }
        }
    }))
    .unwrap();
    assert_unlisted(
        store
            .update_schedule(
                "unlisted-schedule-update".into(),
                schedule.id.clone(),
                schedule_update,
                Coordinator::admin(),
                T0 + 8,
            )
            .await,
        "gpu",
    );
    assert!(store
        .get_schedule(schedule.id, Coordinator::admin())
        .await
        .unwrap()
        .definition
        .routing
        .required_capabilities
        .is_empty());

    let role_request: PutRoleRequest = serde_json::from_value(serde_json::json!({
        "routing": { "requiredCapabilities": ["gpu"] }
    }))
    .unwrap();
    store
        .put_role(RoleName::new("gpu-role").unwrap(), role_request, T0 + 9)
        .await
        .unwrap();
    let mut role_task = definition("role task");
    role_task.role = Some(RoleName::new("gpu-role").unwrap());
    role_task.space_id = SpaceId::new("general");
    assert_unlisted(
        store
            .create_task(
                "unlisted-role-task".into(),
                role_task,
                Coordinator::admin(),
                T0 + 10,
            )
            .await,
        "gpu",
    );
}
