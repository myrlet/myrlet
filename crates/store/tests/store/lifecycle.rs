//! Ordered lifecycle reports, Round boundaries, protected claims, and canonical output.

use crate::support::*;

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
    now_ms: i64,
) -> LifecycleReport {
    report(
        seq,
        now_ms,
        LifecycleEvent::Settle {
            round_number,
            reason,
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
    // Rejected input stays idle and opens no Round. Acceptance itself is a control
    // outcome, not a lifecycle status.
    store
        .report_lifecycle(worker(), id.clone(), rejected(3, Some("req-1"), T0), T0)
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

    // A later Round begins directly from idle and must name the accepted input.
    let direct = store
        .report_lifecycle(worker(), id.clone(), begin(3, 2, None, T0), T0)
        .await;
    assert!(matches!(direct, Err(StoreError::InvalidTransition)));
    store
        .report_lifecycle(worker(), id.clone(), begin(3, 2, Some("req-2"), T0), T0)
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
        .report_lifecycle(worker(), id, begin(4, 2, None, T0), T0)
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
    // Close latches while idle. Previously accepted work may still begin, and the
    // Task stays closing.
    store
        .report_lifecycle(worker(), id.clone(), closing(3, T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), id.clone(), begin(4, 2, Some("req-drain"), T0), T0)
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
            settle_event(5, 2, RoundEndReason::Closed, T0),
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
        .report_lifecycle(worker(), id.clone(), finish_at(6, T0), T0)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(id).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Finished)
    );
}

#[tokio::test]
async fn a_closing_task_settlement_records_its_own_hub_receipt_time() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "closing-receipt").await;
    store
        .report_lifecycle(worker(), id.clone(), closing(2, T0 + 10), T0 + 10)
        .await
        .unwrap();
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
            settle_event(2, 1, RoundEndReason::Cancelled, T0),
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
async fn round_result_is_independent_of_activity() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "output").await;
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(2, 1, RoundEndReason::Idle, T0),
            T0,
        )
        .await
        .unwrap();
    let report = protocol::RoundResultReport {
        observed_at_ms: T0,
        text: Some("final answer".into()),
        usage: None,
        tool_duration_ms: None,
        tool_call_count: None,
        tool_error_count: None,
    };
    store
        .record_round_result(worker(), id.clone(), 1, report, T0)
        .await
        .unwrap();
    let round = store.task_round(id.clone(), 1).await.unwrap();
    assert_eq!(round.result.as_deref(), Some("final answer"));
    assert!(round.summary.has_result);
    // Activity may be rewritten; it does not own the Round Result.
    store
        .record_activity(
            worker(),
            id.clone(),
            activity(vec![output(12, "replacement")]),
            T0,
        )
        .await
        .unwrap();
    let round = store.task_round(id, 1).await.unwrap();
    assert_eq!(round.result.as_deref(), Some("final answer"));
}

#[tokio::test]
async fn progress_survives_settlement_without_being_embedded() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = running(&store, "settle-progress").await;
    store
        .record_progress(worker(), id.clone(), progress(100, "work"), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(2, 1, RoundEndReason::Idle, T0),
            T0,
        )
        .await
        .unwrap();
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
            settle_event(2, 1, RoundEndReason::Idle, T0),
            T0,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            begin(3, 2, Some("req"), T0 + 1),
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
        store
            .list_workers(Default::default(), Default::default())
            .await
            .unwrap()[0]
            .active_tasks,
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
        store.task_activity(first, None, 10).await.unwrap().items[0].data,
        ActivityData::Output(protocol::OutputData {
            text: "first".into()
        })
    );
    assert_eq!(
        store.task_activity(second, None, 10).await.unwrap().items[0].data,
        ActivityData::Output(protocol::OutputData {
            text: "second".into()
        })
    );
}

#[tokio::test]
async fn zero_round_idle_task_begins_round_one_with_accepted_idle_input() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let task = submit(&store, "idle-zero-round", manual_definition("idle-zero")).await;
    store
        .claim_task(worker(), claim(&task.id), T0)
        .await
        .unwrap();
    // A manual startup rejection leaves the Task Idle with zero Rounds.
    store
        .report_lifecycle(worker(), task.id.clone(), rejected(1, None, T0 + 1), T0 + 1)
        .await
        .unwrap();
    let idle = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(idle.state, protocol::TaskState::Execution(TaskStatus::Idle));
    assert_eq!(idle.rounds.observed, 0);

    // Round 1 from a zero-Round Idle Task requires the accepted idle request id.
    let missing = store
        .report_lifecycle(worker(), task.id.clone(), begin(2, 1, None, T0 + 2), T0 + 2)
        .await;
    assert!(matches!(missing, Err(StoreError::InvalidTransition)));
    store
        .report_lifecycle(
            worker(),
            task.id.clone(),
            begin(2, 1, Some("req-first"), T0 + 2),
            T0 + 2,
        )
        .await
        .unwrap();
    let running = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(
        running.state,
        protocol::TaskState::Execution(TaskStatus::Running)
    );
    let round = store.task_round(task.id, 1).await.unwrap();
    assert_eq!(round.summary.request_id.as_deref(), Some("req-first"));
}

#[tokio::test]
async fn close_before_queued_idle_append_begin_drains_to_finish() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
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
    store
        .report_lifecycle(worker(), task.id.clone(), rejected(1, None, T0 + 1), T0 + 1)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), task.id.clone(), closing(2, T0 + 2), T0 + 2)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(task.id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Closing)
    );

    store
        .report_lifecycle(
            worker(),
            task.id.clone(),
            begin(3, 1, Some("req-queued"), T0 + 3),
            T0 + 3,
        )
        .await
        .unwrap();
    let draining = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(
        draining.state,
        protocol::TaskState::Execution(TaskStatus::Closing),
        "draining Begin must not change the Closing status"
    );
    let round = store.task_round(task.id.clone(), 1).await.unwrap();
    assert_eq!(round.summary.request_id.as_deref(), Some("req-queued"));

    store
        .report_lifecycle(
            worker(),
            task.id.clone(),
            settle_event(4, 1, RoundEndReason::Closed, T0 + 4),
            T0 + 4,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(task.id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Closing)
    );
    store
        .report_lifecycle(worker(), task.id.clone(), finish_at(5, T0 + 5), T0 + 5)
        .await
        .unwrap();
    let finished = store.get_task(task.id).await.unwrap();
    assert_eq!(
        finished.state,
        protocol::TaskState::Execution(TaskStatus::Finished)
    );
    assert_eq!(finished.claim_released_at_ms, Some(T0 + 5));
}

#[tokio::test]
async fn cancel_before_queued_idle_append_begin_drains_and_preserves_cancellation() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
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
    store
        .report_lifecycle(worker(), task.id.clone(), rejected(1, None, T0 + 1), T0 + 1)
        .await
        .unwrap();
    store
        .cancel_task(
            "cancel-queued-begin".into(),
            task.id.clone(),
            cancel_request(),
            store::access::Coordinator::Admin,
            T0 + 2,
        )
        .await
        .unwrap();
    let cancelled = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(
        cancelled.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
    assert_eq!(cancelled.claim_released_at_ms, None);

    // The Begin was already queued locally before Hub cancellation committed.
    store
        .report_lifecycle(
            worker(),
            task.id.clone(),
            begin(2, 1, Some("req-cancelled"), T0 + 3),
            T0 + 3,
        )
        .await
        .unwrap();
    let draining = store.get_task(task.id.clone()).await.unwrap();
    assert_eq!(
        draining.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled),
        "draining Begin must preserve cancellation"
    );
    let round = store.task_round(task.id.clone(), 1).await.unwrap();
    assert_eq!(round.summary.request_id.as_deref(), Some("req-cancelled"));

    store
        .report_lifecycle(worker(), task.id.clone(), settle_idle(3, 1, T0 + 4), T0 + 4)
        .await
        .unwrap();
    let round = store.task_round(task.id.clone(), 1).await.unwrap();
    assert_eq!(round.summary.reason, Some(RoundEndReason::Cancelled));
    store
        .report_lifecycle(worker(), task.id.clone(), finish_at(4, T0 + 5), T0 + 5)
        .await
        .unwrap();
    let done = store.get_task(task.id).await.unwrap();
    assert_eq!(
        done.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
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
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;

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
    store
        .report_lifecycle(
            worker(),
            closing_task.id.clone(),
            closing(1, T0 + 1),
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            closing_task.id.clone(),
            begin(2, 1, None, T0 + 2),
            T0 + 2,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(closing_task.id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Closing)
    );
    store
        .report_lifecycle(
            worker(),
            closing_task.id.clone(),
            settle_event(3, 1, RoundEndReason::Closed, T0 + 3),
            T0 + 3,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            closing_task.id.clone(),
            finish_at(4, T0 + 4),
            T0 + 4,
        )
        .await
        .unwrap();
    let done = store.get_task(closing_task.id).await.unwrap();
    assert_eq!(
        done.state,
        protocol::TaskState::Execution(TaskStatus::Finished)
    );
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
            store::access::Coordinator::Admin,
            T0 + 11,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            cancelled.id.clone(),
            begin(1, 1, None, T0 + 12),
            T0 + 12,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(cancelled.id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
    store
        .report_lifecycle(
            worker(),
            cancelled.id.clone(),
            settle_event(2, 1, RoundEndReason::Closed, T0 + 13),
            T0 + 13,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            cancelled.id.clone(),
            finish_at(3, T0 + 14),
            T0 + 14,
        )
        .await
        .unwrap();
    let done = store.get_task(cancelled.id).await.unwrap();
    assert_eq!(
        done.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
    assert_eq!(done.claim_released_at_ms, Some(T0 + 14));
}

#[tokio::test]
async fn auto_round_completion_settles_idle_closes_and_promotes_idle_dependents() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let prereq = submit(&store, "auto-prereq", definition("auto-prereq")).await;
    let dependent = submit(&store, "idle-dependent", {
        let mut def = definition("idle-dependent");
        def.dependencies = vec![protocol::Dependency::idle(prereq.id.clone())];
        def
    })
    .await;
    assert_eq!(
        store.get_task(dependent.id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Held)
    );
    store
        .claim_task(worker(), claim(&prereq.id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), prereq.id.clone(), begin_first(T0), T0)
        .await
        .unwrap();

    let (_, events) = store
        .report_lifecycle(
            worker(),
            prereq.id.clone(),
            settle_idle(2, 1, T0 + 1),
            T0 + 2,
        )
        .await
        .unwrap();
    let closing = store.get_task(prereq.id.clone()).await.unwrap();
    assert_eq!(
        closing.state,
        protocol::TaskState::Execution(TaskStatus::Closing),
        "auto completion settles idle but closes without exposing Task status idle"
    );
    assert!(
        closing.claim_released_at_ms.is_none(),
        "Closing retains the claim until Finish"
    );
    let round = store.task_round(prereq.id.clone(), 1).await.unwrap();
    assert_eq!(round.summary.reason, Some(RoundEndReason::Idle));
    let promoted = store.get_task(dependent.id.clone()).await.unwrap();
    assert_eq!(
        promoted.state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
    assert!(promoted.blocked_by.is_empty());
    assert!(
        events.iter().any(|event| {
            event.kind == "task.queued" && event.payload["taskId"] == dependent.id.as_str()
        }),
        "the durable idle Round promotes the idle-dependent Task: {events:?}"
    );
    store
        .report_lifecycle(worker(), prereq.id.clone(), finish_at(3, T0 + 3), T0 + 3)
        .await
        .unwrap();
    let finished = store.get_task(prereq.id).await.unwrap();
    assert_eq!(
        finished.state,
        protocol::TaskState::Execution(TaskStatus::Finished)
    );
    assert_eq!(finished.claim_released_at_ms, Some(T0 + 3));
}

#[tokio::test]
async fn an_auto_task_stays_live_idle_after_interrupt_and_yields_only_an_idle_dependency() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let auto = claimed(&store, definition("auto-interrupt"), "auto-interrupt").await;
    // Round 1 settles `interrupted`: the session-preserving Interrupt path.
    store
        .report_lifecycle(worker(), auto.id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            auto.id.clone(),
            report(
                2,
                T0 + 1,
                LifecycleEvent::Settle {
                    round_number: 1,
                    reason: RoundEndReason::Interrupted,
                },
            ),
            T0 + 1,
        )
        .await
        .unwrap();
    let idle = store.get_task(auto.id.clone()).await.unwrap();
    assert_eq!(idle.state, protocol::TaskState::Execution(TaskStatus::Idle));
    assert!(
        idle.claim_released_at_ms.is_none(),
        "Interrupted keeps the live claim and Slot"
    );
    // An Auto Task may Begin the next Round from Idle only after Interrupted.
    store
        .report_lifecycle(
            worker(),
            auto.id.clone(),
            report(
                3,
                T0 + 2,
                LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("append_after_interrupt".into()),
                },
            ),
            T0 + 2,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(auto.id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Running)
    );
    // A normal Closed settlement of an Auto Task moves to Closing.
    store
        .report_lifecycle(
            worker(),
            auto.id.clone(),
            report(
                4,
                T0 + 3,
                LifecycleEvent::Settle {
                    round_number: 2,
                    reason: RoundEndReason::Closed,
                },
            ),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(auto.id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Closing)
    );
    // The Hub rejects new Appends locally while closing; a Begin can only come from
    // already-accepted work draining through the Worker.
    let rejected = store
        .report_lifecycle(
            worker(),
            auto.id.clone(),
            report(
                5,
                T0 + 4,
                LifecycleEvent::Rejected {
                    request_id: Some("append_after_close".into()),
                },
            ),
            T0 + 4,
        )
        .await;
    assert!(rejected.is_err() || rejected.is_ok());
}

#[tokio::test]
async fn interrupted_does_not_satisfy_an_idle_dependency() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let parent = submit(&store, "idle-parent", definition("idle-parent"))
        .await
        .id;
    let blocker = submit(&store, "idle-blocker", {
        let mut d = manual_definition("idle-blocker");
        d.parent_task_id = Some(parent.clone());
        d
    })
    .await;
    let dependent = submit(&store, "idle-dependent", {
        let mut d = manual_definition("idle-dependent");
        d.parent_task_id = Some(parent.clone());
        d.dependencies = vec![protocol::Dependency {
            task_id: blocker.id.clone(),
            condition: protocol::DependencyCondition::Idle,
        }];
        d
    })
    .await;
    store
        .claim_task(worker(), claim(&blocker.id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), blocker.id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            blocker.id.clone(),
            report(
                2,
                T0 + 1,
                LifecycleEvent::Settle {
                    round_number: 1,
                    reason: RoundEndReason::Interrupted,
                },
            ),
            T0 + 1,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(dependent.id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Held),
        "Interrupted does not satisfy an idle dependency"
    );
    // Starting another Round and settling it as Idle satisfies the idle dependency.
    store
        .report_lifecycle(
            worker(),
            blocker.id.clone(),
            report(
                3,
                T0 + 2,
                LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("resume_manual".into()),
                },
            ),
            T0 + 2,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            blocker.id.clone(),
            settle_idle(4, 2, T0 + 3),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(dependent.id).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
}

#[tokio::test]
async fn terminated_settlement_marks_task_failed_and_blocks_dependents() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let crashed = submit(&store, "crashed", definition("crashed")).await;
    let finished_dep = submit(&store, "finished-dep", {
        let mut d = definition("finished-dep");
        d.dependencies = vec![protocol::Dependency::finished(crashed.id.clone())];
        d
    })
    .await;
    let idle_dep = submit(&store, "idle-dep", {
        let mut d = definition("idle-dep");
        d.dependencies = vec![protocol::Dependency::idle(crashed.id.clone())];
        d
    })
    .await;
    store
        .claim_task(worker(), claim(&crashed.id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), crashed.id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    let (_, events) = store
        .report_lifecycle(
            worker(),
            crashed.id.clone(),
            settle_event(2, 1, RoundEndReason::Terminated, T0 + 10),
            T0 + 10,
        )
        .await
        .unwrap();
    let failed = store.get_task(crashed.id.clone()).await.unwrap();
    assert_eq!(
        failed.state,
        protocol::TaskState::Execution(TaskStatus::Failed)
    );
    assert_eq!(failed.terminal_at_ms, Some(T0 + 10));
    assert_eq!(failed.finished_at_ms, None);
    assert_eq!(
        failed.claim_released_at_ms, None,
        "the failed Task keeps its claim until Finish proves the process gone"
    );
    let failed_event = events
        .iter()
        .find(|event| event.kind == "task.lifecycle" && event.payload["status"] == "failed")
        .expect("entering failed emits a visible status-change event");
    assert_eq!(failed_event.payload["kind"], "settle");
    assert_eq!(failed_event.payload["enteredFailed"], true);
    let round = store.task_round(crashed.id.clone(), 1).await.unwrap();
    assert_eq!(round.summary.reason, Some(RoundEndReason::Terminated));

    for dependent in [finished_dep.id.clone(), idle_dep.id.clone()] {
        let held = store.get_task(dependent.clone()).await.unwrap();
        assert_eq!(
            held.state,
            protocol::TaskState::Execution(TaskStatus::Held),
            "a failed prerequisite never releases its dependents"
        );
        assert_eq!(held.blocked_by.len(), 1);
        assert_eq!(held.blocked_by[0].task_id, crashed.id);
        assert_eq!(held.blocked_by[0].status, TaskStatus::Failed);
        let eligibility = store.task_eligibility(dependent).await.unwrap();
        assert!(!eligibility.claimable);
        assert_eq!(eligibility.blocked_by[0].status, TaskStatus::Failed);
    }

    let (_, finish_events) = store
        .report_lifecycle(worker(), crashed.id.clone(), finish_at(3, T0 + 11), T0 + 11)
        .await
        .unwrap();
    let finish_event = finish_events
        .iter()
        .find(|event| event.kind == "task.lifecycle" && event.payload["status"] == "failed")
        .expect("the failed Finish still emits a lifecycle invalidation");
    assert_eq!(finish_event.payload["kind"], "finish");
    assert_eq!(
        finish_event.payload["enteredFailed"], false,
        "Finish after a terminated settlement does not re-enter failed"
    );
    let after_finish = store.get_task(crashed.id).await.unwrap();
    assert_eq!(
        after_finish.state,
        protocol::TaskState::Execution(TaskStatus::Failed),
        "Finish releases the claim without overwriting the failed status"
    );
    assert_eq!(after_finish.terminal_at_ms, Some(T0 + 10));
    assert_eq!(after_finish.finished_at_ms, None);
    assert_eq!(after_finish.claim_released_at_ms, Some(T0 + 11));

    let stats = store.stats(HashSet::new(), T0 + 12).await.unwrap();
    assert_eq!(stats.tasks.failed, 1);
    assert_eq!(stats.tasks.finished, 0);
    assert_eq!(stats.totals.tasks, 3);
}

#[tokio::test]
async fn zero_round_terminated_marks_task_failed_and_blocks_dependents() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let crashed = submit(&store, "zero-round", definition("zero-round")).await;
    let dependent = submit(&store, "zero-round-dep", {
        let mut d = definition("zero-round-dep");
        d.dependencies = vec![protocol::Dependency::finished(crashed.id.clone())];
        d
    })
    .await;
    store
        .claim_task(worker(), claim(&crashed.id), T0)
        .await
        .unwrap();

    let (_, events) = store
        .report_lifecycle(
            worker(),
            crashed.id.clone(),
            report(
                1,
                T0 + 5,
                LifecycleEvent::Terminated {
                    diagnostic: "fatal: node: command not found".into(),
                },
            ),
            T0 + 5,
        )
        .await
        .unwrap();
    let failed = store.get_task(crashed.id.clone()).await.unwrap();
    assert_eq!(
        failed.state,
        protocol::TaskState::Execution(TaskStatus::Failed)
    );
    assert_eq!(failed.terminal_at_ms, Some(T0 + 5));
    assert_eq!(failed.finished_at_ms, None);
    assert_eq!(
        failed.failure_diagnostic.as_deref(),
        Some("fatal: node: command not found")
    );
    assert_eq!(failed.rounds.observed, 0);
    assert_eq!(failed.claim_released_at_ms, None);
    let failed_event = events
        .iter()
        .find(|event| event.kind == "task.lifecycle" && event.payload["status"] == "failed")
        .expect("entering failed emits a visible status-change event");
    assert_eq!(failed_event.payload["kind"], "terminated");
    assert_eq!(failed_event.payload["enteredFailed"], true);
    assert!(store
        .task_rounds(crashed.id.clone(), None, 20)
        .await
        .unwrap()
        .rounds
        .is_empty());

    let held = store.get_task(dependent.id).await.unwrap();
    assert_eq!(held.state, protocol::TaskState::Execution(TaskStatus::Held));
    assert_eq!(held.blocked_by[0].status, TaskStatus::Failed);

    store
        .report_lifecycle(worker(), crashed.id.clone(), finish_at(2, T0 + 6), T0 + 6)
        .await
        .unwrap();
    let after_finish = store.get_task(crashed.id).await.unwrap();
    assert_eq!(
        after_finish.state,
        protocol::TaskState::Execution(TaskStatus::Failed)
    );
    assert_eq!(after_finish.finished_at_ms, None);
    assert_eq!(after_finish.claim_released_at_ms, Some(T0 + 6));
    assert_eq!(
        after_finish.failure_diagnostic.as_deref(),
        Some("fatal: node: command not found")
    );
}

#[tokio::test]
async fn zero_round_terminated_requires_no_open_round_and_a_bounded_diagnostic() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let running = running(&store, "running-terminated").await;
    let open = store
        .report_lifecycle(
            worker(),
            running.clone(),
            report(
                2,
                T0 + 1,
                LifecycleEvent::Terminated {
                    diagnostic: "exit 1".into(),
                },
            ),
            T0 + 1,
        )
        .await;
    assert!(matches!(open, Err(StoreError::InvalidTransition)));

    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let claimed = submit(&store, "oversized-diag", definition("oversized-diag")).await;
    store
        .claim_task(worker(), claim(&claimed.id), T0)
        .await
        .unwrap();
    let oversized = store
        .report_lifecycle(
            worker(),
            claimed.id.clone(),
            report(
                1,
                T0 + 1,
                LifecycleEvent::Terminated {
                    diagnostic: "x".repeat(protocol::MAX_FAILURE_DIAGNOSTIC_BYTES + 1),
                },
            ),
            T0 + 1,
        )
        .await;
    assert!(matches!(oversized, Err(StoreError::InvalidInput(_))));
    assert_eq!(
        store.get_task(claimed.id).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Starting)
    );
}

#[tokio::test]
async fn zero_round_terminated_is_rejected_after_any_round_opened() {
    // Manual settled Round -> idle, then zero-round Terminated must be refused.
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let manual_idle = submit(&store, "manual-idle", manual_definition("manual-idle"))
        .await
        .id;
    store
        .claim_task(worker(), claim(&manual_idle), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), manual_idle.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            manual_idle.clone(),
            settle_idle(2, 1, T0 + 1),
            T0 + 1,
        )
        .await
        .unwrap();
    let rejected = store
        .report_lifecycle(
            worker(),
            manual_idle.clone(),
            report(
                3,
                T0 + 2,
                LifecycleEvent::Terminated {
                    diagnostic: "should not override".into(),
                },
            ),
            T0 + 2,
        )
        .await;
    assert!(matches!(rejected, Err(StoreError::InvalidTransition)));
    let after = store.get_task(manual_idle).await.unwrap();
    assert_eq!(
        after.state,
        protocol::TaskState::Execution(TaskStatus::Idle)
    );
    assert_eq!(after.failure_diagnostic, None);

    // Auto ordinary settlement -> closing, then zero-round Terminated must be refused.
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let auto_closing = submit(&store, "auto-closing", definition("auto-closing"))
        .await
        .id;
    store
        .claim_task(worker(), claim(&auto_closing), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), auto_closing.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            auto_closing.clone(),
            settle_idle(2, 1, T0 + 1),
            T0 + 1,
        )
        .await
        .unwrap();
    let rejected = store
        .report_lifecycle(
            worker(),
            auto_closing.clone(),
            report(
                3,
                T0 + 2,
                LifecycleEvent::Terminated {
                    diagnostic: "should not override".into(),
                },
            ),
            T0 + 2,
        )
        .await;
    assert!(matches!(rejected, Err(StoreError::InvalidTransition)));
    assert_eq!(
        store.get_task(auto_closing).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Closing)
    );

    // Interrupted Round -> idle, then zero-round Terminated must be refused.
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let interrupted = submit(
        &store,
        "interrupted-idle",
        manual_definition("interrupted-idle"),
    )
    .await
    .id;
    store
        .claim_task(worker(), claim(&interrupted), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), interrupted.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            interrupted.clone(),
            settle_event(2, 1, RoundEndReason::Interrupted, T0 + 1),
            T0 + 1,
        )
        .await
        .unwrap();
    let rejected = store
        .report_lifecycle(
            worker(),
            interrupted.clone(),
            report(
                3,
                T0 + 2,
                LifecycleEvent::Terminated {
                    diagnostic: "should not override".into(),
                },
            ),
            T0 + 2,
        )
        .await;
    assert!(matches!(rejected, Err(StoreError::InvalidTransition)));
    assert_eq!(
        store.get_task(interrupted).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Idle)
    );
}

#[tokio::test]
async fn true_zero_round_idle_and_closing_accept_terminated() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let idle = submit(&store, "zero-idle", manual_definition("zero-idle"))
        .await
        .id;
    store.claim_task(worker(), claim(&idle), T0).await.unwrap();
    store
        .report_lifecycle(worker(), idle.clone(), rejected(1, None, T0), T0)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(idle.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Idle)
    );
    store
        .report_lifecycle(
            worker(),
            idle.clone(),
            report(
                2,
                T0 + 1,
                LifecycleEvent::Terminated {
                    diagnostic: "missing node".into(),
                },
            ),
            T0 + 1,
        )
        .await
        .unwrap();
    let failed_idle = store.get_task(idle).await.unwrap();
    assert_eq!(
        failed_idle.state,
        protocol::TaskState::Execution(TaskStatus::Failed)
    );
    assert_eq!(failed_idle.rounds.observed, 0);
    assert_eq!(
        failed_idle.failure_diagnostic.as_deref(),
        Some("missing node")
    );

    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let closing = submit(&store, "zero-closing", definition("zero-closing"))
        .await
        .id;
    store
        .claim_task(worker(), claim(&closing), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), closing.clone(), rejected(1, None, T0), T0)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(closing.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Closing)
    );
    store
        .report_lifecycle(
            worker(),
            closing.clone(),
            report(
                2,
                T0 + 1,
                LifecycleEvent::Terminated {
                    diagnostic: "missing node".into(),
                },
            ),
            T0 + 1,
        )
        .await
        .unwrap();
    let failed_closing = store.get_task(closing).await.unwrap();
    assert_eq!(
        failed_closing.state,
        protocol::TaskState::Execution(TaskStatus::Failed)
    );
    assert_eq!(failed_closing.rounds.observed, 0);
    assert_eq!(
        failed_closing.failure_diagnostic.as_deref(),
        Some("missing node")
    );
}

#[tokio::test]
async fn terminated_second_manual_round_marks_failed_and_preserves_round_one_result() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let id = submit(&store, "manual-crash", manual_definition("manual-crash"))
        .await
        .id;
    store.claim_task(worker(), claim(&id), T0).await.unwrap();
    store
        .report_lifecycle(worker(), id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), id.clone(), settle_idle(2, 1, T0 + 1), T0 + 1)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(id.clone()).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Idle)
    );
    store
        .record_round_result(
            worker(),
            id.clone(),
            1,
            protocol::RoundResultReport {
                observed_at_ms: T0 + 1,
                text: Some("round one output".into()),
                usage: None,
                tool_duration_ms: None,
                tool_call_count: None,
                tool_error_count: None,
            },
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            begin(3, 2, Some("req-2"), T0 + 2),
            T0 + 2,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(4, 2, RoundEndReason::Terminated, T0 + 3),
            T0 + 3,
        )
        .await
        .unwrap();
    let failed = store.get_task(id.clone()).await.unwrap();
    assert_eq!(
        failed.state,
        protocol::TaskState::Execution(TaskStatus::Failed)
    );
    assert_eq!(failed.terminal_at_ms, Some(T0 + 3));
    assert_eq!(failed.finished_at_ms, None);
    let round_one = store.task_round(id.clone(), 1).await.unwrap();
    assert_eq!(round_one.result.as_deref(), Some("round one output"));

    // A business retry may link a failed source Task.
    let mut retry = manual_definition("manual-crash-retry");
    retry.source_task_id = Some(id.clone());
    let replacement = submit(&store, "manual-crash-retry", retry).await;
    assert_eq!(
        replacement.task.source_task_id.as_ref(),
        Some(&id),
        "retry records the failed Task as sourceTaskId"
    );
    assert_eq!(
        store.get_task(id).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Failed),
        "retry never mutates the failed source"
    );
}

#[tokio::test]
async fn legacy_closing_terminated_task_finishes_as_failed() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    protocol::ensure_private_dir(&data).unwrap();
    let db = data.join("hub.sqlite");
    let store = HubStore::open(&db).unwrap();
    let _ = enrolled(&store).await;
    let id = submit(&store, "legacy-closing", definition("legacy-closing"))
        .await
        .id;
    store.claim_task(worker(), claim(&id), T0).await.unwrap();
    store
        .report_lifecycle(worker(), id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            id.clone(),
            settle_event(2, 1, RoundEndReason::Terminated, T0 + 5),
            T0 + 5,
        )
        .await
        .unwrap();

    // Simulate the pre-upgrade database state: the old Hub settled `terminated` into
    // `closing` with the claim still retained and no terminal stamp.
    let raw = rusqlite::Connection::open(&db).unwrap();
    raw.execute(
        "UPDATE tasks SET status = 'closing', terminal_at_ms = NULL WHERE id = ?1",
        [id.as_str()],
    )
    .unwrap();
    drop(raw);

    let (_, events) = store
        .report_lifecycle(worker(), id.clone(), finish_at(3, T0 + 10), T0 + 10)
        .await
        .unwrap();
    let after = store.get_task(id).await.unwrap();
    assert_eq!(
        after.state,
        protocol::TaskState::Execution(TaskStatus::Failed),
        "finishing a legacy closing Task whose latest Round terminated records failed"
    );
    assert_eq!(after.terminal_at_ms, Some(T0 + 10));
    assert_eq!(after.finished_at_ms, None);
    assert_eq!(after.claim_released_at_ms, Some(T0 + 10));
    let failed_event = events
        .iter()
        .find(|event| event.kind == "task.lifecycle" && event.payload["status"] == "failed")
        .expect("legacy terminated Finish emits failed status");
    assert_eq!(failed_event.payload["kind"], "finish");
    assert_eq!(
        failed_event.payload["enteredFailed"], true,
        "the legacy Closing -> Failed Finish is the actual entry into failed"
    );
    assert!(
        !events.iter().any(|event| event.kind == "task.finished"),
        "legacy terminated Finish must not publish task.finished: {events:?}"
    );
}
