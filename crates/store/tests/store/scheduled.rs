//! Time-based draft release, standing authority and recurrence.
use crate::support::*;

async fn direct_owner(store: &HubStore) -> Coordinator {
    let (id, token) = enrolled(store).await;
    promote(store, id.clone()).await;
    Coordinator::worker(id, &token)
}

/// A complete draft armed at `at` with an optional interval, all scheduled instants
/// measured from the shared fixture clock `T0`.
fn scheduled_draft(title: &str, at: i64, repeat: bool, every: Option<i64>) -> TaskDefinition {
    let mut definition = definition(title);
    definition.trigger_at_ms = Some(at);
    definition.repeat = repeat;
    definition.repeat_every_seconds = every;
    definition
}

fn schedule_update(
    trigger_at_ms: Option<Option<i64>>,
    every: Option<Option<i64>>,
) -> PendingTaskUpdate {
    PendingTaskUpdate {
        trigger_at_ms,
        repeat_every_seconds: every,
        ..Default::default()
    }
}

async fn edit(
    store: &HubStore,
    key: &str,
    task_id: &TaskId,
    update: PendingTaskUpdate,
    caller: Coordinator,
) -> Result<(), StoreError> {
    store
        .update_task(key.into(), task_id.clone(), update, caller, T0)
        .await
        .map(|_| ())
}

/// The Admin submit path rejects a schedule outright; a scheduled draft is draft-only.
#[tokio::test]
async fn submission_and_import_reject_a_schedule() {
    let store = HubStore::open_in_memory().unwrap();
    let refused = store
        .create_task(
            "submit".into(),
            scheduled_draft("direct", T0, false, None),
            Coordinator::Admin,
            T0,
        )
        .await;
    assert!(matches!(refused, Err(StoreError::InvalidInput(_))));
    let bundle = TaskBundleImportRequest {
        tasks: vec![scheduled_draft("bundle", T0, false, None)],
    };
    assert!(matches!(
        store
            .import_bundle("bundle".into(), bundle, Coordinator::Admin, T0)
            .await,
        Err(StoreError::InvalidInput(_))
    ));
    assert_eq!(
        store.list_tasks(list_limit(1)).await.unwrap().total_tasks,
        0
    );
}

/// Only the direct effective owner may arm; Admin may not arm an ownerless draft and an
/// ancestor owner may not arm a child, while disarm remains ordinary write authority.
#[tokio::test]
async fn arming_is_reserved_to_the_direct_effective_owner() {
    let store = HubStore::open_in_memory().unwrap();
    let owner = direct_owner(&store).await;
    let admin = Coordinator::Admin;

    // An Admin-created draft is ownerless and cannot arrive armed.
    let ownerless = store
        .create_draft(
            "admin-draft".into(),
            scheduled_draft("ownerless", T0, false, None),
            admin.clone(),
            T0,
        )
        .await;
    assert!(matches!(ownerless, Err(StoreError::ScheduleOwnerRequired)));

    // A taken-over draft is armed by its new direct owner.
    let (taken, _, _) = store
        .create_draft(
            "plain".into(),
            definition("take me"),
            Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    store
        .take_ownership("take".into(), taken.id.clone(), owner.clone(), T0)
        .await
        .unwrap();
    edit(
        &store,
        "arm-owner",
        &taken.id,
        schedule_update(Some(Some(T0 + 60_000)), None),
        owner.clone(),
    )
    .await
    .expect("the direct owner arms its draft");
    assert_eq!(
        store
            .get_task(taken.id.clone())
            .await
            .unwrap()
            .task
            .trigger_at_ms,
        Some(T0 + 60_000)
    );

    // Admin may not retime that grant, but may disarm it with null fields.
    assert!(matches!(
        edit(
            &store,
            "admin-arm",
            &taken.id,
            schedule_update(Some(Some(T0 + 1)), None),
            admin.clone(),
        )
        .await,
        Err(StoreError::ScheduleOwnerRequired)
    ));
    edit(
        &store,
        "admin-disarm",
        &taken.id,
        schedule_update(Some(None), None),
        admin.clone(),
    )
    .await
    .expect("Admin keeps ordinary disarm authority");
    let cleared = store.get_task(taken.id).await.unwrap().task;
    assert_eq!(cleared.trigger_at_ms, None);
}

/// A scheduled draft releases through the due scan exactly once, and the manual trigger
/// competes with it without ever double-releasing.
#[tokio::test]
async fn a_due_draft_releases_once_and_blocks_a_later_manual_trigger() {
    let store = HubStore::open_in_memory().unwrap();
    let owner = direct_owner(&store).await;
    let (created, _, _) = store
        .create_draft(
            "scheduled".into(),
            scheduled_draft("scheduled", T0 + 1_000, false, None),
            owner.clone(),
            T0,
        )
        .await
        .unwrap();

    // Nothing is due before the instant.
    assert!(store
        .due_draft_ids(T0, None)
        .await
        .unwrap()
        .ids
        .into_iter()
        .all(|id| id != created.id));
    let now = T0 + 1_000;
    assert_eq!(
        store.due_draft_ids(now, None).await.unwrap().ids,
        vec![created.id.clone()]
    );
    let events = store
        .trigger_due_draft(created.id.clone(), now)
        .await
        .unwrap();
    assert!(events.iter().any(|event| event.kind == "task.queued"));
    let released = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        released.state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
    assert_eq!(
        released.task.trigger_at_ms, None,
        "the consumed schedule is cleared"
    );

    // The second pass finds nothing; a later manual trigger is InvalidTransition.
    assert!(store.due_draft_ids(now, None).await.unwrap().ids.is_empty());
    assert!(matches!(
        store
            .trigger_task(
                "late".into(),
                created.id.clone(),
                protocol::TriggerTaskRequest {},
                owner,
                now,
            )
            .await,
        Err(StoreError::InvalidTransition)
    ));
}

/// A manual trigger before the due time consumes the occurrence, so the scheduled pass
/// finds nothing left to release and still preserves the repeat successor.
#[tokio::test]
async fn a_manual_trigger_early_consumes_the_scheduled_occurrence() {
    let store = HubStore::open_in_memory().unwrap();
    let owner = direct_owner(&store).await;
    let (created, _, _) = store
        .create_draft(
            "scheduled-repeat".into(),
            scheduled_draft("early", T0 + 60_000, true, Some(3_600)),
            owner.clone(),
            T0,
        )
        .await
        .unwrap();
    let response = store
        .trigger_task(
            "early".into(),
            created.id.clone(),
            protocol::TriggerTaskRequest {},
            owner,
            T0,
        )
        .await
        .unwrap()
        .0;
    assert_eq!(response.status, TaskStatus::Queued);
    let successor = response.next_draft_id.expect("one successor");
    assert!(store
        .due_draft_ids(T0 + 1_000, None)
        .await
        .unwrap()
        .ids
        .is_empty());
    let next = store.get_task(successor).await.unwrap();
    assert_eq!(
        next.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(next.task.trigger_at_ms, Some(T0 + 60_000 + 3_600_000));
    assert_eq!(next.task.repeat_every_seconds, Some(3_600));
}

/// Downtime coalesces into exactly one release, and the successor advances from the stored
/// occurrence by whole intervals rather than from the release time.
#[tokio::test]
async fn a_repeating_release_coalesces_downtime_into_one_successor() {
    let store = HubStore::open_in_memory().unwrap();
    let owner = direct_owner(&store).await;
    let at = T0;
    let (created, _, _) = store
        .create_draft(
            "chain".into(),
            scheduled_draft("chain", at, true, Some(60)),
            owner.clone(),
            T0,
        )
        .await
        .unwrap();
    // The Hub was down for five intervals plus a part.
    let now = at + 5 * 60_000 + 1;
    let events = store
        .trigger_due_draft(created.id.clone(), now)
        .await
        .unwrap();
    assert!(events.iter().any(|event| event.kind == "task.created"));
    let released = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        released.state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
    let successor = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id != created.id)
        .expect("one successor");
    assert_eq!(successor.trigger_at_ms, Some(at + 6 * 60_000));
}

/// A definition that became invalid after arming is disarmed with a diagnostic, stays an
/// editable draft, and consumes no release; the invalid successor insert rolls back.
#[tokio::test]
async fn an_invalid_due_definition_disarms_without_releasing() {
    let store = HubStore::open_in_memory().unwrap();
    let owner = direct_owner(&store).await;
    store
        .add_capability(
            protocol::CreateCapabilityRequest {
                name: "gpu".into(),
                description: "gpu".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let mut definition = scheduled_draft("needs gpu", T0 + 5_000, false, None);
    definition.routing.required_capabilities = vec!["gpu".into()];
    let (created, _, _) = store
        .create_draft("invalid".into(), definition, owner, T0)
        .await
        .unwrap();
    // The armed draft keeps the capability name in use, so removal is refused until it is
    // disarmed; simulate the invalid definition the only way storage allows: retire the
    // capability through a direct write used by the store tests.
    store
        .execute_test_sql("DELETE FROM capabilities WHERE name = 'gpu'".into())
        .await
        .unwrap();
    let events = store
        .trigger_due_draft(created.id.clone(), T0 + 5_000)
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "task.updated");
    assert_eq!(events[0].payload["scheduleDisarmed"], true);
    let read = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        read.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(read.task.trigger_at_ms, None);
    assert_eq!(read.task.repeat_every_seconds, None);
    assert!(store
        .due_draft_ids(T0 + 5_000, None)
        .await
        .unwrap()
        .ids
        .is_empty());
}

/// A failed successor insert rolls the release back, including the cleared schedule and
/// the status transition.
#[tokio::test]
async fn a_failed_scheduled_successor_rolls_back_the_release() {
    let store = HubStore::open_in_memory().unwrap();
    let owner = direct_owner(&store).await;
    let (created, _, _) = store
        .create_draft(
            "atomic".into(),
            scheduled_draft("atomic", T0 + 1_000, true, Some(3_600)),
            owner,
            T0,
        )
        .await
        .unwrap();
    store
        .execute_test_sql(
            "CREATE TRIGGER block_successor BEFORE INSERT ON tasks \
             WHEN NEW.status = 'draft' \
             BEGIN SELECT RAISE(ABORT, 'blocked successor'); END;"
                .into(),
        )
        .await
        .unwrap();
    assert!(store
        .trigger_due_draft(created.id.clone(), T0 + 1_000)
        .await
        .is_err());
    let read = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        read.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(read.task.trigger_at_ms, Some(T0 + 1_000));
    store
        .execute_test_sql("DROP TRIGGER block_successor".into())
        .await
        .unwrap();
    assert!(!store
        .trigger_due_draft(created.id, T0 + 1_000)
        .await
        .unwrap()
        .is_empty());
}

/// Revocation, demotion, takeover and cancellation each clear a standing grant; a later
/// promotion does not restore it.
#[tokio::test]
async fn losing_or_changing_ownership_clears_the_grant() {
    let store = HubStore::open_in_memory().unwrap();
    let owner = direct_owner(&store).await;
    let (created, _, _) = store
        .create_draft(
            "owned".into(),
            scheduled_draft("owned", T0 + 60_000, false, None),
            owner.clone(),
            T0,
        )
        .await
        .unwrap();

    // Demotion clears it atomically and promotion does not bring it back.
    store
        .update_worker_attributes(
            worker(),
            protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Worker),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .get_task(created.id.clone())
            .await
            .unwrap()
            .task
            .trigger_at_ms,
        None
    );
    promote(&store, worker()).await;
    assert_eq!(
        store
            .get_task(created.id.clone())
            .await
            .unwrap()
            .task
            .trigger_at_ms,
        None
    );

    // Re-arm, then take over as another Owner: the schedule does not transfer.
    edit(
        &store,
        "rearm",
        &created.id,
        schedule_update(Some(Some(T0 + 60_000)), None),
        owner.clone(),
    )
    .await
    .unwrap();
    store
        .take_ownership("take".into(), created.id.clone(), Coordinator::Admin, T0)
        .await
        .unwrap();
    assert_eq!(
        store
            .get_task(created.id.clone())
            .await
            .unwrap()
            .task
            .trigger_at_ms,
        None
    );

    // Revocation of the owner clears a fresh grant as well.
    let (fresh, _, _) = store
        .create_draft(
            "revoked".into(),
            scheduled_draft("revoked", T0 + 60_000, false, None),
            owner,
            T0,
        )
        .await
        .unwrap();
    store.revoke_worker(worker(), T0).await.unwrap();
    assert_eq!(
        store.get_task(fresh.id).await.unwrap().task.trigger_at_ms,
        None
    );
}

/// Cancelling the remaining draft of a chain stops recurrence and clears the schedule.
#[tokio::test]
async fn cancelling_a_scheduled_draft_clears_its_grant() {
    let store = HubStore::open_in_memory().unwrap();
    let owner = direct_owner(&store).await;
    let (created, _, _) = store
        .create_draft(
            "stop".into(),
            scheduled_draft("stop", T0 + 60_000, true, Some(3_600)),
            owner,
            T0,
        )
        .await
        .unwrap();
    store
        .cancel_task(
            "cancel".into(),
            created.id.clone(),
            cancel_request(),
            Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let read = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        read.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
    assert_eq!(read.task.trigger_at_ms, None);
    assert_eq!(read.task.repeat_every_seconds, None);
    assert!(store
        .due_draft_ids(T0 + 3_600_000, None)
        .await
        .unwrap()
        .ids
        .is_empty());
}

/// A persistently failing earliest candidate must not starve later due work: each bounded
/// pass resumes after the last candidate it returned instead of restarting from the top.
#[tokio::test]
async fn the_due_scan_resumes_past_failing_candidates_to_healthy_due_work() {
    let store = HubStore::open_in_memory().unwrap();
    let owner = direct_owner(&store).await;
    let mut armed = Vec::new();
    for offset in 0..33i64 {
        let (receipt, _, _) = store
            .create_draft(
                format!("arm-{offset}"),
                scheduled_draft(&format!("due-{offset}"), T0 + offset, false, None),
                owner.clone(),
                T0,
            )
            .await
            .unwrap();
        armed.push(receipt.id);
    }
    let now = T0 + 1_000;
    let first = store.due_draft_ids(now, None).await.unwrap();
    assert_eq!(first.ids, armed[..32]);
    let resume = first
        .resume_after
        .expect("a full page resumes after its last id");
    // The first page's candidates keep failing (their schedules stay armed), so a scan that
    // always restarted from the earliest rows would never reach the healthy one.
    let next = store
        .due_draft_ids(now, Some(resume.clone()))
        .await
        .unwrap();
    assert_eq!(next.ids, vec![armed[32].clone()]);
    assert_eq!(next.resume_after, None, "a short page ends the pass");

    let events = store
        .trigger_due_draft(armed[32].clone(), now)
        .await
        .unwrap();
    assert!(events.iter().any(|event| event.kind == "task.queued"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_and_manual_release_race_for_one_held_repeat() {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let owner = direct_owner(&store).await;
    let dependency = submit(&store, "dep", definition("unfinished")).await;
    let mut draft = scheduled_draft("held", T0, true, None);
    draft
        .dependencies
        .push(protocol::Dependency::finished(dependency.id.clone()));
    let (receipt, _, _) = store
        .create_draft("arm".into(), draft, owner, T0)
        .await
        .unwrap();
    let id = receipt.id;
    let ready = Arc::new(tokio::sync::Barrier::new(2));
    let auto = tokio::spawn({
        let store = store.clone();
        let id = id.clone();
        let ready = ready.clone();
        async move {
            ready.wait().await;
            store.trigger_due_draft(id, T0).await.unwrap()
        }
    });
    ready.wait().await;
    let manual = store
        .trigger_task(
            "manual".into(),
            id.clone(),
            protocol::TriggerTaskRequest {},
            Coordinator::Admin,
            T0,
        )
        .await;
    let events = auto.await.unwrap();
    match manual {
        Ok((receipt, _, _)) => {
            assert!(events.is_empty());
            assert!(receipt.next_draft_id.is_some());
        }
        Err(StoreError::InvalidTransition) => assert_eq!(
            events.iter().filter(|e| e.kind == "task.created").count(),
            1
        ),
        _ => panic!("unexpected manual trigger outcome"),
    }
    let page = store.list_tasks(list_limit(4)).await.unwrap();
    assert_eq!(page.total_tasks, 3);
    let next = page
        .tasks
        .iter()
        .find(|task| task.state.as_str() == "draft")
        .unwrap();
    assert_eq!(next.trigger_at_ms, None);
    assert_eq!(
        next.dependencies,
        vec![protocol::Dependency::finished(dependency.id)]
    );
    assert_eq!(store.get_task(id).await.unwrap().state.as_str(), "held");
}

#[tokio::test]
async fn edits_fence_an_already_selected_candidate() {
    let store = HubStore::open_in_memory().unwrap();
    let owner = direct_owner(&store).await;
    let (receipt, _, _) = store
        .create_draft(
            "arm".into(),
            scheduled_draft("later", T0, true, Some(60)),
            owner.clone(),
            T0,
        )
        .await
        .unwrap();
    let id = store
        .due_draft_ids(T0, None)
        .await
        .unwrap()
        .ids
        .pop()
        .unwrap();
    assert_eq!(receipt.id, id);
    edit(
        &store,
        "later",
        &id,
        schedule_update(Some(Some(T0 + 1000)), None),
        owner.clone(),
    )
    .await
    .unwrap();
    assert!(store
        .trigger_due_draft(id.clone(), T0)
        .await
        .unwrap()
        .is_empty());
    let change = PendingTaskUpdate {
        title: Some("new work".into()),
        ..Default::default()
    };
    edit(&store, "changed", &id, change, Coordinator::Admin)
        .await
        .unwrap();
    assert!(store
        .trigger_due_draft(id.clone(), T0 + 1000)
        .await
        .unwrap()
        .is_empty());
    let draft = store.get_task(id.clone()).await.unwrap();
    assert_eq!(draft.task.trigger_at_ms, None);
    assert_eq!(draft.task.repeat_every_seconds, None);
    assert!(edit(
        &store,
        "invalid",
        &id,
        schedule_update(None, Some(Some(60))),
        owner
    )
    .await
    .is_err());
}
