use super::*;

#[tokio::test]
async fn activity_is_task_scoped_and_not_filtered_by_round() {
    let (store, record) = claimed_task("rounds").await;
    let first = prompt(0, "one");
    let second = prompt(1, "two");
    let third = prompt(2, "three");
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![first, second, third]),
            T0,
        )
        .await
        .unwrap();
    let all = store.task_activity(record.id, None, 100).await.unwrap();
    assert_eq!(
        all.items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
}

#[tokio::test]
async fn activity_round_provenance_is_optional_immutable_and_task_global() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = submit(&store, "provenance", manual_definition("provenance")).await;
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), record.id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    let with_round = |seq: u64, text: &str, round: Option<u32>| {
        let mut item = prompt(seq, text);
        item.round_number = round;
        item
    };

    // Round 1 and an item whose origin is unknown share the one Task-global sequence.
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![
                with_round(0, "round one", Some(1)),
                with_round(1, "unknown", None),
            ]),
            T0 + 1,
        )
        .await
        .unwrap();
    let page = store
        .task_activity(record.id.clone(), None, 100)
        .await
        .unwrap();
    assert_eq!(page.items[0].round_number, Some(1));
    assert_eq!(page.items[1].round_number, None);

    // A same-attribution update replaces the item and keeps its original Round.
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![with_round(0, "round one revised", Some(1))]),
            T0 + 2,
        )
        .await
        .unwrap();
    let page = store
        .task_activity(record.id.clone(), None, 100)
        .await
        .unwrap();
    assert!(matches!(
        &page.items[0].data,
        ActivityData::Message(data) if data.text == "round one revised"
    ));
    assert_eq!(page.items[0].round_number, Some(1));

    // Conflicting attribution is rejected without overwriting the stored item or touching
    // Round/Lifecycle state.
    let conflict = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![
                with_round(2, "must roll back", Some(1)),
                with_round(0, "conflict", Some(2)),
            ]),
            T0 + 3,
        )
        .await;
    assert!(matches!(conflict, Err(StoreError::InvalidInput(_))));
    let zero = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![with_round(2, "zero", Some(0))]),
            T0 + 3,
        )
        .await;
    assert!(matches!(zero, Err(StoreError::InvalidInput(_))));
    let page = store
        .task_activity(record.id.clone(), None, 100)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].round_number, Some(1));
    assert!(matches!(
        &page.items[0].data,
        ActivityData::Message(data) if data.text == "round one revised"
    ));
    assert_eq!(
        store.get_task(record.id.clone()).await.unwrap().status,
        TaskStatus::Running
    );
    assert_eq!(
        store
            .task_rounds(record.id.clone(), None, 10)
            .await
            .unwrap()
            .rounds
            .len(),
        1
    );

    // Round 2 starts; a late Round 1 update still keeps Round 1 and the next item takes
    // Round 2, while the Task-global sequence continues without a per-Round reset.
    store
        .report_lifecycle(
            worker(),
            record.id.clone(),
            settle_idle(2, 1, T0 + 4),
            T0 + 4,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            record.id.clone(),
            report(
                3,
                T0 + 5,
                protocol::LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("req-round-2".into()),
                },
            ),
            T0 + 5,
        )
        .await
        .unwrap();
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![
                with_round(0, "late round one", Some(1)),
                with_round(2, "round two", Some(2)),
            ]),
            T0 + 6,
        )
        .await
        .unwrap();
    let page = store
        .task_activity(record.id.clone(), None, 100)
        .await
        .unwrap();
    assert_eq!(
        page.items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(page.items[0].round_number, Some(1));
    assert_eq!(page.items[1].round_number, None);
    assert_eq!(page.items[2].round_number, Some(2));
    assert_eq!(
        store.get_task(record.id).await.unwrap().status,
        TaskStatus::Running
    );
}

#[tokio::test]
async fn activity_round_number_is_accepted_before_begin_without_creating_a_round() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = submit(&store, "before-begin", definition("before-begin")).await;
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    let mut item = prompt(0, "arrived first");
    item.round_number = Some(1);
    store
        .record_activity(worker(), record.id.clone(), activity(vec![item]), T0 + 1)
        .await
        .unwrap();
    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(page.items[0].round_number, Some(1));
    assert!(
        store
            .task_rounds(record.id, None, 10)
            .await
            .unwrap()
            .rounds
            .is_empty(),
        "Activity metadata never creates a Round"
    );
}
