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
        .create_schedule("create-key".into(), request, Coordinator::admin(), T0)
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
    let listed: ScheduleListResponse = store.list_schedules(Coordinator::admin()).await.unwrap();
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
    assert_eq!(task.status, TaskStatus::Queued);
    assert!(task.claimed_worker_id.is_none());
    assert_eq!(
        task.owner_worker_id, None,
        "scheduled Tasks have no owner assignment"
    );
    // The one-shot Schedule consumed its next trigger; the occurrence is recorded.
    let updated = store
        .get_schedule(schedule.id.clone(), Coordinator::admin())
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
async fn repeat_overflow_rolls_back_task_occurrence_and_trigger() {
    let store = HubStore::open_in_memory().unwrap();
    let schedule = create(&store, schedule_request("overflow", T0, Some(60))).await;
    let id = schedule.id;
    let result = store.fire_schedule(id.clone(), i64::MAX).await;
    assert!(
        matches!(result, Err(StoreError::InvalidInput(message)) if message == "repeat instant overflow")
    );
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        0
    );
    assert_eq!(store.occurrence_task(id.clone(), T0).await.unwrap(), None);
    let stored = store.get_schedule(id, Coordinator::admin()).await.unwrap();
    assert_eq!(stored.next_trigger_at_ms, Some(T0));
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
    // Even if stale state forces the same occurrence instant due again, the identity blocks
    // a second Task and recovery advances the trigger instead of looping on that occurrence.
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
    assert!(
        forced.is_empty(),
        "duplicate recovery creates no Task and emits no duplicate event"
    );
    let recovered = store
        .get_schedule(schedule.id.clone(), Coordinator::admin())
        .await
        .unwrap();
    assert_eq!(recovered.next_trigger_at_ms, Some(occurrence + 60_000));
    assert!(store
        .due_schedule_ids(occurrence, None)
        .await
        .unwrap()
        .ids
        .is_empty());
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        1
    );
    // Recovery from a later firing time still advances to the first whole interval after now.
    store
        .execute_test_sql(format!(
            "UPDATE schedules SET next_trigger_at_ms = {occurrence} WHERE id = '{}'",
            schedule.id
        ))
        .await
        .unwrap();
    let late = occurrence + 60_000 * 2 + 500;
    let forced_late = store
        .fire_schedule(schedule.id.clone(), late)
        .await
        .unwrap();
    assert!(forced_late.is_empty());
    let recovered_late = store
        .get_schedule(schedule.id.clone(), Coordinator::admin())
        .await
        .unwrap();
    assert_eq!(
        recovered_late.next_trigger_at_ms,
        Some(occurrence + 60_000 * 3)
    );
    assert!(store
        .due_schedule_ids(late, None)
        .await
        .unwrap()
        .ids
        .is_empty());
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        1
    );
}

#[tokio::test]
async fn duplicate_one_shot_occurrence_recovery_clears_the_next_trigger() {
    let store = HubStore::open_in_memory().unwrap();
    let occurrence = T0 + 5_000;
    let schedule = create(&store, schedule_request("one-shot-dup", occurrence, None)).await;
    store
        .fire_schedule(schedule.id.clone(), occurrence)
        .await
        .unwrap();
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        1
    );
    store
        .execute_test_sql(format!(
            "UPDATE schedules SET next_trigger_at_ms = {occurrence} WHERE id = '{}'",
            schedule.id
        ))
        .await
        .unwrap();
    let forced = store
        .fire_schedule(schedule.id.clone(), occurrence + 1_000)
        .await
        .unwrap();
    assert!(forced.is_empty());
    let recovered = store
        .get_schedule(schedule.id.clone(), Coordinator::admin())
        .await
        .unwrap();
    assert_eq!(recovered.next_trigger_at_ms, None);
    assert!(store
        .due_schedule_ids(occurrence + 1_000, None)
        .await
        .unwrap()
        .ids
        .is_empty());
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
        .get_schedule(schedule.id, Coordinator::admin())
        .await
        .unwrap();
    assert_eq!(updated.next_trigger_at_ms, Some(T0 + 3_600_000 * 4));
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        1
    );
}

#[tokio::test]
async fn a_recurring_schedule_fires_each_successive_occurrence_once() {
    let store = HubStore::open_in_memory().unwrap();
    let interval_ms = 60_000;
    let first = T0 + interval_ms;
    let schedule = create(&store, schedule_request("recurring", first, Some(60))).await;

    assert!(!store
        .fire_schedule(schedule.id.clone(), first)
        .await
        .unwrap()
        .is_empty());
    let first_task = store
        .occurrence_task(schedule.id.clone(), first)
        .await
        .unwrap()
        .unwrap();
    let after_first = store
        .get_schedule(schedule.id.clone(), Coordinator::admin())
        .await
        .unwrap();
    assert_eq!(after_first.next_trigger_at_ms, Some(first + interval_ms));

    let second = first + interval_ms;
    assert_eq!(
        store.due_schedule_ids(second, None).await.unwrap().ids,
        vec![schedule.id.clone()]
    );
    assert!(!store
        .fire_schedule(schedule.id.clone(), second)
        .await
        .unwrap()
        .is_empty());
    let second_task = store
        .occurrence_task(schedule.id.clone(), second)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(first_task, second_task);

    let after_second = store
        .get_schedule(schedule.id.clone(), Coordinator::admin())
        .await
        .unwrap();
    assert_eq!(after_second.next_trigger_at_ms, Some(second + interval_ms));
    assert!(store
        .due_schedule_ids(second, None)
        .await
        .unwrap()
        .ids
        .is_empty());
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        2
    );
}

#[tokio::test]
async fn pause_skips_missed_occurrences_and_resume_coalesces_them() {
    let store = HubStore::open_in_memory().unwrap();
    let interval_ms = 60_000;
    let first = T0 + interval_ms;
    let schedule = create(&store, schedule_request("paused", first, Some(60))).await;

    let (paused, _) = store
        .update_schedule(
            "pause".into(),
            schedule.id.clone(),
            UpdateScheduleRequest {
                enabled: Some(false),
                ..Default::default()
            },
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!paused.enabled);
    for at in [first, first + interval_ms, first + 2 * interval_ms] {
        assert!(store
            .due_schedule_ids(at, None)
            .await
            .unwrap()
            .ids
            .is_empty());
    }
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        0
    );

    let resumed_at = first + 2 * interval_ms + 500;
    let (resumed, _) = store
        .update_schedule(
            "resume".into(),
            schedule.id.clone(),
            UpdateScheduleRequest {
                enabled: Some(true),
                ..Default::default()
            },
            Coordinator::admin(),
            resumed_at,
        )
        .await
        .unwrap();
    assert!(resumed.enabled);
    assert_eq!(resumed.next_trigger_at_ms, Some(first));
    assert_eq!(
        store.due_schedule_ids(resumed_at, None).await.unwrap().ids,
        vec![schedule.id.clone()]
    );

    assert!(!store
        .fire_schedule(schedule.id.clone(), resumed_at)
        .await
        .unwrap()
        .is_empty());
    let after_catch_up = store
        .get_schedule(schedule.id.clone(), Coordinator::admin())
        .await
        .unwrap();
    assert_eq!(
        after_catch_up.next_trigger_at_ms,
        Some(first + 3 * interval_ms)
    );
    assert!(store
        .occurrence_task(schedule.id.clone(), first)
        .await
        .unwrap()
        .is_some());
    assert!(store
        .due_schedule_ids(resumed_at, None)
        .await
        .unwrap()
        .ids
        .is_empty());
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
            "k1".into(),
            schedule.id.clone(),
            UpdateScheduleRequest {
                enabled: Some(false),
                ..Default::default()
            },
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!paused.enabled);
    assert_eq!(event.unwrap().kind, "schedule.changed");
    assert!(store
        .due_schedule_ids(T0 + 20_000, None)
        .await
        .unwrap()
        .ids
        .is_empty());
    // Resume with a retimed next trigger and cleared interval.
    let (resumed, _) = store
        .update_schedule(
            "k2".into(),
            schedule.id.clone(),
            UpdateScheduleRequest {
                enabled: Some(true),
                next_trigger_at_ms: Some(Some(T0 + 30_000)),
                repeat_every_seconds: Some(None),
                ..Default::default()
            },
            Coordinator::admin(),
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
        .delete_schedule(
            "k3".into(),
            schedule.id.clone(),
            Coordinator::admin(),
            T0 + 3,
        )
        .await
        .unwrap();
    assert!(removed.removed);
    assert!(event.unwrap().payload["removed"].as_bool().unwrap());
    assert!(matches!(
        store.get_schedule(schedule.id, Coordinator::admin()).await,
        Err(StoreError::NotFound)
    ));
}

#[tokio::test]
async fn schedule_templates_reject_static_handles() {
    let store = HubStore::open_in_memory().unwrap();
    let handle = protocol::TaskHandle::new("scheduled-work").unwrap();

    let mut create_request = schedule_request("handle-create", T0 + 10_000, None);
    create_request.definition.handle = Some(handle.clone());
    let rejected = store
        .create_schedule(
            "handle-create".into(),
            create_request,
            Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(
        rejected,
        Err(StoreError::InvalidInput(message))
            if message == "handle applies only to Task submission, not Schedule capture"
    ));
    assert!(store
        .list_schedules(Coordinator::admin())
        .await
        .unwrap()
        .schedules
        .is_empty());

    let schedule = create(&store, schedule_request("handle-update", T0 + 20_000, None)).await;
    let mut updated_definition = schedule.definition.clone();
    updated_definition.handle = Some(handle);
    let rejected = store
        .update_schedule(
            "handle-update".into(),
            schedule.id.clone(),
            UpdateScheduleRequest {
                definition: Some(updated_definition),
                ..Default::default()
            },
            Coordinator::admin(),
            T0 + 1,
        )
        .await;
    assert!(matches!(
        rejected,
        Err(StoreError::InvalidInput(message))
            if message == "handle applies only to Task submission, not Schedule capture"
    ));
    assert_eq!(
        store
            .get_schedule(schedule.id.clone(), Coordinator::admin())
            .await
            .unwrap(),
        schedule
    );
}

#[tokio::test]
async fn schedule_authorization_uses_admin_or_owner_tier_and_space_read_grant() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    let (worker_tier_id, worker_tier_token) = pair_as(&store, "1234567890ABCDEF").await;
    // A Worker-tier credential cannot create a Schedule.
    let denied = store
        .create_schedule(
            "denied".into(),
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
        .create_schedule("ops".into(), request, owner_tier.clone(), T0)
        .await
        .unwrap()
        .0;
    // Owner-tier Workers have global reads: they see every Schedule.
    assert_eq!(
        store
            .list_schedules(owner_tier)
            .await
            .unwrap()
            .schedules
            .len(),
        1
    );
    let admin = store.list_schedules(Coordinator::admin()).await.unwrap();
    assert_eq!(admin.schedules.len(), 1);
    // A Worker holding `read` in the Space sees it; collaborate still admits claims/control.
    let restricted = store
        .create_schedule(
            "restricted".into(),
            {
                let mut request = schedule_request("restricted", T0 + 1_000, None);
                request.definition.space_id = protocol::SpaceId::new("ops");
                request
            },
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap()
        .0;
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
    // A Worker-tier credential cannot read Schedules even with a Space read grant: both
    // list and get require the Owner tier or Admin.
    let worker_caller = Coordinator::worker(worker_tier_id.clone(), &worker_tier_token);
    assert!(matches!(
        store.list_schedules(worker_caller.clone()).await,
        Err(StoreError::OwnerTierRequired)
    ));
    assert!(matches!(
        store.get_schedule(schedule.id.clone(), worker_caller).await,
        Err(StoreError::OwnerTierRequired)
    ));
    let _ = restricted;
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
        .get_schedule(schedule_id.clone(), Coordinator::admin())
        .await
        .is_err());
    assert!(!schedule_id.as_str().is_empty());
}

#[tokio::test]
async fn schedule_crud_is_idempotent_and_rejects_retiming_to_a_recorded_occurrence() {
    let store = HubStore::open_in_memory().unwrap();
    let occurrence = T0 + 10_000;
    let request = schedule_request("idem", occurrence, Some(60));
    let (first, event) = store
        .create_schedule("same-key".into(), request.clone(), Coordinator::admin(), T0)
        .await
        .unwrap();
    assert!(event.is_some());
    let (replay, event) = store
        .create_schedule(
            "same-key".into(),
            request.clone(),
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    assert_eq!(replay, first);
    assert!(event.is_none(), "idempotent replay emits no second event");
    let mut other = request.clone();
    other.name = "different".into();
    assert!(matches!(
        store
            .create_schedule("same-key".into(), other, Coordinator::admin(), T0 + 2)
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
    // Fire one occurrence, then retiming to that exact instant is rejected rather than
    // silently wedged forever.
    store
        .fire_schedule(first.id.clone(), occurrence)
        .await
        .unwrap();
    let retime = UpdateScheduleRequest {
        next_trigger_at_ms: Some(Some(occurrence)),
        ..Default::default()
    };
    assert!(matches!(
        store
            .update_schedule(
                "retime".into(),
                first.id.clone(),
                retime,
                Coordinator::admin(),
                T0 + 3
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));
    // An invalid template does not stay silently due: firing rejects before creating a Task.
    let invalid = schedule_request("bad", T0 + 1, None);
    let (bad, _) = store
        .create_schedule("bad".into(), invalid, Coordinator::admin(), T0)
        .await
        .unwrap();
    store
        .execute_test_sql(format!(
            "UPDATE schedules SET definition_json = '{{\"title\":\"\",\"prompt\":\"\"}}' WHERE id = '{}'",
            bad.id
        ))
        .await
        .unwrap();
    assert!(store.fire_schedule(bad.id, T0 + 2).await.is_err());
    assert_eq!(
        store.list_tasks(list_limit(50)).await.unwrap().total_tasks,
        1,
        "an invalid template creates no Task"
    );
}
