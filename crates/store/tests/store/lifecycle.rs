//! Ordered lifecycle reports, Round boundaries, protected claims, and canonical output.

use crate::support::*;

fn starting(request_id: &str, seq: u64, now_ms: i64) -> LifecycleReport {
    report(
        seq,
        now_ms,
        LifecycleEvent::Starting {
            request_id: request_id.into(),
        },
    )
}

fn begin(seq: u64, round_number: u32, request_id: Option<&str>, now_ms: i64) -> LifecycleReport {
    report(
        seq,
        now_ms,
        LifecycleEvent::Begin {
            round_number,
            request_id: request_id.map(str::to_owned),
        },
    )
}

fn rejected(seq: u64, request_id: Option<&str>, now_ms: i64) -> LifecycleReport {
    report(
        seq,
        now_ms,
        LifecycleEvent::Rejected {
            request_id: request_id.map(str::to_owned),
        },
    )
}

fn closing(seq: u64, now_ms: i64) -> LifecycleReport {
    report(seq, now_ms, LifecycleEvent::Closing)
}

fn settle_event(
    seq: u64,
    round_number: u32,
    reason: RoundEndReason,
    output: Option<ActivityItem>,
    now_ms: i64,
) -> LifecycleReport {
    report(
        seq,
        now_ms,
        LifecycleEvent::Settle {
            round_number,
            reason,
            output: output.map(Box::new),
            usage: None,
            progress: None,
        },
    )
}

async fn running(store: &HubStore, key: &str) -> TaskId {
    let record = submit(store, key, manual_definition(key)).await;
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), record.id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    record.id
}

#[tokio::test]
async fn lifecycle_reports_are_ordered_idempotent_and_conflict_checked() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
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
    store
        .report_lifecycle(worker(), id.clone(), settle_idle(2, 1, T0), T0)
        .await
        .unwrap();
    let stale = store
        .report_lifecycle(worker(), id, begin_first(T0), T0)
        .await;
    assert!(matches!(stale, Err(StoreError::StaleWrite)));
}

#[tokio::test]
async fn a_lost_finish_ack_is_recoverable_after_the_claim_is_released() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = submit(&store, "lost-ack", definition("lost")).await;
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    let finish = finish_at(1, T0);
    let first = store
        .report_lifecycle(worker(), record.id.clone(), finish.clone(), T0)
        .await
        .unwrap()
        .0;
    assert!(!first.duplicate);
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        detail.state,
        protocol::TaskState::Execution(TaskStatus::Finished)
    );
    assert_eq!(detail.claim_released_at_ms, Some(T0));

    // The ACK was lost: replaying the exact same report must still succeed as a duplicate and
    // must not attempt a second transition or leak the Slot's fate.
    let replay = store
        .report_lifecycle(worker(), record.id.clone(), finish, T0)
        .await
        .unwrap()
        .0;
    assert!(replay.duplicate);
    // A different report on the released claim is refused.
    let extra = store
        .report_lifecycle(worker(), record.id, closing(2, T0), T0)
        .await;
    assert!(matches!(extra, Err(StoreError::InvalidTransition)));
}

#[tokio::test]
async fn rejected_idle_input_creates_no_round_and_returns_to_idle() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "no-start").await;
    // Settle Round 1 idle, then accept an idle input that the driver rejects.
    store
        .report_lifecycle(worker(), id.clone(), settle_idle(2, 1, T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), id.clone(), starting("req-1", 3, T0), T0)
        .await
        .unwrap();
    // A mismatched no-start request is refused.
    let mismatch = store
        .report_lifecycle(worker(), id.clone(), rejected(4, Some("other"), T0), T0)
        .await;
    assert!(matches!(mismatch, Err(StoreError::InvalidTransition)));
    store
        .report_lifecycle(worker(), id.clone(), rejected(4, Some("req-1"), T0), T0)
        .await
        .unwrap();
    let detail = store.get_task(id.clone()).await.unwrap();
    assert_eq!(
        detail.state,
        protocol::TaskState::Execution(TaskStatus::Idle)
    );
    assert_eq!(detail.last_rejected_request_id.as_deref(), Some("req-1"));
    let rounds = store.task_rounds(id, None, 20).await.unwrap();
    assert_eq!(rounds.rounds.len(), 1, "rejected input opens no Round");
}

#[tokio::test]
async fn a_second_round_requires_an_accepted_idle_start() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "second-round").await;
    store
        .report_lifecycle(worker(), id.clone(), settle_idle(2, 1, T0), T0)
        .await
        .unwrap();

    // A Begin directly from `idle` is refused: the serialized driver must first accept input.
    let direct = store
        .report_lifecycle(worker(), id.clone(), begin(3, 2, None, T0), T0)
        .await;
    assert!(matches!(direct, Err(StoreError::InvalidTransition)));
    // An accepted idle input moves to `starting`; the Begin must name it exactly.
    store
        .report_lifecycle(worker(), id.clone(), starting("req-2", 3, T0), T0)
        .await
        .unwrap();
    let wrong = store
        .report_lifecycle(worker(), id.clone(), begin(4, 2, Some("other"), T0), T0)
        .await;
    assert!(matches!(wrong, Err(StoreError::InvalidTransition)));
    store
        .report_lifecycle(worker(), id.clone(), begin(4, 2, Some("req-2"), T0), T0)
        .await
        .unwrap();
    let detail = store.get_task(id.clone()).await.unwrap();
    assert_eq!(
        detail.state,
        protocol::TaskState::Execution(TaskStatus::Running)
    );
    let round = store.task_round(id.clone(), 2).await.unwrap();
    assert_eq!(round.summary.request_id.as_deref(), Some("req-2"));
    // A duplicate Begin for an already open Round is refused by the numbering rule.
    let overlap = store
        .report_lifecycle(worker(), id, begin(5, 2, None, T0), T0)
        .await;
    assert!(matches!(overlap, Err(StoreError::InvalidTransition)));
}

#[tokio::test]
async fn close_drains_accepted_work_and_never_returns_to_idle() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "drain").await;
    store
        .report_lifecycle(worker(), id.clone(), settle_idle(2, 1, T0), T0)
        .await
        .unwrap();
    // An accepted idle input is pending when Close latches; its work still begins.
    store
        .report_lifecycle(worker(), id.clone(), starting("req-drain", 3, T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), id.clone(), closing(4, T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), id.clone(), begin(5, 2, Some("req-drain"), T0), T0)
        .await
        .unwrap();
    let detail = store.get_task(id.clone()).await.unwrap();
    assert_eq!(
        detail.state,
        protocol::TaskState::Execution(TaskStatus::Closing)
    );
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(6, 2, RoundEndReason::Closed, None, T0),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Closing),
        "a Close drain never exposes idle"
    );
    store
        .report_lifecycle(worker(), id.clone(), finish_at(7, T0), T0)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(id).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Finished)
    );
}

#[tokio::test]
async fn finish_requires_no_open_round_even_after_cancellation_and_keeps_the_claim() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "protected").await;
    let outcome = store
        .cancel_task(
            "cancel".into(),
            id.clone(),
            cancel_request(),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    assert_eq!(outcome.0.status, Some(TaskStatus::Cancelled));
    // Cancellation keeps the protective claim, so the Slot stays busy.
    let detail = store.get_task(id.clone()).await.unwrap();
    assert_eq!(
        detail.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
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
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(2, 1, RoundEndReason::Cancelled, None, T0),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
    store
        .report_lifecycle(worker(), id.clone(), finish_at(3, T0), T0)
        .await
        .unwrap();
    let after = store.get_task(id).await.unwrap();
    assert_eq!(
        after.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
    assert_eq!(
        after.claim_released_at_ms,
        Some(T0),
        "Finish releases the Slot"
    );
}

#[tokio::test]
async fn settle_carries_the_canonical_same_round_output() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "output").await;

    // A wrong-round output is refused.
    let mut mislabeled = output(10, "final answer");
    mislabeled.round_number = Some(2);
    let wrong_round = store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(2, 1, RoundEndReason::Idle, Some(mislabeled), T0),
            T0,
        )
        .await;
    assert!(matches!(wrong_round, Err(StoreError::InvalidInput(_))));

    // A non-final kind is not a canonical Round output.
    let mut not_final = ActivityItem::new(
        11,
        ActivityData::Reasoning(protocol::ReasoningData {
            status: ActivityStatus::Completed,
            text: Some("thinking".into()),
            display_summary: None,
            duration_ms: None,
            estimated_tokens: None,
        }),
    );
    not_final.round_number = Some(1);
    let refused = store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(2, 1, RoundEndReason::Idle, Some(not_final), T0),
            T0,
        )
        .await;
    assert!(matches!(refused, Err(StoreError::InvalidInput(_))));

    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(
                2,
                1,
                RoundEndReason::Idle,
                Some(output(12, "final answer")),
                T0,
            ),
            T0,
        )
        .await
        .unwrap();
    let round = store.task_round(id.clone(), 1).await.unwrap();
    assert_eq!(round.result.as_deref(), Some("final answer"));
    assert!(round.summary.has_result);

    // Ordinary late telemetry cannot rewrite the frozen canonical output.
    let rewrite = store
        .record_activity(
            worker(),
            id.clone(),
            activity(vec![output(12, "replacement")]),
            T0,
        )
        .await;
    assert!(matches!(rewrite, Err(StoreError::LifecycleConflict)));
    let page = store.task_activity(id, None, 20, Some(1)).await.unwrap();
    assert_eq!(page.items[0].round_number, Some(1));
}

#[tokio::test]
async fn settlement_may_complete_an_earlier_partial_output_identity() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "partial").await;

    // The Worker first uploaded the assistant message while it was still running.
    let mut partial = prompt_for(7, 1, "draft");
    if let ActivityData::Message(message) = &mut partial.data {
        message.status = ActivityStatus::Running;
    }
    store
        .record_activity(worker(), id.clone(), activity(vec![partial]), T0)
        .await
        .unwrap();

    // Settlement completes the same identity (same seq) with the final message.
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(
                2,
                1,
                RoundEndReason::Idle,
                Some(prompt_for(7, 1, "complete")),
                T0,
            ),
            T0,
        )
        .await
        .unwrap();
    let round = store.task_round(id, 1).await.unwrap();
    assert_eq!(round.result.as_deref(), Some("complete"));
}

#[tokio::test]
async fn settle_progress_with_an_equal_stamp_and_identical_payload_is_accepted() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "settle-progress").await;
    store
        .record_progress(worker(), id.clone(), progress(100, "work"), T0)
        .await
        .unwrap();
    let mut settle_message = settle_event(2, 1, RoundEndReason::Idle, None, T0);
    if let LifecycleEvent::Settle { progress, .. } = &mut settle_message.event {
        *progress = Some(progress_for(100, 1, "work"));
    }
    store
        .report_lifecycle(worker(), id.clone(), settle_message, T0)
        .await
        .expect("an equal stamp with identical payload is not stale");
    let round = store.task_round(id, 1).await.unwrap();
    assert_eq!(round.progress.expect("stored")[0].title, "work");
}

#[tokio::test]
async fn rounds_page_ascending_and_derive_task_stats() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "round-pages").await;
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(2, 1, RoundEndReason::Idle, Some(output(5, "one")), T0),
            T0,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), id.clone(), starting("req", 3, T0 + 1), T0 + 1)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            begin(4, 2, Some("req"), T0 + 1),
            T0 + 1,
        )
        .await
        .unwrap();

    let page = store.task_rounds(id.clone(), None, 1).await.unwrap();
    assert_eq!(page.rounds.len(), 1);
    assert_eq!(page.rounds[0].number, 1);
    assert_eq!(page.next_after, Some(1));
    let next = store
        .task_rounds(id.clone(), page.next_after, 20)
        .await
        .unwrap();
    assert_eq!(next.rounds[0].number, 2);
    assert!(next.rounds[0].ended_at_ms.is_none());

    let detail = store.get_task(id).await.unwrap();
    assert_eq!(detail.rounds.current, Some(2));
    assert_eq!(detail.rounds.observed, 2);
    assert_eq!(detail.rounds.settled, 1);
    assert!(detail.rounds.usage.is_none(), "unknown usage is not zero");
}

#[tokio::test]
async fn a_cancelled_claim_still_blocks_its_slot_until_finish() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "holding").await;
    store
        .cancel_task(
            "c".into(),
            id.clone(),
            cancel_request(),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    assert_eq!(
        store.list_workers(Default::default()).await.unwrap()[0].active_tasks,
        1
    );
    // A Closing signal may already have been durably queued when cancellation won.
    store
        .report_lifecycle(worker(), id.clone(), closing(2, T0), T0)
        .await
        .unwrap();
    let other = submit(&store, "other", definition("other")).await;
    let refused = store.claim_task(worker(), claim(&other.id), T0).await;
    assert!(
        matches!(refused, Err(StoreError::InvalidTransition)),
        "a protective claim retains its Slot: {refused:?}"
    );
    assert_eq!(
        store.get_task(other.id).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
}

#[tokio::test]
async fn a_round_output_from_another_task_is_never_associated() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let first = running(&store, "first-task").await;
    store
        .record_inventory(worker(), inventory(&["shell"], 2), T0)
        .await
        .unwrap();
    let second = submit(&store, "second-task", definition("second-task"))
        .await
        .id;
    store
        .claim_task(worker(), claim_slot(&second, "slot-2"), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), second.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    // Activity rows are keyed by (taskId, seq), so the same seq in another Task is independent.
    store
        .record_activity(
            worker(),
            first.clone(),
            activity(vec![output(3, "first")]),
            T0,
        )
        .await
        .unwrap();
    store
        .record_activity(
            worker(),
            second.clone(),
            activity(vec![output(3, "second")]),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .task_activity(first, None, 10, None)
            .await
            .unwrap()
            .items[0]
            .data,
        ActivityData::Output(protocol::OutputData {
            text: "first".into()
        })
    );
    assert_eq!(
        store
            .task_activity(second, None, 10, None)
            .await
            .unwrap()
            .items[0]
            .data,
        ActivityData::Output(protocol::OutputData {
            text: "second".into()
        })
    );
}

#[tokio::test]
async fn automatic_completion_cannot_enter_idle_or_reuse_the_claim() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let task = claimed(&store, definition("auto"), "auto").await;
    let err = store
        .report_lifecycle(worker(), task.id.clone(), settle_idle(2, 1, T0 + 1), T0 + 2)
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::InvalidTransition));
    let still_running = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(still_running.rounds.current, Some(1));
    settle(&store, &task.id, T0 + 5).await;
    let finished = store.get_task(task.id).await.unwrap();
    assert_eq!(finished.rounds.settled, 1);
    assert!(finished.claim_released_at_ms.is_some());
}
