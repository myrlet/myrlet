//! Worker Activity uploads, pages, and validation.

use protocol::ReasoningData;

use crate::support::*;

#[tokio::test]
async fn activity_upserts_by_seq_and_merges_the_run_record() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("a"), "a").await;

    let first = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![
                prompt(0, "do it"),
                tool_call(1, ActivityStatus::Running),
            ]),
            T0,
        )
        .await
        .unwrap();
    assert!(first.0.changed);
    assert_eq!(first.1[0].kind, "task.activity");

    // Replace the running tool call with its completed form, and add a run record.
    let mut completed = tool_call(1, ActivityStatus::Completed);
    if let ActivityData::ToolCall(data) = &mut completed.data {
        data.output = Some("hello".into());
    }
    let run = RunRecord {
        executor_kind: protocol::ExecutorKind::Claude,
        model: Some("claude-test".into()),
        session_id: None,
        started_at_ms: Some(T0),
        ended_at_ms: None,
        end_outcome: Some(protocol::RunEndOutcome::Failed),
    };
    let second = store
        .record_activity(
            worker(),
            record.id.clone(),
            ActivityUploadRequest {
                run: Some(run.clone()),
                items: vec![completed],
            },
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(second.0.changed);

    // A later partial run record keeps the stored known fields.
    let partial = RunRecord {
        ended_at_ms: Some(T0 + 5),
        ..run
    };
    store
        .record_activity(
            worker(),
            record.id.clone(),
            ActivityUploadRequest {
                run: Some(partial),
                items: Vec::new(),
            },
            T0 + 2,
        )
        .await
        .unwrap();

    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(detail.activity_count, 2);
    let run = detail.run.expect("run record");
    assert_eq!(run.model.as_deref(), Some("claude-test"));
    assert_eq!(run.ended_at_ms, Some(T0 + 5));

    let page = store.task_activity(record.id, None, 100).await.unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(matches!(page.items[0].data, ActivityData::Message(_)));
    assert!(matches!(
        &page.items[1].data,
        ActivityData::ToolCall(data)
            if data.status == ActivityStatus::Completed
                && data.output.as_deref() == Some("hello")
    ));
}

#[tokio::test]
async fn reasoning_text_and_display_summary_round_trip_and_upsert_by_seq() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("reasoning"), "reasoning").await;

    let stored = ActivityItem {
        seq: 0,
        data: ActivityData::Reasoning(ReasoningData {
            status: ActivityStatus::Completed,
            text: Some("Inspect the configuration before changing it".into()),
            display_summary: Some("Plan the change".into()),
            duration_ms: Some(1200),
            estimated_tokens: Some(40),
        }),
        round_number: Some(1),
        source_type: None,
        source_subtype: None,
        source_id: None,
        parent_seq: None,
        timestamp_ms: None,
        received_at_ms: None,
    };
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![stored.clone()]),
            T0,
        )
        .await
        .unwrap();

    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].data, stored.data);
    assert_eq!(page.items[0].round_number, stored.round_number);
    assert_eq!(page.items[0].timestamp_ms, None);
    assert_eq!(page.items[0].received_at_ms, Some(T0));

    // A retry or later observation replaces the same reasoning row instead of appending a
    // duplicate; the two content forms remain independently addressable.
    let mut revised = stored;
    if let ActivityData::Reasoning(data) = &mut revised.data {
        data.text = Some("Revised reasoning text".into());
    }
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![revised.clone()]),
            T0 + 1,
        )
        .await
        .unwrap();
    let page = store.task_activity(record.id, None, 10).await.unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].data, revised.data);
    assert_eq!(page.items[0].received_at_ms, Some(T0));
}

#[tokio::test]
async fn activity_pages_are_ordered_and_truncated() -> Result<(), StoreError> {
    let store = HubStore::open_in_memory()?;
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("page"), "page").await;
    let items = (0..5).map(|seq| prompt(seq, "x")).collect();
    store
        .record_activity(worker(), record.id.clone(), activity(items), T0)
        .await?;
    let empty = store.task_activity(record.id.clone(), None, 0).await?;
    assert!(empty.items.is_empty());
    assert!(empty.truncated);
    assert_eq!(empty.next_seq, None);

    let page = store.task_activity(record.id.clone(), None, 2).await?;
    assert_eq!(page.items.len(), 2);
    assert!(page.truncated);
    assert_eq!(page.next_seq, Some(1));
    let next = store
        .task_activity(record.id.clone(), page.next_seq, usize::MAX)
        .await?;
    assert_eq!(next.items[0].seq, 2);
    assert_eq!(next.items.len(), 3);
    assert!(!next.truncated);
    assert_eq!(next.next_seq, None);

    let invalid = store.task_activity(record.id, Some(u64::MAX), 2).await;
    assert!(matches!(invalid, Err(StoreError::InvalidInput(_))));
    Ok(())
}

#[tokio::test]
async fn activity_rejects_out_of_range_sequence_without_partial_writes() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("bounded"), "bounded").await;

    // A valid item precedes an unrepresentable `seq`: the whole transaction rolls back, so no
    // row and no `task.activity` event survive.
    let out_of_range_seq = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![prompt(0, "stored"), prompt(u64::MAX, "wraps")]),
            T0,
        )
        .await;
    assert!(matches!(out_of_range_seq, Err(StoreError::InvalidInput(_))));
    let page = store
        .task_activity(record.id.clone(), None, 100)
        .await
        .unwrap();
    assert!(page.items.is_empty(), "the earlier item rolled back");
    assert_eq!(
        store
            .get_task(record.id.clone())
            .await
            .unwrap()
            .activity_count,
        0
    );
    let run = RunRecord {
        executor_kind: protocol::ExecutorKind::Claude,
        model: None,
        session_id: None,
        started_at_ms: None,
        ended_at_ms: None,
        end_outcome: None,
    };
    store
        .record_activity(
            worker(),
            record.id.clone(),
            ActivityUploadRequest {
                run: Some(run),
                items: vec![prompt(1, "stored")],
            },
            T0 + 1,
        )
        .await
        .unwrap();
    let stored = store.get_task(record.id).await.unwrap();
    assert_eq!(stored.activity_count, 1);
    assert_eq!(
        stored.run.expect("run record").executor_kind,
        protocol::ExecutorKind::Claude
    );
}

#[tokio::test]
async fn run_end_outcome_persists_merges_and_never_clears_on_absence() {
    use protocol::RunEndOutcome;

    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("outcome"), "outcome").await;

    let run = |outcome: Option<RunEndOutcome>, ended: Option<i64>| RunRecord {
        executor_kind: protocol::ExecutorKind::Codex,
        model: None,
        session_id: None,
        started_at_ms: Some(T0),
        ended_at_ms: ended,
        end_outcome: outcome,
    };
    let upload = |run: RunRecord| ActivityUploadRequest {
        run: Some(run),
        items: Vec::new(),
    };

    // An ended Task reports its conclusive failure; history without the field reads `None`.
    let never = store.get_task(record.id.clone()).await.unwrap();
    assert!(never.run.is_none(), "no run record before the first upload");

    store
        .record_activity(
            worker(),
            record.id.clone(),
            upload(run(Some(RunEndOutcome::Failed), Some(T0 + 5))),
            T0 + 1,
        )
        .await
        .unwrap();
    let stored = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        stored.run.as_ref().and_then(|run| run.end_outcome),
        Some(RunEndOutcome::Failed)
    );

    // A later upload without the outcome never clears the observed one (the Worker only omits
    // it, it does not retract it), and an absent field stays absent on the read path.
    store
        .record_activity(worker(), record.id.clone(), upload(run(None, None)), T0 + 2)
        .await
        .unwrap();
    let kept = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        kept.run.as_ref().and_then(|run| run.end_outcome),
        Some(RunEndOutcome::Failed),
        "an absent outcome never clears the stored observation"
    );

    // A conclusive new observation replaces the previous one.
    store
        .record_activity(
            worker(),
            record.id.clone(),
            upload(run(Some(RunEndOutcome::Interrupted), None)),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .get_task(record.id)
            .await
            .unwrap()
            .run
            .and_then(|run| run.end_outcome),
        Some(RunEndOutcome::Interrupted)
    );
}

#[tokio::test]
async fn activity_requires_the_claiming_worker() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("foreign"), "foreign").await;
    let refused = store
        .record_activity(
            WorkerId::new("ZZZZZZZZZZZZ0000").unwrap(),
            record.id,
            activity(vec![prompt(0, "x")]),
            T0,
        )
        .await;
    assert!(matches!(refused, Err(StoreError::Unauthorized)));
}

#[tokio::test]
async fn activity_is_task_scoped_and_not_filtered_by_round() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("rounds"), "rounds").await;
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
            activity(vec![with_round(0, "conflict", Some(2))]),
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

#[tokio::test]
async fn activity_first_receipt_is_hub_assigned_immutable_and_noop_safe() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("receipt"), "receipt").await;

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

#[tokio::test]
async fn oversized_reasoning_text_is_bounded_before_payload_json_persistence() {
    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("hub/hub.sqlite");
    let store = HubStore::open(&database).unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("bounded-reasoning"), "bounded-reasoning").await;

    let oversized = format!("HEAD{}TAIL", "x".repeat(20 * 1024));
    let mut item = ActivityItem::new(
        0,
        ActivityData::Reasoning(ReasoningData {
            status: ActivityStatus::Completed,
            text: Some(oversized.clone()),
            display_summary: Some("plan".into()),
            duration_ms: Some(12),
            estimated_tokens: Some(40),
        }),
    );
    item.round_number = Some(1);
    let receipt = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![item.clone()]),
            T0,
        )
        .await
        .unwrap();
    assert!(receipt.0.changed);
    assert_eq!(receipt.0.stored, 1);

    let (length, payload) = persisted_payload(&database, record.id.as_str(), 0);
    assert!(
        length <= 8 * 1024,
        "persisted reasoning payload is {length} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    assert_eq!(stored.round_number, Some(1));
    let ActivityData::Reasoning(data) = &stored.data else {
        panic!("stored reasoning item");
    };
    let preview = data.text.as_deref().expect("bounded reasoning text");
    assert!(preview.len() <= protocol::MAX_REASONING_TEXT_BYTES);
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert_eq!(
        preview.matches("\n... [truncated ").count(),
        1,
        "{preview:?}"
    );
    assert_eq!(data.display_summary.as_deref(), Some("plan"));

    // The read path returns the same bounded item, and replaying the raw oversized item is a
    // no-op rather than re-marking or rewriting the row.
    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    let ActivityData::Reasoning(page_data) = &page.items[0].data else {
        panic!("read reasoning item");
    };
    assert_eq!(page_data.text, data.text);
    let replay = store
        .record_activity(worker(), record.id.clone(), activity(vec![item]), T0 + 1)
        .await
        .unwrap();
    assert!(!replay.0.changed, "bounded replay is a no-op");

    // Multi-byte text remains valid UTF-8 and JSON escaping still respects the 8 KiB bound.
    let multibyte = format!("HEAD{}TAIL", "汉字🙂\u{1b}".repeat(2_500));
    let multibyte_item = ActivityItem::new(
        1,
        ActivityData::Reasoning(ReasoningData {
            status: ActivityStatus::Completed,
            text: Some(multibyte),
            display_summary: None,
            duration_ms: None,
            estimated_tokens: None,
        }),
    );
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![multibyte_item]),
            T0 + 2,
        )
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 1);
    assert!(
        length <= 8 * 1024,
        "escaped multibyte payload is {length} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::Reasoning(data) = &stored.data else {
        panic!("stored multibyte reasoning item");
    };
    let preview = data.text.as_deref().expect("multibyte preview");
    assert!(preview.len() <= protocol::MAX_REASONING_TEXT_BYTES);
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert_eq!(
        preview.matches("\n... [truncated ").count(),
        1,
        "{preview:?}"
    );

    // Non-text fields alone can exceed the budget: store the canonical omitted placeholder
    // while preserving the immutable Round attribution and original encoded size.
    let mut over = ActivityItem::new(
        2,
        ActivityData::Reasoning(ReasoningData {
            status: ActivityStatus::Completed,
            text: Some("short".into()),
            display_summary: Some("S".repeat(12 * 1024)),
            duration_ms: None,
            estimated_tokens: None,
        }),
    );
    over.round_number = Some(2);
    let original_payload_bytes = serde_json::to_string(&over).unwrap().len() as u64;
    store
        .record_activity(worker(), record.id.clone(), activity(vec![over]), T0 + 3)
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 2);
    assert!(
        length <= 8 * 1024,
        "omitted reasoning payload is {length} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    assert_eq!(
        stored.data,
        ActivityData::Omitted(protocol::OmittedData {
            omitted_bytes: original_payload_bytes,
        })
    );
    assert_eq!(stored.round_number, Some(2));
}

#[tokio::test]
async fn oversized_tool_output_is_bounded_before_payload_json_persistence() {
    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("hub/hub.sqlite");
    let store = HubStore::open(&database).unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("bounded-tool"), "bounded-tool").await;
    let oversized = format!("HEAD{}TAIL", "x".repeat(120 * 1024));
    let original_len = oversized.len() as u64;
    let mut item = tool_call(0, ActivityStatus::Completed);
    if let ActivityData::ToolCall(data) = &mut item.data {
        data.name = "Bash".into();
        data.output = Some(oversized.clone());
        data.truncated = None;
        data.original_bytes = None;
    }

    // Directly upload an unbounded payload, as an older or buggy Worker could.
    let receipt = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![item.clone()]),
            T0,
        )
        .await
        .unwrap();
    assert!(receipt.0.changed);
    assert_eq!(receipt.0.stored, 1);

    let conn = rusqlite::Connection::open(&database).unwrap();
    let (payload_len, payload): (i64, String) = conn
        .query_row(
            "SELECT length(CAST(payload_json AS BLOB)), payload_json FROM task_activity \
             WHERE task_id = ?1 AND seq = 0",
            rusqlite::params![record.id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(
        payload_len <= 8 * 1024,
        "persisted payload_json is {payload_len} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::ToolCall(data) = &stored.data else {
        panic!("stored tool call");
    };
    let preview = data.output.as_deref().expect("bounded output");
    assert!(preview.len() <= protocol::MAX_TOOL_OUTPUT_PREVIEW_BYTES);
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert!(preview.contains("\n... [truncated "), "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(original_len));

    // The read path returns the same bounded preview, and replaying the raw item is a no-op.
    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    let ActivityData::ToolCall(page_data) = &page.items[0].data else {
        panic!("read tool call");
    };
    assert_eq!(page_data.output, data.output);
    assert_eq!(page_data.truncated, Some(true));
    assert_eq!(page_data.original_bytes, Some(original_len));

    let replay = store
        .record_activity(worker(), record.id, activity(vec![item]), T0 + 1)
        .await
        .unwrap();
    assert!(!replay.0.changed, "bounded replay is a no-op");
}

fn lifecycle_item(
    seq: u64,
    scope: protocol::LifecycleScope,
    phase: protocol::LifecyclePhase,
    stop_reason: Option<&str>,
    aborted: Option<bool>,
    will_retry: Option<bool>,
) -> ActivityItem {
    ActivityItem::new(
        seq,
        ActivityData::Lifecycle(protocol::LifecycleData {
            scope,
            phase,
            stop_reason: stop_reason.map(str::to_owned),
            will_retry,
            aborted,
        }),
    )
}

#[tokio::test]
async fn plain_per_step_lifecycle_is_not_persisted_to_task_activity() {
    use protocol::{LifecyclePhase as Phase, LifecycleScope as Scope};

    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("lifecycle-noise"), "lifecycle-noise").await;

    let mut items = vec![lifecycle_item(
        0,
        Scope::Session,
        Phase::Start,
        None,
        None,
        None,
    )];
    let mut seq = 1;
    for _ in 0..50 {
        items.push(lifecycle_item(
            seq,
            Scope::Turn,
            Phase::Start,
            None,
            None,
            None,
        ));
        seq += 1;
        items.push(lifecycle_item(
            seq,
            Scope::Turn,
            Phase::End,
            Some("completed"),
            None,
            None,
        ));
        seq += 1;
    }
    let agent_start = lifecycle_item(seq, Scope::Agent, Phase::Start, None, None, None);
    seq += 1;
    let failed_end = lifecycle_item(seq, Scope::Turn, Phase::End, Some("failed"), None, None);
    seq += 1;
    let aborted_end = lifecycle_item(
        seq,
        Scope::Turn,
        Phase::End,
        Some("completed"),
        Some(true),
        None,
    );
    seq += 1;
    let retry_end = lifecycle_item(
        seq,
        Scope::Turn,
        Phase::End,
        Some("completed"),
        None,
        Some(true),
    );
    seq += 1;
    let settled = lifecycle_item(seq, Scope::Agent, Phase::Settled, None, None, None);
    seq += 1;
    let message = prompt(seq, "round-level work");
    items.push(agent_start.clone());
    items.push(failed_end.clone());
    items.push(aborted_end.clone());
    items.push(retry_end.clone());
    items.push(settled.clone());
    items.push(message.clone());
    let total = items.len();
    assert!(total >= 104);

    let receipt = store
        .record_activity(worker(), record.id.clone(), activity(items), T0)
        .await
        .unwrap();
    assert!(receipt.0.changed);
    assert_eq!(
        receipt.0.stored, 7,
        "only round-level and substantive lifecycle events persist"
    );
    assert!(
        (total - receipt.0.stored as usize) * 100 / total >= 35,
        "row reduction must exceed 35%"
    );

    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(detail.activity_count, 7);
    let page = store
        .task_activity(record.id.clone(), None, 200)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 7);
    let seqs: Vec<u64> = page.items.iter().map(|item| item.seq).collect();
    assert_eq!(
        seqs,
        vec![
            0,
            agent_start.seq,
            failed_end.seq,
            aborted_end.seq,
            retry_end.seq,
            settled.seq,
            message.seq
        ]
    );
    assert!(page.items.iter().all(|item| !matches!(
        &item.data,
        ActivityData::Lifecycle(data)
            if data.scope == Scope::Turn && data.phase != Phase::Settled
                && data.stop_reason.as_deref() == Some("completed")
                && data.aborted != Some(true)
                && data.will_retry != Some(true)
    )));
}

fn persisted_payload(database: &std::path::Path, task_id: &str, seq: u64) -> (usize, String) {
    let conn = rusqlite::Connection::open(database).unwrap();
    let (length, payload): (i64, String) = conn
        .query_row(
            "SELECT length(CAST(payload_json AS BLOB)), payload_json FROM task_activity \
             WHERE task_id = ?1 AND seq = ?2",
            rusqlite::params![task_id, seq as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    (length as usize, payload)
}

fn tool_item(seq: u64, output: String, input: Option<serde_json::Value>) -> ActivityItem {
    let mut item = tool_call(seq, ActivityStatus::Completed);
    if let ActivityData::ToolCall(data) = &mut item.data {
        data.name = "Bash".into();
        data.input = input;
        data.output = Some(output);
        data.truncated = None;
        data.original_bytes = None;
    }
    item
}

#[tokio::test]
async fn escaped_tool_output_and_large_input_stay_within_serialized_payload_budget() {
    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("hub/hub.sqlite");
    let store = HubStore::open(&database).unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("escape-budget"), "escape-budget").await;

    // (a) An older/buggy Worker uploads an unbounded high-escape control-character output.
    let control = format!("HEAD{}TAIL", "\u{1b}".repeat(120_000));
    let control_len = control.len() as u64;
    assert!(control_len > 100 * 1024);
    let mut bogus = tool_item(0, control, None);
    bogus.round_number = Some(1);
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![bogus.clone()]),
            T0,
        )
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 0);
    assert!(length <= 8 * 1024, "escaped payload is {length} bytes");
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::ToolCall(data) = &stored.data else {
        panic!("tool call");
    };
    let preview = data.output.as_deref().expect("preview");
    assert!(preview.len() <= protocol::MAX_TOOL_OUTPUT_PREVIEW_BYTES);
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert_eq!(preview.matches("[truncated ").count(), 1, "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(control_len));
    assert_eq!(stored.round_number, Some(1));

    // (b) A Worker-bounded preview whose JSON escaping still exceeds 8 KiB is re-shrunk by
    // the Hub without double-marking and keeps the true original byte count.
    let quoted = format!("HEAD{}TAIL", "\"\n".repeat(50_000));
    let quoted_len = quoted.len() as u64;
    let mut worker_preview = tool_item(1, quoted, None);
    if let ActivityData::ToolCall(data) = &mut worker_preview.data {
        data.bound_output_preview();
    }
    assert!(
        serde_json::to_string(&worker_preview).unwrap().len() > 8 * 1024,
        "the escaped Worker preview must actually exceed the persistence budget"
    );
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![worker_preview.clone()]),
            T0 + 1,
        )
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 1);
    assert!(
        length <= 8 * 1024,
        "escaped preview payload is {length} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::ToolCall(data) = &stored.data else {
        panic!("tool call");
    };
    let preview = data.output.as_deref().expect("preview");
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert_eq!(preview.matches("[truncated ").count(), 1, "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(quoted_len));

    // (c) A large non-output input is retained while the escaped output preview shrinks to fit.
    let input = serde_json::json!({"command": "x".repeat(6_000)});
    let escaped = format!("HEAD{}TAIL", "\u{1b}".repeat(120_000));
    let escaped_len = escaped.len() as u64;
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![tool_item(2, escaped, Some(input.clone()))]),
            T0 + 2,
        )
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 2);
    assert!(length <= 8 * 1024, "large-input payload is {length} bytes");
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::ToolCall(data) = &stored.data else {
        panic!("large input must keep the tool call, not omit it");
    };
    assert_eq!(data.input, Some(input));
    let preview = data.output.as_deref().expect("shrunk preview");
    assert!(preview.starts_with("HEAD"));
    assert!(preview.ends_with("TAIL"));
    assert_eq!(preview.matches("[truncated ").count(), 1, "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(escaped_len));

    // (d) When non-output fields alone exceed 8 KiB, the canonical omitted placeholder is
    // stored with the original encoded byte count and immutable Round attribution.
    let huge_input = serde_json::json!({"command": "y".repeat(20 * 1024)});
    let mut over = tool_item(
        3,
        format!("HEAD{}TAIL", "\u{1b}".repeat(120_000)),
        Some(huge_input),
    );
    over.round_number = Some(2);
    let original_payload_bytes = serde_json::to_string(&over).unwrap().len() as u64;
    store
        .record_activity(worker(), record.id.clone(), activity(vec![over]), T0 + 3)
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 3);
    assert!(
        length <= 8 * 1024,
        "omitted placeholder payload is {length} bytes"
    );
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    assert_eq!(
        stored.data,
        ActivityData::Omitted(protocol::OmittedData {
            omitted_bytes: original_payload_bytes,
        })
    );
    assert_eq!(stored.round_number, Some(2));
    let page = store
        .task_activity(record.id.clone(), None, 10)
        .await
        .unwrap();
    assert!(matches!(
        &page.items[3].data,
        ActivityData::Omitted(data) if data.omitted_bytes == original_payload_bytes
    ));
    assert_eq!(page.items[3].round_number, Some(2));

    // Replaying the normalized raw uploads is a no-op (no double marker or rewrite).
    let replay = store
        .record_activity(worker(), record.id, activity(vec![bogus]), T0 + 4)
        .await
        .unwrap();
    assert!(!replay.0.changed);
}

#[tokio::test]
async fn filtered_lifecycle_attribution_conflicts_are_rejected_and_roll_back_the_batch() {
    use protocol::{LifecyclePhase as Phase, LifecycleScope as Scope};

    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("conflict-filter"), "conflict-filter").await;

    // Seed stored seqs with immutable attribution: Some(1), Some(1), and None.
    let mut first = prompt(0, "stored one");
    first.round_number = Some(1);
    let mut second = prompt(1, "stored one too");
    second.round_number = Some(1);
    let third = prompt(2, "stored unknown");
    store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![first, second, third]),
            T0,
        )
        .await
        .unwrap();

    let cases = [
        (0u64, Some(1u32), Some(2u32)),
        (1, Some(1), None),
        (2, None, Some(1)),
    ];
    for (offset, (seq, stored_round, incoming_round)) in cases.into_iter().enumerate() {
        let mut conflict = lifecycle_item(seq, Scope::Turn, Phase::Start, None, None, None);
        conflict.round_number = incoming_round;
        let before = prompt(20 + offset as u64, "before conflict must roll back");
        let after = prompt(30 + offset as u64, "after conflict must not commit");
        let run = RunRecord {
            executor_kind: protocol::ExecutorKind::Claude,
            model: Some("must-not-commit".into()),
            session_id: None,
            started_at_ms: None,
            ended_at_ms: None,
            end_outcome: None,
        };
        let refused = store
            .record_activity(
                worker(),
                record.id.clone(),
                ActivityUploadRequest {
                    run: Some(run),
                    items: vec![before, conflict, after],
                },
                T0 + 10 + offset as i64,
            )
            .await;
        assert!(
            matches!(refused, Err(StoreError::InvalidInput(_))),
            "stored {stored_round:?} vs incoming {incoming_round:?} must conflict"
        );
        let page = store
            .task_activity(record.id.clone(), None, 100)
            .await
            .unwrap();
        assert_eq!(
            page.items.iter().map(|item| item.seq).collect::<Vec<_>>(),
            vec![0, 1, 2],
            "the whole batch rolls back"
        );
        let detail = store.get_task(record.id.clone()).await.unwrap();
        assert!(
            detail.run.is_none(),
            "a conflicting batch never merges its run record"
        );
        assert_eq!(detail.activity_count, 3);
    }
}

#[tokio::test]
async fn narrow_preview_budget_window_keeps_output_instead_of_clearing_it() {
    let home = tempfile::tempdir().unwrap();
    let database = home.path().join("hub/hub.sqlite");
    let store = HubStore::open(&database).unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("narrow-window"), "narrow-window").await;

    let large = format!("HEAD{}TAIL", "a".repeat(120_000));
    let mut probe = tool_item(0, large.clone(), Some(serde_json::json!({"command": ""})));
    let minimum = if let ActivityData::ToolCall(data) = &mut probe.data {
        data.bound_output_preview();
        let minimum = data
            .minimum_output_preview_budget()
            .expect("preview marker budget");
        assert!(data.fit_output_preview(minimum));
        minimum
    } else {
        panic!("tool call");
    };
    let minimal_payload = serde_json::to_string(&probe).unwrap().len();
    assert!(minimal_payload + 11 < 8 * 1024);
    // Leave only an 11-byte raw-level window above the marker minimum: the old search
    // misread the below-minimum `false` as "budget too large" and cleared the output.
    let filler = 8 * 1024 - minimal_payload - 11;
    let item = tool_item(
        0,
        large.clone(),
        Some(serde_json::json!({"command": "x".repeat(filler)})),
    );
    assert!(minimum > 0);

    store
        .record_activity(worker(), record.id.clone(), activity(vec![item]), T0)
        .await
        .unwrap();
    let (length, payload) = persisted_payload(&database, record.id.as_str(), 0);
    assert!(length <= 8 * 1024, "payload is {length} bytes");
    let stored: ActivityItem = serde_json::from_str(&payload).unwrap();
    let ActivityData::ToolCall(data) = &stored.data else {
        panic!("narrow window must keep the tool call");
    };
    let preview = data
        .output
        .as_deref()
        .expect("narrow window must retain an output preview, not clear it");
    assert!(preview.starts_with("HEAD"), "{preview:?}");
    assert!(preview.ends_with("TAIL"), "{preview:?}");
    assert_eq!(preview.matches("[truncated ").count(), 1, "{preview:?}");
    assert_eq!(data.truncated, Some(true));
    assert_eq!(data.original_bytes, Some(large.len() as u64));
}
