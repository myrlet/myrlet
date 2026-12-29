use super::*;

#[tokio::test]
async fn close_before_queued_idle_append_begin_drains_to_finish() {
    let store = enrolled_store().await;
    let task = submit(
        &store,
        "close-before-begin",
        manual_definition("close-before-begin"),
    )
    .await;
    store
        .claim_task(worker(), claim(&task.id), T0)
        .await
        .unwrap();
    // A manual startup rejection leaves the Task Idle with zero Rounds; the accepted idle
    // Append's Begin is then still queued when Close is latched.
    accept_report(&store, &task.id, rejected(1, None, T0 + 1)).await;
    accept_report(&store, &task.id, closing(2, T0 + 2)).await;
    assert_eq!(
        store.get_task(task.id.clone()).await.unwrap().status,
        TaskStatus::Closing
    );

    accept_report(&store, &task.id, begin(3, 1, Some("req-queued"), T0 + 3)).await;
    let draining = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(
        draining.status,
        TaskStatus::Closing,
        "draining Begin must not change the Closing status"
    );
    let round = store.task_round(task.id.clone(), 1).await.unwrap();
    assert_eq!(round.summary.request_id.as_deref(), Some("req-queued"));

    accept_report(
        &store,
        &task.id,
        settle_event(4, 1, RoundEndReason::Closed, T0 + 4),
    )
    .await;
    assert_eq!(
        store.get_task(task.id.clone()).await.unwrap().status,
        TaskStatus::Closing
    );
    accept_report(&store, &task.id, finish_at(5, T0 + 5)).await;
    let finished = store.get_task(task.id).await.unwrap();
    assert_eq!(finished.status, TaskStatus::Finished);
    assert_eq!(finished.claim_released_at_ms, Some(T0 + 5));
}

#[tokio::test]
async fn cancel_before_queued_idle_append_begin_drains_and_preserves_cancellation() {
    let store = enrolled_store().await;
    let task = submit(
        &store,
        "cancel-before-begin",
        manual_definition("cancel-before-begin"),
    )
    .await;
    store
        .claim_task(worker(), claim(&task.id), T0)
        .await
        .unwrap();
    accept_report(&store, &task.id, rejected(1, None, T0 + 1)).await;
    store
        .cancel_task(
            "cancel-queued-begin".into(),
            task.id.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
            T0 + 2,
        )
        .await
        .unwrap();
    let cancelled = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(cancelled.status, TaskStatus::Cancelled);
    assert_eq!(cancelled.claim_released_at_ms, None);

    // The Begin was already queued locally before Hub cancellation committed.
    accept_report(&store, &task.id, begin(2, 1, Some("req-cancelled"), T0 + 3)).await;
    let draining = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(
        draining.status,
        TaskStatus::Cancelled,
        "draining Begin must preserve cancellation"
    );
    let round = store.task_round(task.id.clone(), 1).await.unwrap();
    assert_eq!(round.summary.request_id.as_deref(), Some("req-cancelled"));

    accept_report(&store, &task.id, settle_idle(3, 1, T0 + 4)).await;
    let round = store.task_round(task.id.clone(), 1).await.unwrap();
    assert_eq!(round.summary.reason, Some(RoundEndReason::Cancelled));
    accept_report(&store, &task.id, finish_at(4, T0 + 5)).await;
    let done = store.get_task(task.id).await.unwrap();
    assert_eq!(done.status, TaskStatus::Cancelled);
    assert_eq!(done.claim_released_at_ms, Some(T0 + 5));

    // The released claim frees the Slot for another Task.
    let next = submit(&store, "after-cancel", definition("after-cancel")).await;
    store
        .claim_task(worker(), claim(&next.id), T0 + 6)
        .await
        .unwrap();
}

#[tokio::test]
async fn draining_tasks_accept_startup_first_begin_without_request_id() {
    let store = enrolled_store().await;

    let closing_task = submit(
        &store,
        "close-startup-begin",
        manual_definition("close-startup-begin"),
    )
    .await;
    store
        .claim_task(worker(), claim(&closing_task.id), T0)
        .await
        .unwrap();
    accept_report(&store, &closing_task.id, closing(1, T0 + 1)).await;
    accept_report(&store, &closing_task.id, begin(2, 1, None, T0 + 2)).await;
    assert_eq!(
        store
            .get_task(closing_task.id.clone())
            .await
            .unwrap()
            .status,
        TaskStatus::Closing
    );
    accept_report(
        &store,
        &closing_task.id,
        settle_event(3, 1, RoundEndReason::Closed, T0 + 3),
    )
    .await;
    accept_report(&store, &closing_task.id, finish_at(4, T0 + 4)).await;
    let done = store.get_task(closing_task.id).await.unwrap();
    assert_eq!(done.status, TaskStatus::Finished);
    assert_eq!(done.claim_released_at_ms, Some(T0 + 4));

    let cancelled = submit(
        &store,
        "cancel-startup-begin",
        manual_definition("cancel-startup-begin"),
    )
    .await;
    store
        .claim_task(worker(), claim(&cancelled.id), T0 + 10)
        .await
        .unwrap();
    store
        .cancel_task(
            "cancel-startup-begin".into(),
            cancelled.id.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
            T0 + 11,
        )
        .await
        .unwrap();
    accept_report(&store, &cancelled.id, begin(1, 1, None, T0 + 12)).await;
    assert_eq!(
        store.get_task(cancelled.id.clone()).await.unwrap().status,
        TaskStatus::Cancelled
    );
    accept_report(
        &store,
        &cancelled.id,
        settle_event(2, 1, RoundEndReason::Closed, T0 + 13),
    )
    .await;
    accept_report(&store, &cancelled.id, finish_at(3, T0 + 14)).await;
    let done = store.get_task(cancelled.id).await.unwrap();
    assert_eq!(done.status, TaskStatus::Cancelled);
    assert_eq!(done.claim_released_at_ms, Some(T0 + 14));
}
