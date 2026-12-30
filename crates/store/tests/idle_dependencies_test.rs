//! Round-aware dependencies: durable idle satisfaction, monotonicity, and promotion.

use std::sync::Arc;

use protocol::{
    Dependency, DependencyCondition, LifecycleEvent, RoundEndReason, TaskStatus, WorkerId,
};
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::rounds::{begin_first, cancel_request, report, settle_idle};
use common::task::{claim, definition, manual_definition, submit};
use common::worker::{connect, enrolled, other, pair_as, OTHER};
use common::T0;

async fn claim_as(store: &HubStore, worker: WorkerId, task_id: &protocol::TaskId) {
    store
        .claim_task(worker, claim(task_id), T0)
        .await
        .expect("claim succeeds");
}

#[tokio::test]
async fn status_only_idle_does_not_satisfy_but_a_durable_idle_round_does() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;

    // A manual startup rejection leaves the Task `idle` with zero Rounds.
    let rejected_prereq = submit(&store, "rejected-prereq", manual_definition("Rejected")).await;
    let rejected_dependent = submit(&store, "rejected-dependent", {
        let mut def = definition("Rejected dependent");
        def.dependencies = vec![Dependency::idle(rejected_prereq.clone())];
        def
    })
    .await;
    assert_eq!(
        store
            .get_task(rejected_dependent.clone())
            .await
            .unwrap()
            .status,
        TaskStatus::Held
    );
    claim_as(&store, worker.clone(), &rejected_prereq).await;
    store
        .report_lifecycle(
            worker.clone(),
            rejected_prereq.clone(),
            report(1, T0 + 1, LifecycleEvent::Rejected { request_id: None }),
            T0 + 1,
        )
        .await
        .unwrap();
    let idle_without_round = store.get_task(rejected_prereq.clone()).await.unwrap();
    assert_eq!(idle_without_round.status, TaskStatus::Idle);
    assert_eq!(idle_without_round.rounds.observed, 0);
    let still_held = store.get_task(rejected_dependent.clone()).await.unwrap();
    assert_eq!(
        still_held.status,
        TaskStatus::Held,
        "Task status alone must not satisfy an idle dependency"
    );
    assert_eq!(
        still_held.blocked_by[0].condition,
        DependencyCondition::Idle
    );
    assert_eq!(still_held.blocked_by[0].status, TaskStatus::Idle);
    // Ending this Task later releases the Slot; the earlier observation stays pinned.
    store
        .report_lifecycle(
            worker.clone(),
            rejected_prereq,
            report(2, T0 + 1, LifecycleEvent::Finish),
            T0 + 1,
        )
        .await
        .unwrap();

    // A genuine Round settled with reason idle promotes its dependent.
    let prereq = submit(&store, "prereq", manual_definition("Prereq")).await;
    let dependent = submit(&store, "dependent", {
        let mut def = definition("Dependent");
        def.dependencies = vec![Dependency::idle(prereq.clone())];
        def
    })
    .await;
    assert_eq!(
        store.get_task(dependent.clone()).await.unwrap().status,
        TaskStatus::Held
    );
    claim_as(&store, worker.clone(), &prereq).await;
    store
        .report_lifecycle(worker.clone(), prereq.clone(), begin_first(T0 + 2), T0 + 2)
        .await
        .unwrap();
    let (_, events) = store
        .report_lifecycle(
            worker.clone(),
            prereq.clone(),
            settle_idle(2, 1, T0 + 3),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(prereq).await.unwrap().status,
        TaskStatus::Idle
    );
    let promoted = store.get_task(dependent.clone()).await.unwrap();
    assert_eq!(promoted.status, TaskStatus::Queued);
    assert!(promoted.blocked_by.is_empty());
    assert!(
        events.iter().any(|event| {
            event.kind == "task.queued" && event.payload["taskId"] == dependent.as_str()
        }),
        "promotion publishes the existing queued event: {events:?}"
    );
}

#[tokio::test]
async fn idle_satisfaction_is_monotonic_across_rounds_and_cancellation() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;

    let prereq = submit(&store, "prereq", manual_definition("Prereq")).await;
    let dependent = submit(&store, "dependent", {
        let mut def = definition("Dependent");
        def.dependencies = vec![Dependency::idle(prereq.clone())];
        def
    })
    .await;
    claim_as(&store, worker.clone(), &prereq).await;
    store
        .report_lifecycle(worker.clone(), prereq.clone(), begin_first(T0 + 1), T0 + 1)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            prereq.clone(),
            settle_idle(2, 1, T0 + 2),
            T0 + 2,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(dependent.clone()).await.unwrap().status,
        TaskStatus::Queued
    );

    // A later Round in the same Task does not unsatisfy the already-idle dependency.
    store
        .report_lifecycle(
            worker.clone(),
            prereq.clone(),
            report(
                3,
                T0 + 3,
                LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("req_2".into()),
                },
            ),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(prereq.clone()).await.unwrap().status,
        TaskStatus::Running
    );
    assert_eq!(
        store.get_task(dependent.clone()).await.unwrap().status,
        TaskStatus::Queued
    );

    // Cancelling the prerequisite after its durable idle Round keeps satisfaction true.
    store
        .cancel_task(
            "cancel-idle".into(),
            prereq.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
            T0 + 4,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(prereq.clone()).await.unwrap().status,
        TaskStatus::Cancelled
    );
    assert_eq!(
        store.get_task(dependent).await.unwrap().status,
        TaskStatus::Queued
    );
    let later = submit(&store, "later", {
        let mut def = definition("Later");
        def.dependencies = vec![Dependency::idle(prereq.clone())];
        def
    })
    .await;
    assert_eq!(
        store.get_task(later).await.unwrap().status,
        TaskStatus::Queued,
        "the durable idle Round remains satisfied after cancellation"
    );
    // Drain the cancelled claim so the same Worker and Slot may claim another Task.
    store
        .report_lifecycle(
            worker.clone(),
            prereq.clone(),
            settle_idle(4, 2, T0 + 5),
            T0 + 5,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            prereq,
            report(5, T0 + 6, LifecycleEvent::Finish),
            T0 + 6,
        )
        .await
        .unwrap();

    // A finished prerequisite satisfies both conditions.
    let finished = submit(&store, "finished", manual_definition("Finished")).await;
    let idle_dep = submit(&store, "idle-dep", {
        let mut def = definition("Idle dependent");
        def.dependencies = vec![Dependency::idle(finished.clone())];
        def
    })
    .await;
    let finished_dep = submit(&store, "finished-dep", {
        let mut def = definition("Finished dependent");
        def.dependencies = vec![Dependency::finished(finished.clone())];
        def
    })
    .await;
    assert_eq!(
        store.get_task(idle_dep.clone()).await.unwrap().status,
        TaskStatus::Held
    );
    assert_eq!(
        store.get_task(finished_dep.clone()).await.unwrap().status,
        TaskStatus::Held
    );
    claim_as(&store, worker.clone(), &finished).await;
    store
        .report_lifecycle(
            worker,
            finished.clone(),
            report(1, T0 + 7, LifecycleEvent::Finish),
            T0 + 7,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(finished).await.unwrap().status,
        TaskStatus::Finished
    );
    for dependent in [idle_dep, finished_dep] {
        assert_eq!(
            store.get_task(dependent).await.unwrap().status,
            TaskStatus::Queued
        );
    }
}

#[tokio::test]
async fn cancelled_or_idle_prerequisites_do_not_satisfy_finished_condition() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;

    let cancelled = submit(&store, "cancelled", manual_definition("Cancelled")).await;
    let cancelled_dep = submit(&store, "cancelled-dep", {
        let mut def = definition("Idle on cancelled");
        def.dependencies = vec![Dependency::idle(cancelled.clone())];
        def
    })
    .await;
    store
        .cancel_task(
            "cancel".into(),
            cancelled.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    let held = store.get_task(cancelled_dep).await.unwrap();
    assert_eq!(held.status, TaskStatus::Held);
    assert_eq!(held.blocked_by[0].status, TaskStatus::Cancelled);
    assert_eq!(held.blocked_by[0].condition, DependencyCondition::Idle);

    // An idle prerequisite satisfies `idle` but not `finished`.
    let idle = submit(&store, "idle", manual_definition("Idle")).await;
    let idle_condition = submit(&store, "idle-condition", {
        let mut def = definition("Idle condition");
        def.dependencies = vec![Dependency::idle(idle.clone())];
        def
    })
    .await;
    let finished_condition = submit(&store, "finished-condition", {
        let mut def = definition("Finished condition");
        def.dependencies = vec![Dependency::finished(idle.clone())];
        def
    })
    .await;
    claim_as(&store, worker.clone(), &idle).await;
    store
        .report_lifecycle(worker.clone(), idle.clone(), begin_first(T0 + 2), T0 + 2)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            idle.clone(),
            settle_idle(2, 1, T0 + 3),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(idle_condition).await.unwrap().status,
        TaskStatus::Queued
    );
    let held = store.get_task(finished_condition.clone()).await.unwrap();
    assert_eq!(held.status, TaskStatus::Held);
    assert_eq!(held.blocked_by[0].condition, DependencyCondition::Finished);
    assert_eq!(held.blocked_by[0].status, TaskStatus::Idle);

    // Finish later satisfies the finished condition as well.
    store
        .report_lifecycle(
            worker,
            idle,
            report(3, T0 + 4, LifecycleEvent::Finish),
            T0 + 4,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(finished_condition).await.unwrap().status,
        TaskStatus::Queued
    );
}

#[tokio::test]
async fn a_late_idle_settlement_after_cancellation_does_not_satisfy_dependents() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;

    let prereq = submit(&store, "prereq", manual_definition("Prereq")).await;
    let existing = submit(&store, "existing", {
        let mut def = definition("Existing dependent");
        def.dependencies = vec![Dependency::idle(prereq.clone())];
        def
    })
    .await;
    assert_eq!(
        store.get_task(existing.clone()).await.unwrap().status,
        TaskStatus::Held
    );
    claim_as(&store, worker.clone(), &prereq).await;
    store
        .report_lifecycle(worker.clone(), prereq.clone(), begin_first(T0 + 1), T0 + 1)
        .await
        .unwrap();

    // Cancel while Round 1 is open and no durable idle Round exists yet.
    store
        .cancel_task(
            "cancel-open".into(),
            prereq.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
            T0 + 2,
        )
        .await
        .unwrap();

    // The late Worker report claims reason=idle. It still drains the open Round, but the
    // cancellation was durable first, so it must not satisfy the idle dependency.
    let (_, events) = store
        .report_lifecycle(
            worker.clone(),
            prereq.clone(),
            settle_idle(2, 1, T0 + 3),
            T0 + 3,
        )
        .await
        .unwrap();
    assert!(
        !events.iter().any(|event| event.kind == "task.queued"),
        "a late idle settlement must not publish a promotion: {events:?}"
    );
    let round = store.task_round(prereq.clone(), 1).await.unwrap();
    assert_eq!(round.summary.reason, Some(RoundEndReason::Cancelled));

    let held = store.get_task(existing.clone()).await.unwrap();
    assert_eq!(held.status, TaskStatus::Held);
    assert_eq!(held.blocked_by.len(), 1);
    assert_eq!(held.blocked_by[0].task_id, prereq);
    assert_eq!(held.blocked_by[0].status, TaskStatus::Cancelled);
    assert_eq!(held.blocked_by[0].condition, DependencyCondition::Idle);

    // A dependent evaluated later from the same durable facts is held as well.
    let later = submit(&store, "later", {
        let mut def = definition("Later dependent");
        def.dependencies = vec![Dependency::idle(prereq.clone())];
        def
    })
    .await;
    let later_held = store.get_task(later.clone()).await.unwrap();
    assert_eq!(later_held.status, TaskStatus::Held);
    assert_eq!(later_held.blocked_by[0].status, TaskStatus::Cancelled);
    assert_eq!(
        later_held.blocked_by[0].condition,
        DependencyCondition::Idle
    );

    // Finish drains the cancelled claim; neither dependent becomes satisfiable.
    store
        .report_lifecycle(
            worker,
            prereq.clone(),
            report(3, T0 + 4, LifecycleEvent::Finish),
            T0 + 4,
        )
        .await
        .unwrap();
    for dependent in [existing, later] {
        assert_eq!(
            store.get_task(dependent).await.unwrap().status,
            TaskStatus::Held
        );
    }
}

#[tokio::test]
async fn a_late_idle_settlement_drains_a_cancelled_non_manual_task() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let prereq = submit(&store, "auto-prereq", definition("Automatic prereq")).await;
    claim_as(&store, worker.clone(), &prereq).await;
    store
        .report_lifecycle(worker.clone(), prereq.clone(), begin_first(T0 + 1), T0 + 1)
        .await
        .unwrap();
    store
        .cancel_task(
            "cancel-auto".into(),
            prereq.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
            T0 + 2,
        )
        .await
        .unwrap();

    // A non-manual Task previously rejected this late idle settlement and stranded the
    // open Round behind an unacceptable report. It now drains as a cancelled Round.
    store
        .report_lifecycle(
            worker.clone(),
            prereq.clone(),
            settle_idle(2, 1, T0 + 3),
            T0 + 3,
        )
        .await
        .unwrap();
    let round = store.task_round(prereq.clone(), 1).await.unwrap();
    assert_eq!(round.summary.reason, Some(RoundEndReason::Cancelled));
    store
        .report_lifecycle(
            worker,
            prereq.clone(),
            report(3, T0 + 4, LifecycleEvent::Finish),
            T0 + 4,
        )
        .await
        .unwrap();
    let done = store.get_task(prereq).await.unwrap();
    assert_eq!(done.status, TaskStatus::Cancelled);
    assert_eq!(done.claim_released_at_ms, Some(T0 + 4));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_idle_settlements_promote_a_dependent_exactly_once() {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let (worker_a, _) = enrolled(&store).await;
    let (worker_b, _) = pair_as(&store, OTHER).await;
    connect(&store, &worker_b, &[]).await;
    assert_eq!(worker_b, other());

    let a = submit(&store, "a", manual_definition("A")).await;
    let b = submit(&store, "b", manual_definition("B")).await;
    let dependent = submit(&store, "dependent", {
        let mut def = definition("Dependent");
        def.dependencies = vec![Dependency::idle(a.clone()), Dependency::idle(b.clone())];
        def
    })
    .await;
    assert_eq!(
        store.get_task(dependent.clone()).await.unwrap().status,
        TaskStatus::Held
    );
    claim_as(&store, worker_a.clone(), &a).await;
    claim_as(&store, worker_b.clone(), &b).await;
    for (worker, task) in [(&worker_a, &a), (&worker_b, &b)] {
        store
            .report_lifecycle(worker.clone(), task.clone(), begin_first(T0 + 1), T0 + 1)
            .await
            .unwrap();
    }

    let store_a = store.clone();
    let worker_a2 = worker_a.clone();
    let a2 = a.clone();
    let settle_a = tokio::spawn(async move {
        store_a
            .report_lifecycle(worker_a2, a2, settle_idle(2, 1, T0 + 2), T0 + 2)
            .await
            .unwrap()
            .1
    });
    let store_b = store.clone();
    let worker_b2 = worker_b.clone();
    let b2 = b.clone();
    let settle_b = tokio::spawn(async move {
        store_b
            .report_lifecycle(worker_b2, b2, settle_idle(2, 1, T0 + 2), T0 + 2)
            .await
            .unwrap()
            .1
    });
    let (events_a, events_b) = tokio::join!(settle_a, settle_b);
    let events_a = events_a.unwrap();
    let events_b = events_b.unwrap();
    let promotions = events_a
        .iter()
        .chain(events_b.iter())
        .filter(|event| {
            event.kind == "task.queued" && event.payload["taskId"] == dependent.as_str()
        })
        .count();
    assert_eq!(promotions, 1, "exactly one promotion event commits");
    let promoted = store.get_task(dependent).await.unwrap();
    assert_eq!(promoted.status, TaskStatus::Queued);
    assert!(promoted.blocked_by.is_empty());
}

#[tokio::test]
async fn a_failed_prerequisite_keeps_earlier_idle_satisfaction_but_blocks_finished_dependents() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;

    let prereq = submit(&store, "prereq", manual_definition("Prereq")).await;
    let idle_dep = submit(&store, "idle-dep", {
        let mut def = definition("Idle dependent");
        def.dependencies = vec![Dependency::idle(prereq.clone())];
        def
    })
    .await;
    let finished_dep = submit(&store, "finished-dep", {
        let mut def = definition("Finished dependent");
        def.dependencies = vec![Dependency::finished(prereq.clone())];
        def
    })
    .await;
    claim_as(&store, worker.clone(), &prereq).await;
    store
        .report_lifecycle(worker.clone(), prereq.clone(), begin_first(T0 + 1), T0 + 1)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            prereq.clone(),
            settle_idle(2, 1, T0 + 2),
            T0 + 2,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(idle_dep.clone()).await.unwrap().status,
        TaskStatus::Queued
    );
    assert_eq!(
        store.get_task(finished_dep.clone()).await.unwrap().status,
        TaskStatus::Held
    );

    // A later Round can fail; the earlier durable idle Round still satisfies `idle`.
    store
        .report_lifecycle(
            worker.clone(),
            prereq.clone(),
            report(
                3,
                T0 + 3,
                LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("req_2".into()),
                },
            ),
            T0 + 3,
        )
        .await
        .unwrap();
    let (_, failed_events) = store
        .report_lifecycle(
            worker.clone(),
            prereq.clone(),
            report(
                4,
                T0 + 4,
                LifecycleEvent::Settle {
                    round_number: 2,
                    reason: RoundEndReason::Terminated,
                },
            ),
            T0 + 4,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(prereq.clone()).await.unwrap().status,
        TaskStatus::Failed
    );
    assert!(!failed_events
        .iter()
        .any(|event| event.kind == "task.queued"));
    assert_eq!(
        store.get_task(idle_dep.clone()).await.unwrap().status,
        TaskStatus::Queued
    );
    let finished_held = store.get_task(finished_dep.clone()).await.unwrap();
    assert_eq!(finished_held.status, TaskStatus::Held);
    assert_eq!(finished_held.blocked_by[0].status, TaskStatus::Failed);
    assert_eq!(
        finished_held.blocked_by[0].condition,
        DependencyCondition::Finished
    );

    // New dependents evaluated after failure use the same durable facts.
    let late_idle = submit(&store, "late-idle", {
        let mut def = definition("Late idle dependent");
        def.dependencies = vec![Dependency::idle(prereq.clone())];
        def
    })
    .await;
    let late_finished = submit(&store, "late-finished", {
        let mut def = definition("Late finished dependent");
        def.dependencies = vec![Dependency::finished(prereq.clone())];
        def
    })
    .await;
    assert_eq!(
        store.get_task(late_idle).await.unwrap().status,
        TaskStatus::Queued
    );
    let late_finished = store.get_task(late_finished).await.unwrap();
    assert_eq!(late_finished.status, TaskStatus::Held);
    assert_eq!(late_finished.blocked_by[0].status, TaskStatus::Failed);

    // Finish drains the failed claim without changing either dependency outcome.
    store
        .report_lifecycle(
            worker,
            prereq.clone(),
            report(5, T0 + 5, LifecycleEvent::Finish),
            T0 + 5,
        )
        .await
        .unwrap();
    let drained = store.get_task(prereq).await.unwrap();
    assert_eq!(drained.status, TaskStatus::Failed);
    assert_eq!(drained.claim_released_at_ms, Some(T0 + 5));
    assert_eq!(
        store.get_task(idle_dep).await.unwrap().status,
        TaskStatus::Queued
    );
    assert_eq!(
        store.get_task(finished_dep).await.unwrap().status,
        TaskStatus::Held
    );
}
