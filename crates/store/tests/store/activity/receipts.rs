use super::*;

#[tokio::test]
async fn activity_first_receipt_is_hub_assigned_immutable_and_noop_safe() {
    let (store, record) = claimed_task("receipt").await;

    let mut first = prompt(0, "first");
    first.timestamp_ms = Some(1_000);
    let mut second = tool_call(1, ActivityStatus::Running);
    second.timestamp_ms = Some(2_000);
    if let ActivityData::ToolCall(data) = &mut second.data {
        data.duration_ms = Some(37);
    }
    let initial = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![first.clone(), second]),
            T0,
        )
        .await
        .unwrap();
    assert!(initial.0.changed);
    assert_eq!(initial.1.len(), 1);

    // One batch shares the Hub commit time as its receipt even when native source times
    // differ and are far earlier than the upload.
    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(page.items[0].timestamp_ms, Some(1_000));
    assert_eq!(page.items[0].received_at_ms, Some(T0));
    assert_eq!(page.items[1].timestamp_ms, Some(2_000));
    assert_eq!(page.items[1].received_at_ms, Some(T0));
    assert!(matches!(
        &page.items[1].data,
        ActivityData::ToolCall(data) if data.duration_ms == Some(37)
    ));

    // A later update preserves the first receipt and still carries source time independently.
    let mut updated = first.clone();
    if let ActivityData::Message(data) = &mut updated.data {
        data.text = "first revised".into();
    }
    updated.timestamp_ms = Some(1_500);
    let changed = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![updated.clone()]),
            T0 + 5,
        )
        .await
        .unwrap();
    assert!(changed.0.changed);
    assert_eq!(changed.1.len(), 1);

    let mut third = prompt(2, "third");
    third.timestamp_ms = Some(3_000);
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![third.clone()]),
            T0 + 7,
        )
        .await
        .unwrap();

    // An identical replay is a no-op: no receipt rewrite and no new invalidation event.
    let replay = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![updated, third]),
            T0 + 99,
        )
        .await
        .unwrap();
    assert!(!replay.0.changed);
    assert!(replay.1.is_empty());

    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.received_at_ms)
            .collect::<Vec<_>>(),
        vec![Some(T0), Some(T0), Some(T0 + 7)]
    );
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.timestamp_ms)
            .collect::<Vec<_>>(),
        vec![Some(1_500), Some(2_000), Some(3_000)]
    );
    assert!(matches!(
        &page.items[0].data,
        ActivityData::Message(data) if data.text == "first revised"
    ));

    // A Worker attempting to supply or override the receipt is rejected without partial writes.
    let mut forged = prompt(3, "forged");
    forged.received_at_ms = Some(T0 + 1);
    let refused = store
        .record_activity(worker(), record.id.clone(), activity(vec![forged]), T0 + 1)
        .await;
    assert!(matches!(refused, Err(StoreError::InvalidInput(_))));
    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 3);

    let mut override_receipt = prompt(0, "override");
    override_receipt.received_at_ms = Some(T0 + 1);
    let refused = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![override_receipt]),
            T0 + 1,
        )
        .await;
    assert!(matches!(refused, Err(StoreError::InvalidInput(_))));
    let page = store.task_activity(record.id, None, 10).await.unwrap();
    assert_eq!(page.items[0].received_at_ms, Some(T0));
}

#[tokio::test]
async fn activity_receipt_survives_reopen_and_historical_unknown_receipts_stay_unknown() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("hub/hub.sqlite");
    let (task_id, updated) = {
        let store = HubStore::open(&path).unwrap();
        let _ = enrolled(&store).await;
        let record = claimed(&store, definition("reopen"), "reopen").await;

        let mut original = prompt(0, "original");
        original.timestamp_ms = Some(100);
        store
            .record_activity(worker(), record.id.clone(), activity(vec![original]), T0)
            .await
            .unwrap();

        let mut updated = prompt(0, "updated");
        updated.timestamp_ms = Some(200);
        store
            .record_activity(
                worker(),
                record.id.clone(),
                activity(vec![updated.clone()]),
                T0 + 5,
            )
            .await
            .unwrap();

        // A pre-feature row in the same current schema has an unknown (NULL) receipt time.
        let historical = prompt(1, "historical");
        let payload = serde_json::to_string(&historical)
            .unwrap()
            .replace('\'', "''");
        store
            .execute_test_sql(format!(
                "INSERT INTO task_activity (task_id, seq, parent_seq, payload_json, received_at_ms) \
                 VALUES ('{}', 1, NULL, '{}', NULL)",
                record.id.as_str(),
                payload
            ))
            .await
            .unwrap();
        (record.id.clone(), updated)
    };

    let reopened = HubStore::open(&path).unwrap();
    let page = reopened
        .task_activity(task_id.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(page.items[0].received_at_ms, Some(T0));
    assert_eq!(page.items[0].timestamp_ms, Some(200));
    assert_eq!(page.items[1].received_at_ms, None);
    assert_eq!(page.items[1].timestamp_ms, None);

    // The identical update replay after restart changes nothing and emits no invalidation.
    let replay = reopened
        .record_activity(worker(), task_id.clone(), activity(vec![updated]), T0 + 50)
        .await
        .unwrap();
    assert!(!replay.0.changed);
    assert!(replay.1.is_empty());

    // Replaying a historical row preserves its unknown receipt; a real update also cannot
    // backfill a receipt from the new arrival time.
    let historical = prompt(1, "historical");
    let replay = reopened
        .record_activity(
            worker(),
            task_id.clone(),
            activity(vec![historical]),
            T0 + 60,
        )
        .await
        .unwrap();
    assert!(!replay.0.changed);
    assert!(replay.1.is_empty());
    let revised = prompt(1, "historical revised");
    let changed = reopened
        .record_activity(worker(), task_id.clone(), activity(vec![revised]), T0 + 61)
        .await
        .unwrap();
    assert!(changed.0.changed);
    let page = reopened.task_activity(task_id, None, 10).await.unwrap();
    assert_eq!(page.items[0].received_at_ms, Some(T0));
    assert_eq!(page.items[1].received_at_ms, None);
    assert!(matches!(
        &page.items[1].data,
        ActivityData::Message(data) if data.text == "historical revised"
    ));
}
