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
        usage: Some(Usage {
            input_tokens: Some(12),
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
        }),
    };
    let second = store
        .record_activity(
            worker(),
            record.id.clone(),
            ActivityUploadRequest {
                run: Some(run.clone()),
                items: vec![completed],
                summary: Some("done".into()),
            },
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(second.0.changed);

    // A later run record without a usage value keeps the stored usage.
    let partial = RunRecord {
        usage: None,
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
                summary: None,
            },
            T0 + 2,
        )
        .await
        .unwrap();

    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(detail.activity_count, 2);
    assert_eq!(detail.deliverable.summary.as_deref(), Some("done"));
    let run = detail.run.expect("run record");
    assert_eq!(run.model.as_deref(), Some("claude-test"));
    assert_eq!(run.ended_at_ms, Some(T0 + 5));
    assert_eq!(run.usage.unwrap().input_tokens, Some(12));

    let page = store.task_activity(record.id, None, 100).await.unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].kind, ActivityKind::Message);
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
        kind: ActivityKind::Reasoning,
        data: ActivityData::Reasoning(ReasoningData {
            status: ActivityStatus::Completed,
            text: Some("Inspect the configuration before changing it".into()),
            display_summary: Some("Plan the change".into()),
            duration_ms: Some(1200),
            estimated_tokens: Some(40),
        }),
        source_type: None,
        source_subtype: None,
        source_id: None,
        parent_seq: None,
        timestamp_ms: None,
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
    assert_eq!(page.items, vec![stored.clone()]);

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
    assert_eq!(page.items, vec![revised]);
}

#[tokio::test]
async fn activity_pages_are_ordered_and_truncated() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("page"), "page").await;
    let items = (0..5).map(|seq| prompt(seq, "x")).collect();
    store
        .record_activity(worker(), record.id.clone(), activity(items), T0)
        .await
        .unwrap();
    let page = store
        .task_activity(record.id.clone(), None, 2)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.truncated);
    assert_eq!(page.next_seq, Some(1));
    let next = store
        .task_activity(record.id, page.next_seq, 2)
        .await
        .unwrap();
    assert_eq!(next.items[0].seq, 2);
}

#[tokio::test]
async fn activity_rejects_out_of_range_sequence_and_usage_without_partial_writes() {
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
    let events = store.list_events_after(0, 100, 10_000).await.unwrap();
    assert!(
        events.iter().all(|event| event.kind != "task.activity"),
        "a rejected upload emits no event"
    );

    // The same holds when the item is valid but a usage counter in the run record is not.
    let run = RunRecord {
        executor_kind: protocol::ExecutorKind::Claude,
        model: None,
        session_id: None,
        started_at_ms: None,
        ended_at_ms: None,
        end_outcome: None,
        usage: Some(Usage {
            input_tokens: Some(u64::MAX),
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
        }),
    };
    let out_of_range_usage = store
        .record_activity(
            worker(),
            record.id.clone(),
            ActivityUploadRequest {
                run: Some(run),
                items: vec![prompt(1, "stored")],
                summary: None,
            },
            T0 + 1,
        )
        .await;
    assert!(matches!(
        out_of_range_usage,
        Err(StoreError::InvalidInput(_))
    ));
    let page = store
        .task_activity(record.id.clone(), None, 100)
        .await
        .unwrap();
    assert!(
        page.items.is_empty(),
        "the earlier item rolled back with the usage"
    );
    assert_eq!(store.get_task(record.id).await.unwrap().activity_count, 0);
    let events = store.list_events_after(0, 100, 10_000).await.unwrap();
    assert!(events.iter().all(|event| event.kind != "task.activity"));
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
        usage: None,
    };
    let upload = |run: RunRecord| ActivityUploadRequest {
        run: Some(run),
        items: Vec::new(),
        summary: None,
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
            WorkerId::new("ZZZZZZZZZZZZ0000"),
            record.id,
            activity(vec![prompt(0, "x")]),
            T0,
        )
        .await;
    assert!(matches!(refused, Err(StoreError::Unauthorized)));
}
