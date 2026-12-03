//! Committed event streams, cancellation reports, and cursor expiry.

use crate::support::*;

#[tokio::test]
async fn a_mutation_returns_every_event_its_transaction_committed_in_sequence_order() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;

    // Creation of a ready Task commits both `task.created` (seq 1) and `task.queued` (seq 2).
    let (root, events, replay) = store
        .create_task("multi".into(), definition("root"), None, T0)
        .await
        .unwrap();
    assert!(!replay);
    let kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(kinds, ["task.created", "task.queued"]);
    assert_eq!(events[0].payload["status"], "queued");
    assert_eq!(events[0].payload["taskId"], root.id.as_str());
    let seqs: Vec<u64> = events.iter().map(|event| event.seq).collect();
    assert_eq!(
        seqs[1],
        seqs[0] + 1,
        "events arrive in durable sequence order, none overwritten"
    );

    // A dependency completed by `/finish` promotes it and returns its `task.queued` event
    // after the `task.finished` one, so the live stream sees the promoted Task too.
    let prerequisite = submit(&store, "prereq", child("prereq", &root.id)).await;
    let dispatched = store
        .claim_task(worker(), claim(&prerequisite.id), T0)
        .await
        .unwrap()
        .0
        .task;
    assert_eq!(dispatched.status, TaskStatus::Dispatched);
    let mut dependent_definition = child("dependent", &root.id);
    dependent_definition.dependencies = vec![prerequisite.id.clone()];
    let dependent = submit(&store, "dependent", dependent_definition).await;
    assert_eq!(dependent.status, TaskStatus::Held);

    let (_, finish_events) = store
        .record_finish(worker(), dispatched.id.clone(), finish(), T0)
        .await
        .unwrap();
    let finish_kinds: Vec<&str> = finish_events
        .iter()
        .map(|event| event.kind.as_str())
        .collect();
    assert_eq!(finish_kinds, ["task.finished", "task.queued"]);
    assert!(
        finish_events[1].seq > finish_events[0].seq,
        "the promotion event follows the finish event in durable order"
    );
    assert_eq!(
        finish_events[1].payload["taskId"].as_str(),
        Some(dependent.id.as_str()),
        "the promoted dependent's queued event is published"
    );

    // An idempotent replay publishes nothing: the transaction wrote no new events.
    let (_, replay_events, replay) = store
        .create_task("multi".into(), definition("root"), None, T0)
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
            None,
            T0,
        )
        .await
        .unwrap();
    let report = TaskCancelledPayload {
        task_id: record.id.clone(),
        state: myrlet_protocol::CancelState::Confirmed,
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
        .list_snapshot(HashSet::new(), 10, T0 + 3)
        .await
        .unwrap();
    let summary = snapshot
        .tasks
        .iter()
        .find(|task| task.id == record.id)
        .expect("the cancelled Task is in the Snapshot");
    assert_eq!(
        summary.cancel_state,
        Some(myrlet_protocol::CancelState::Confirmed)
    );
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
        state: myrlet_protocol::CancelState::Uncertain,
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
    assert_eq!(task.status, TaskStatus::Dispatched);
    assert_eq!(
        task.cancel_state, None,
        "the stored cancellation answer is untouched"
    );
}

#[tokio::test]
async fn event_backfill_and_cursor_expiry() {
    let store = HubStore::open_in_memory().unwrap();
    for index in 0..4 {
        submit(&store, &format!("e{index}"), definition("e")).await;
    }
    let latest = store.latest_seq().await.unwrap();
    // Each ready Task emits `task.created` plus `task.queued`.
    assert_eq!(latest, 8);
    assert!(matches!(
        store.list_events_after(latest + 1, 100, 10_000).await,
        Err(StoreError::InvalidInput(_))
    ));
    let backfill = store.list_events_after(0, 100, 10_000).await.unwrap();
    assert!(backfill.len() >= 4);
    assert!(store
        .list_events_after(latest, 100, 10_000)
        .await
        .unwrap()
        .is_empty());
    assert!(matches!(
        store.list_events_after(0, 100, 3).await,
        Err(StoreError::CursorExpired)
    ));
}
