//! Upgrade compatibility for pre-release stored definitions carrying the removed `kind` key.

use protocol::PendingTaskUpdate;
use store::access::Coordinator;
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::task::{claim, definition, submit};
use common::worker::{enrolled, worker};
use common::T0;

#[tokio::test]
async fn legacy_stored_task_definition_kind_is_ignored_on_read_edit_and_claim() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let id = submit(&store, "legacy-task", definition("legacy")).await;
    store
        .execute_test_sql(format!(
            "UPDATE tasks SET definition_json = json_set(definition_json, '$.kind', 'execution') \
             WHERE id = '{}'",
            id.as_str()
        ))
        .await
        .unwrap();

    // Full detail read strips the legacy key from stored JSON.
    let record = store.get_task(id.clone()).await.unwrap();
    assert_eq!(record.task.title, "legacy");

    // Pending edit rebuilds the definition and writes the canonical JSON without `kind`.
    let update: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "title": "edited" })).unwrap();
    store
        .update_task(
            "legacy-edit".into(),
            id.clone(),
            update,
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(id.clone()).await.unwrap().task.title,
        "edited"
    );

    // Claim re-reads the queued definition through the same stored-definition path.
    store
        .execute_test_sql(format!(
            "UPDATE tasks SET definition_json = json_set(definition_json, '$.kind', 'execution') \
             WHERE id = '{}'",
            id.as_str()
        ))
        .await
        .unwrap();
    let (claimed, _) = store
        .claim_task(worker(), claim(&id), T0 + 2)
        .await
        .unwrap();
    assert_eq!(claimed.task.title, "edited");
}

#[tokio::test]
async fn legacy_stored_schedule_definition_kind_is_ignored_on_read_and_fire() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let request: protocol::CreateScheduleRequest = serde_json::from_value(serde_json::json!({
        "name": "legacy schedule",
        "definition": { "title": "scheduled", "prompt": "run" },
        "nextTriggerAtMs": T0 + 60_000,
    }))
    .unwrap();
    let (schedule, _) = store
        .create_schedule("legacy-schedule".into(), request, Coordinator::admin(), T0)
        .await
        .unwrap();
    store
        .execute_test_sql(format!(
            "UPDATE schedules SET definition_json = json_set(definition_json, '$.kind', 'execution') \
             WHERE id = '{}'",
            schedule.id.as_str()
        ))
        .await
        .unwrap();

    let listed = store.list_schedules(Coordinator::admin()).await.unwrap();
    assert_eq!(listed.schedules[0].definition.title, "scheduled");
    let loaded = store
        .get_schedule(schedule.id.clone(), Coordinator::admin())
        .await
        .unwrap();
    assert_eq!(loaded.definition.prompt, "run");
    let due = store.due_schedule_ids(T0 + 60_000, None).await.unwrap();
    assert!(due.ids.contains(&schedule.id));
    let events = store
        .fire_schedule(schedule.id.clone(), T0 + 60_000)
        .await
        .unwrap();
    assert!(!events.is_empty());
}
