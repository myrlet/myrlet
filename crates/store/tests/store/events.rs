//! Committed event streams, cancellation reports, and idempotent replies.

use crate::support::*;

#[tokio::test]
async fn a_mutation_returns_every_event_its_transaction_committed_after_commit() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;

    // Creation of a ready Task commits both `task.created` and `task.queued`.
    let (root, events, replay) = store
        .create_task(
            "multi".into(),
            definition("root"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    assert!(!replay);
    let kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(kinds, ["task.created", "task.queued"]);
    assert_eq!(events[0].payload["status"], "queued");
    assert_eq!(events[0].payload["taskId"], root.id.as_str());
    // A dependency completed by a lifecycle Finish promotes it and returns its `task.queued` event
    // after the `task.finished` one, so the live stream sees the promoted Task too.
    let prerequisite = submit(&store, "prereq", child("prereq", &root.id)).await;
    let claimed = store
        .claim_task(worker(), claim(&prerequisite.id), T0)
        .await
        .unwrap()
        .0;
    assert_eq!(
        store.get_task(claimed.task_id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Starting)
    );
    let mut dependent_definition = child("dependent", &root.id);
    dependent_definition.dependencies =
        vec![protocol::Dependency::finished(prerequisite.id.clone())];
    let dependent = submit(&store, "dependent", dependent_definition).await;
    assert_eq!(
        dependent.state,
        protocol::TaskState::Execution(TaskStatus::Held)
    );

    let (_, finish_events) = store
        .report_lifecycle(worker(), claimed.task_id.clone(), finish_at(1, T0), T0)
        .await
        .unwrap();
    let finish_kinds: Vec<&str> = finish_events
        .iter()
        .map(|event| event.kind.as_str())
        .collect();
    assert_eq!(
        finish_kinds,
        ["task.finished", "task.queued"],
        "a completed Finish publishes task.finished, not a redundant lifecycle hint"
    );
    assert_eq!(
        finish_events[1].payload["taskId"].as_str(),
        Some(dependent.id.as_str()),
        "the promoted dependent's queued event is published"
    );

    // An idempotent replay publishes nothing: the transaction wrote no new events.
    let (_, replay_events, replay) = store
        .create_task(
            "multi".into(),
            definition("root"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    assert!(replay);
    assert!(replay_events.is_empty());
}

#[tokio::test]
async fn a_duplicate_cancellation_report_is_recorded_without_a_second_event() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("cancel-report"), "cancel-report").await;
    store
        .cancel_task(
            "cancel-op".into(),
            record.id.clone(),
            cancel_request(),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let report = TaskCancelledPayload {
        task_id: record.id.clone(),
        state: protocol::CancelState::Confirmed,
        reason: Some("operator".into()),
    };

    let (recorded, event) = store
        .record_cancellation_report(worker(), report.clone(), T0 + 1)
        .await
        .unwrap();
    assert!(recorded, "the first report is recorded");
    assert!(
        event.is_some(),
        "the first report changes state and emits an event"
    );

    // A lost-ACK replay of the same state is acknowledged but changes nothing.
    let (recorded, event) = store
        .record_cancellation_report(worker(), report, T0 + 2)
        .await
        .unwrap();
    assert!(recorded, "an already-durable state is acknowledged");
    assert!(
        event.is_none(),
        "a duplicate report emits no second state-change event"
    );

    // The Snapshot summary carries the cancellation answer, so an uncertain
    // cancellation stays visible without a second full Task read.
    let snapshot = store
        .list_snapshot(HashSet::new(), Default::default(), 10, T0 + 3)
        .await
        .unwrap();
    let summary = snapshot
        .tasks
        .iter()
        .find(|task| task.id == record.id)
        .expect("the cancelled Task is in the Snapshot");
    assert_eq!(summary.cancel_state, Some(protocol::CancelState::Confirmed));
}

#[tokio::test]
async fn a_cancellation_report_for_a_finished_task_is_authoritatively_declined() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(
        &store,
        definition("cancel-after-finish"),
        "cancel-after-finish",
    )
    .await;
    settle(&store, &record.id, T0 + 1).await;
    let finished = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        finished.state,
        protocol::TaskState::Execution(TaskStatus::Finished)
    );
    let report = TaskCancelledPayload {
        task_id: record.id.clone(),
        state: protocol::CancelState::Confirmed,
        reason: Some("operator".into()),
    };

    let (recorded, event) = store
        .record_cancellation_report(worker(), report, T0 + 2)
        .await
        .unwrap();
    assert!(
        !recorded,
        "a finished Task authoritatively declines the cancellation answer"
    );
    assert!(event.is_none(), "a declined answer emits no event");
    let task = store.get_task(record.id).await.unwrap();
    assert_eq!(
        task.state,
        protocol::TaskState::Execution(TaskStatus::Finished)
    );
    assert_eq!(task.cancel_state, None);
    assert_eq!(task.cancel_reason, None);
    assert_eq!(task.claim_released_at_ms, finished.claim_released_at_ms);
}

#[tokio::test]
async fn a_cancellation_report_for_a_failed_task_is_authoritatively_declined() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(
        &store,
        definition("cancel-after-failed"),
        "cancel-after-failed",
    )
    .await;
    store
        .report_lifecycle(
            worker(),
            record.id.clone(),
            report(
                2,
                T0 + 1,
                LifecycleEvent::Settle {
                    round_number: 1,
                    reason: RoundEndReason::Terminated,
                },
            ),
            T0 + 1,
        )
        .await
        .unwrap();
    let failed = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        failed.state,
        protocol::TaskState::Execution(TaskStatus::Failed)
    );
    let report = TaskCancelledPayload {
        task_id: record.id.clone(),
        state: protocol::CancelState::Uncertain,
        reason: Some("operator".into()),
    };

    let (recorded, event) = store
        .record_cancellation_report(worker(), report, T0 + 2)
        .await
        .unwrap();
    assert!(
        !recorded,
        "a failed Task authoritatively declines the cancellation answer"
    );
    assert!(event.is_none(), "a declined answer emits no event");
    let task = store.get_task(record.id).await.unwrap();
    assert_eq!(
        task.state,
        protocol::TaskState::Execution(TaskStatus::Failed)
    );
    assert_eq!(task.cancel_state, None);
    assert_eq!(task.cancel_reason, None);
    assert_eq!(task.claim_released_at_ms, None);
}

#[tokio::test]
async fn a_cancellation_report_for_a_non_cancelled_task_is_not_recorded() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(
        &store,
        definition("cancel-unrequested"),
        "cancel-unrequested",
    )
    .await;
    let report = TaskCancelledPayload {
        task_id: record.id.clone(),
        state: protocol::CancelState::Uncertain,
        reason: None,
    };

    let (recorded, event) = store
        .record_cancellation_report(worker(), report, T0 + 1)
        .await
        .unwrap();
    assert!(
        !recorded,
        "an answer the Hub never requested is not recorded"
    );
    assert!(event.is_none(), "an ignored answer emits no event");
    let task = store.get_task(record.id).await.unwrap();
    assert_eq!(
        task.state,
        protocol::TaskState::Execution(TaskStatus::Running)
    );
    assert_eq!(
        task.cancel_state, None,
        "the stored cancellation answer is untouched"
    );
}

#[tokio::test]
async fn cancelling_an_unclaimed_task_keeps_the_operator_reason() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = submit(&store, "unclaimed", definition("unclaimed")).await;
    assert_eq!(
        record.state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
    assert_eq!(record.claimed_worker_id, None);

    let reason = "operator stopped the queued Task";
    let (cancelled, claimed, event, replay) = store
        .cancel_task(
            "cancel-unclaimed".into(),
            record.id.clone(),
            CancelTaskRequest {
                reason: Some(reason.into()),
            },
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert!(
        claimed.is_none(),
        "the unclaimed Task has no Worker to notify"
    );
    assert_eq!(event.unwrap().kind, "task.cancelled");
    assert_eq!(cancelled.status, Some(TaskStatus::Cancelled));

    let stored = store.get_task(record.id).await.unwrap();
    assert_eq!(
        stored.cancel_reason.as_deref(),
        Some(reason),
        "an unclaimed Task still records why the operator cancelled it"
    );
}

#[tokio::test]
async fn an_oversized_cancel_reason_is_rejected_before_any_write() {
    let store = HubStore::open_in_memory().unwrap();
    let record = submit(&store, "bounded", definition("bounded")).await;

    let oversized = CancelTaskRequest {
        reason: Some("x".repeat(protocol::MAX_CANCEL_REASON_BYTES + 1)),
    };
    let rejected = store
        .cancel_task(
            "cancel-oversized".into(),
            record.id.clone(),
            oversized,
            store::access::Coordinator::Admin,
            T0,
        )
        .await;
    assert!(matches!(rejected, Err(StoreError::InvalidInput(_))));
    let unchanged = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        unchanged.state,
        protocol::TaskState::Execution(TaskStatus::Queued),
        "validation precedes every durable mutation"
    );
    assert_eq!(unchanged.cancel_reason, None);

    // The exact byte bound is accepted and stored.
    let at_bound = "x".repeat(protocol::MAX_CANCEL_REASON_BYTES);
    let (cancelled, _, _, replay) = store
        .cancel_task(
            "cancel-boundary".into(),
            record.id.clone(),
            CancelTaskRequest {
                reason: Some(at_bound.clone()),
            },
            store::access::Coordinator::Admin,
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(
        store
            .get_task(cancelled.id)
            .await
            .unwrap()
            .cancel_reason
            .as_deref(),
        Some(at_bound.as_str())
    );
}
