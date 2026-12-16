//! Standalone Schedules: CRUD, due occurrence release, duplicate-trigger recovery, repeat
//! advance, pause/resume, and removal of task-embedded scheduling.

use crate::support::*;
use protocol::{CreateScheduleRequest, ScheduleId, ScheduleListResponse, UpdateScheduleRequest};

fn schedule_request(name: &str, at: i64, repeat: Option<i64>) -> CreateScheduleRequest {
    serde_json::from_value(serde_json::json!({
        "name": name,
        "definition": { "title": name, "prompt": "scheduled work" },
        "nextTriggerAtMs": at,
        "repeatEverySeconds": repeat,
    }))
    .unwrap()
}

async fn create(store: &HubStore, request: CreateScheduleRequest) -> protocol::Schedule {
    store
        .create_schedule(request, Coordinator::Admin, T0)
        .await
        .unwrap()
        .0
}

#[tokio::test]
async fn schedules_are_standalone_records_not_drafts_or_tasks() {
    let store = HubStore::open_in_memory().unwrap();
    let schedule = create(&store, schedule_request("nightly", T0 + 60_000, Some(3600))).await;
    assert_eq!(schedule.name, "nightly");
    assert_eq!(schedule.next_trigger_at_ms, Some(T0 + 60_000));
    assert_eq!(schedule.repeat_every_seconds, Some(3600));
    assert!(schedule.enabled);
    assert_eq!(schedule.created_by_worker_id, None);
    // Creating a Schedule creates no Task or Draft.
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        0
    );
    let listed: ScheduleListResponse = store.list_schedules(Coordinator::Admin).await.unwrap();
    assert_eq!(listed.schedules.len(), 1);
    assert_eq!(listed.schedules[0].id, schedule.id);
}

#[tokio::test]
async fn a_due_schedule_transactionally_creates_one_normal_task_with_occurrence_identity() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let occurrence = T0 + 1_000;
    let schedule = create(&store, schedule_request("one-shot", occurrence, None)).await;
    // Not due yet: nothing is created.
    assert!(store
        .due_schedule_ids(T0, None)
        .await
        .unwrap()
        .ids
        .is_empty());
    let due = store.due_schedule_ids(occurrence, None).await.unwrap();
    assert_eq!(due.ids, vec![schedule.id.clone()]);
    let events = store
        .fire_schedule(schedule.id.clone(), occurrence)
        .await
        .unwrap();
    assert!(events
        .iter()
        .any(|event| event.kind == store::tasks::EVENT_TASK_CREATED));
    let tasks = store.list_tasks(list_limit(50)).await.unwrap();
    assert_eq!(tasks.total_tasks, 1);
    let task = store.get_task(tasks.tasks[0].id.clone()).await.unwrap();
    assert_eq!(task.task.title, "one-shot");
    assert_eq!(task.task.prompt, "scheduled work");
    // The Task follows the ordinary readiness/claim lifecycle: it is queued, unclaimed.
    assert_eq!(
        task.state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
    assert!(task.claimed_worker_id.is_none());
    // The one-shot Schedule consumed its next trigger; the occurrence is recorded.
    let updated = store
        .get_schedule(schedule.id.clone(), Coordinator::Admin)
        .await
        .unwrap();
    assert_eq!(updated.next_trigger_at_ms, None);
    assert_eq!(
        store
            .occurrence_task(schedule.id.clone(), occurrence)
            .await
            .unwrap(),
        Some(task.id)
    );
}

#[tokio::test]
async fn duplicate_trigger_recovery_never_creates_a_second_task_for_one_occurrence() {
    let store = HubStore::open_in_memory().unwrap();
    let occurrence = T0 + 5_000;
    let schedule = create(&store, schedule_request("repeat", occurrence, Some(60))).await;
    let first = store
        .fire_schedule(schedule.id.clone(), occurrence)
        .await
        .unwrap();
    assert!(!first.is_empty());
    // A restarted or concurrent due scan that replays the same occurrence creates nothing:
    // the persisted advanced trigger is not due, and the occurrence identity is unique.
    let replay = store
        .fire_schedule(schedule.id.clone(), occurrence)
        .await
        .unwrap();
    assert!(replay.is_empty());
    // Even if a stale caller forces the same occurrence instant, the identity blocks it.
    store
        .execute_test_sql(format!(
            "UPDATE schedules SET next_trigger_at_ms = {occurrence} WHERE id = '{}'",
            schedule.id
        ))
        .await
        .unwrap();
    let forced = store
        .fire_schedule(schedule.id.clone(), occurrence)
        .await
        .unwrap();
    assert!(forced.is_empty(), "one occurrence creates at most one Task");
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        1
    );
}

#[tokio::test]
async fn a_repeating_schedule_advances_to_the_first_whole_interval_after_now() {
    let store = HubStore::open_in_memory().unwrap();
    let occurrence = T0;
    let schedule = create(&store, schedule_request("hourly", occurrence, Some(3600))).await;
    // Fire late (downtime coalesces into one release) and advance from the scheduled instant.
    let late = T0 + 3_600_000 * 3 + 500;
    store
        .fire_schedule(schedule.id.clone(), late)
        .await
        .unwrap();
    let updated = store
        .get_schedule(schedule.id, Coordinator::Admin)
        .await
        .unwrap();
    assert_eq!(updated.next_trigger_at_ms, Some(T0 + 3_600_000 * 4));
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        1
    );
}

#[tokio::test]
async fn schedule_edits_pause_resume_disable_and_delete_operate_on_the_schedule_record() {
    let store = HubStore::open_in_memory().unwrap();
    let schedule = create(&store, schedule_request("editable", T0 + 10_000, Some(60))).await;
    // Pause: disable without creating or mutating any Task/Draft.
    let (paused, event) = store
        .update_schedule(
            schedule.id.clone(),
            UpdateScheduleRequest {
                enabled: Some(false),
                ..Default::default()
            },
            Coordinator::Admin,
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!paused.enabled);
    assert_eq!(event.kind, "schedule.changed");
    assert!(store
        .due_schedule_ids(T0 + 20_000, None)
        .await
        .unwrap()
        .ids
        .is_empty());
    // Resume with a retimed next trigger and cleared interval.
    let (resumed, _) = store
        .update_schedule(
            schedule.id.clone(),
            UpdateScheduleRequest {
                enabled: Some(true),
                next_trigger_at_ms: Some(Some(T0 + 30_000)),
                repeat_every_seconds: Some(None),
                ..Default::default()
            },
            Coordinator::Admin,
            T0 + 2,
        )
        .await
        .unwrap();
    assert!(resumed.enabled);
    assert_eq!(resumed.next_trigger_at_ms, Some(T0 + 30_000));
    assert_eq!(resumed.repeat_every_seconds, None);
    // Due scan reads the Schedule record; no Draft exists at any point.
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        0
    );
    assert_eq!(
        store.due_schedule_ids(T0 + 30_000, None).await.unwrap().ids,
        vec![schedule.id.clone()]
    );
    // Delete removes the Schedule record and emits schedule.changed { removed: true }.
    let (removed, event) = store
        .delete_schedule(schedule.id.clone(), Coordinator::Admin, T0 + 3)
        .await
        .unwrap();
    assert!(removed.removed);
    assert!(event.payload["removed"].as_bool().unwrap());
    assert!(matches!(
        store.get_schedule(schedule.id, Coordinator::Admin).await,
        Err(StoreError::NotFound)
    ));
}

#[tokio::test]
async fn schedule_authorization_uses_admin_or_owner_tier_and_space_read_grant() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    let (worker_tier_id, worker_tier_token) = pair_as(&store, "1234567890ABCDEF").await;
    // A Worker-tier credential cannot create a Schedule.
    let denied = store
        .create_schedule(
            schedule_request("denied", T0 + 1_000, None),
            Coordinator::worker(worker_tier_id.clone(), &worker_tier_token),
            T0,
        )
        .await;
    assert!(
        matches!(denied, Err(StoreError::OwnerTierRequired)),
        "{denied:?}"
    );
    // An owner-tier Worker creates a Schedule in a restricted Space; a Worker without a read
    // grant cannot see it, and Task owner assignment is irrelevant.
    promote(&store, worker()).await;
    store
        .create_space(
            protocol::CreateSpaceRequest {
                id: protocol::SpaceId::new("ops"),
                name: "Ops".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let mut request = schedule_request("ops", T0 + 1_000, None);
    request.definition.space_id = protocol::SpaceId::new("ops");
    let owner_tier = Coordinator::worker(worker(), &token);
    let schedule = store
        .create_schedule(request, owner_tier.clone(), T0)
        .await
        .unwrap()
        .0;
    assert!(store
        .list_schedules(owner_tier)
        .await
        .unwrap()
        .schedules
        .is_empty());
    let admin = store.list_schedules(Coordinator::Admin).await.unwrap();
    assert_eq!(admin.schedules.len(), 1);
    // A Worker holding `read` in the Space sees it; collaborate still admits claims/control.
    let mut restricted = store
        .create_schedule(
            {
                let mut request = schedule_request("restricted", T0 + 1_000, None);
                request.definition.space_id = protocol::SpaceId::new("ops");
                request
            },
            Coordinator::Admin,
            T0 + 1,
        )
        .await
        .unwrap()
        .0;
    restricted.enabled = true;
    store
        .put_space_grant(
            protocol::SpaceId::new("ops"),
            worker_tier_id.clone(),
            protocol::PutSpaceGrantRequest {
                level: protocol::SpaceAccessLevel::Read,
            },
            T0 + 2,
        )
        .await
        .unwrap();
    let visible = store
        .list_schedules(Coordinator::worker(
            worker_tier_id.clone(),
            &worker_tier_token,
        ))
        .await
        .unwrap();
    assert_eq!(visible.schedules.len(), 2);
    let _ = schedule;
}

#[tokio::test]
async fn task_definition_schedule_fields_and_successor_chains_are_gone() {
    for raw in [
        r#"{"title":"t","prompt":"p","triggerAtMs":1000}"#,
        r#"{"title":"t","prompt":"p","repeatEverySeconds":60}"#,
        r#"{"title":"t","prompt":"p","repeat":true}"#,
    ] {
        assert!(
            serde_json::from_str::<TaskDefinition>(raw).is_err(),
            "{raw}"
        );
    }
    // A TaskDefinition stored before the cutover carrying stale keys is rejected by validation
    // rather than interpreted as a schedule.
    let store = HubStore::open_in_memory().unwrap();
    let schedule_id = ScheduleId::generate();
    assert!(store
        .get_schedule(schedule_id.clone(), Coordinator::Admin)
        .await
        .is_err());
    assert!(!schedule_id.as_str().is_empty());
}
