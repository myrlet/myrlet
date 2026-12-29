use super::*;

#[tokio::test]
async fn close_drains_accepted_work_and_never_returns_to_idle() {
    let store = enrolled_store().await;
    let id = running(&store, "drain").await;
    accept_report(&store, &id, settle_idle(2, 1, T0)).await;
    // Close latches while idle. Previously accepted work may still begin, and the
    // Task stays closing.
    accept_report(&store, &id, closing(3, T0)).await;
    accept_report(&store, &id, begin(4, 2, Some("req-drain"), T0)).await;
    let detail = store.get_task(id.clone()).await.unwrap();
    assert_eq!(detail.status, TaskStatus::Closing);
    accept_report(&store, &id, settle_event(5, 2, RoundEndReason::Closed, T0)).await;
    assert_eq!(
        store.get_task(id.clone()).await.unwrap().status,
        TaskStatus::Closing,
        "a Close drain never exposes idle"
    );
    accept_report(&store, &id, finish_at(6, T0)).await;
    assert_eq!(
        store.get_task(id).await.unwrap().status,
        TaskStatus::Finished
    );
}

#[tokio::test]
async fn a_closing_task_settlement_records_its_own_hub_receipt_time() {
    let store = enrolled_store().await;
    let id = running(&store, "closing-receipt").await;
    accept_report(&store, &id, closing(2, T0 + 10)).await;
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(3, 1, RoundEndReason::Closed, T0 + 20),
            T0 + 1_000,
        )
        .await
        .unwrap();

    // The Worker-observed boundary and the Hub receipt time stay distinct, and the
    // closing settle path still records a fresh Hub-owned timestamp without refreshing
    // the Task row.
    let round = store.task_round(id.clone(), 1).await.unwrap().summary;
    assert_eq!(round.ended_at_ms, Some(T0 + 20));
    assert_eq!(round.settled_received_at_ms, Some(T0 + 1_000));
    let task = store.get_task(id).await.unwrap();
    assert_eq!(task.updated_at_ms, T0 + 10);
    assert_eq!(task.rounds.settled, 1);
    assert_eq!(task.rounds.settled_received_at_ms, Some(T0 + 1_000));
}

#[tokio::test]
async fn finish_requires_no_open_round_even_after_cancellation_and_keeps_the_claim() {
    let store = enrolled_store().await;
    let id = running(&store, "protected").await;
    let outcome = store
        .cancel_task(
            "cancel".into(),
            id.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(outcome.0.status, TaskStatus::Cancelled);
    // Cancellation keeps the protective claim, so the Slot stays busy.
    let detail = store.get_task(id.clone()).await.unwrap();
    assert_eq!(detail.status, TaskStatus::Cancelled);
    assert_eq!(detail.claim_released_at_ms, None);
    // No new input can be accepted after cancellation.
    let begin_after = store
        .report_lifecycle(worker(), id.clone(), begin(2, 2, None, T0), T0)
        .await;
    assert!(matches!(begin_after, Err(StoreError::InvalidTransition)));
    // An open Round must settle first, even for a cancelled Task.
    let early_finish = store
        .report_lifecycle(worker(), id.clone(), finish_at(2, T0), T0)
        .await;
    assert!(matches!(early_finish, Err(StoreError::InvalidTransition)));
    // The ordered settle drains after cancellation without rewriting the status.
    accept_report(
        &store,
        &id,
        settle_event(2, 1, RoundEndReason::Cancelled, T0),
    )
    .await;
    assert_eq!(
        store.get_task(id.clone()).await.unwrap().status,
        TaskStatus::Cancelled
    );
    accept_report(&store, &id, finish_at(3, T0)).await;
    let after = store.get_task(id).await.unwrap();
    assert_eq!(after.status, TaskStatus::Cancelled);
    assert_eq!(
        after.claim_released_at_ms,
        Some(T0),
        "Finish releases the Slot"
    );
}

#[tokio::test]
async fn a_cancelled_claim_still_blocks_its_slot_until_finish() {
    let store = enrolled_store().await;
    let id = running(&store, "holding").await;
    store
        .cancel_task(
            "c".into(),
            id.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .list_workers(Default::default(), Default::default())
            .await
            .unwrap()[0]
            .active_tasks,
        1
    );
    // A Closing signal may already have been durably queued when cancellation won.
    accept_report(&store, &id, closing(2, T0)).await;
    let other = submit(&store, "other", definition("other")).await;
    let refused = store.claim_task(worker(), claim(&other.id), T0).await;
    assert!(
        matches!(refused, Err(StoreError::SlotOccupied)),
        "a protective claim retains its Slot: {refused:?}"
    );
    assert_eq!(
        store.get_task(other.id).await.unwrap().status,
        TaskStatus::Queued
    );
}
