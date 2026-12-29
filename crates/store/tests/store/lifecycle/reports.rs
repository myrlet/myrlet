use super::*;

#[tokio::test]
async fn lifecycle_reports_are_ordered_idempotent_and_conflict_checked() {
    let store = enrolled_store().await;
    let id = running(&store, "ordered").await;

    // An exact retry of the accepted sequence (same digest) is a duplicate, not a reapply.
    let retry = store
        .report_lifecycle(worker(), id.clone(), begin_first(T0), T0)
        .await
        .unwrap()
        .0;
    assert!(retry.duplicate);
    assert_eq!(retry.seq, 1);

    // A gap is refused, and so is a stale report carrying different content at the same seq.
    let gap = store
        .report_lifecycle(worker(), id.clone(), closing(3, T0), T0)
        .await;
    assert!(matches!(gap, Err(StoreError::LifecycleGap)));
    let conflict = store
        .report_lifecycle(
            worker(),
            id.clone(),
            report(1, T0, LifecycleEvent::Closing),
            T0,
        )
        .await;
    assert!(matches!(conflict, Err(StoreError::StaleWrite)));
    // A genuinely stale (lower) sequence is refused once a later one is accepted.
    accept_report(&store, &id, settle_idle(2, 1, T0)).await;
    let stale = store
        .report_lifecycle(worker(), id, begin_first(T0), T0)
        .await;
    assert!(matches!(stale, Err(StoreError::StaleWrite)));
}

#[tokio::test]
async fn a_lost_finish_ack_is_recoverable_after_the_claim_is_released() {
    let store = enrolled_store().await;
    let record = submit(&store, "lost-ack", definition("lost")).await;
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    let finish = finish_at(1, T0);
    let (first, events, notifications) = store
        .report_lifecycle_notified(worker(), record.id.clone(), finish.clone(), T0)
        .await
        .unwrap();
    assert!(!first.duplicate);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, store::tasks::EVENT_TASK_FINISHED);
    assert_eq!(notifications.len(), 1);
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(detail.status, TaskStatus::Finished);
    assert_eq!(detail.claim_released_at_ms, Some(T0));

    // The ACK was lost: replaying the exact same report must still succeed as a duplicate and
    // must not attempt a second transition or leak the Slot's fate.
    let (replay, events, notifications) = store
        .report_lifecycle_notified(worker(), record.id.clone(), finish, T0)
        .await
        .unwrap();
    assert!(replay.duplicate);
    assert!(events.is_empty());
    assert!(notifications.is_empty());
    // A different report on the released claim is refused.
    let extra = store
        .report_lifecycle(worker(), record.id, closing(2, T0), T0)
        .await;
    assert!(matches!(extra, Err(StoreError::InvalidTransition)));
}

#[tokio::test]
async fn rejected_idle_input_creates_no_round_and_returns_to_idle() {
    let store = enrolled_store().await;
    let id = running(&store, "no-start").await;
    // Settle Round 1 idle, then accept an idle input that the driver rejects.
    accept_report(&store, &id, settle_idle(2, 1, T0)).await;
    // Rejected input stays idle and opens no Round. Acceptance itself is a control
    // outcome, not a lifecycle status.
    accept_report(&store, &id, rejected(3, Some("req-1"), T0)).await;
    let detail = store.get_task(id.clone()).await.unwrap();
    assert_eq!(detail.status, TaskStatus::Idle);
    assert_eq!(detail.last_rejected_request_id.as_deref(), Some("req-1"));
    let rounds = store.task_rounds(id, None, 20).await.unwrap();
    assert_eq!(rounds.rounds.len(), 1, "rejected input opens no Round");
}

#[tokio::test]
async fn a_second_round_requires_an_accepted_idle_start() {
    let store = enrolled_store().await;
    let id = running(&store, "second-round").await;
    accept_report(&store, &id, settle_idle(2, 1, T0)).await;

    // A later Round begins directly from idle and must name the accepted input.
    let direct = store
        .report_lifecycle(worker(), id.clone(), begin(3, 2, None, T0), T0)
        .await;
    assert!(matches!(direct, Err(StoreError::InvalidTransition)));
    accept_report(&store, &id, begin(3, 2, Some("req-2"), T0)).await;
    let detail = store.get_task(id.clone()).await.unwrap();
    assert_eq!(detail.status, TaskStatus::Running);
    let round = store.task_round(id.clone(), 2).await.unwrap();
    assert_eq!(round.summary.request_id.as_deref(), Some("req-2"));
    // A duplicate Begin for an already open Round is refused by the numbering rule.
    let overlap = store
        .report_lifecycle(worker(), id, begin(4, 2, None, T0), T0)
        .await;
    assert!(matches!(overlap, Err(StoreError::InvalidTransition)));
}

#[tokio::test]
async fn zero_round_idle_task_begins_round_one_with_accepted_idle_input() {
    let store = enrolled_store().await;
    let task = submit(&store, "idle-zero-round", manual_definition("idle-zero")).await;
    store
        .claim_task(worker(), claim(&task.id), T0)
        .await
        .unwrap();
    // A manual startup rejection leaves the Task Idle with zero Rounds.
    accept_report(&store, &task.id, rejected(1, None, T0 + 1)).await;
    let idle = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(idle.status, TaskStatus::Idle);
    assert_eq!(idle.rounds.observed, 0);

    // Round 1 from a zero-Round Idle Task requires the accepted idle request id.
    let missing = store
        .report_lifecycle(worker(), task.id.clone(), begin(2, 1, None, T0 + 2), T0 + 2)
        .await;
    assert!(matches!(missing, Err(StoreError::InvalidTransition)));
    accept_report(&store, &task.id, begin(2, 1, Some("req-first"), T0 + 2)).await;
    let running = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(running.status, TaskStatus::Running);
    let round = store.task_round(task.id, 1).await.unwrap();
    assert_eq!(round.summary.request_id.as_deref(), Some("req-first"));
}
