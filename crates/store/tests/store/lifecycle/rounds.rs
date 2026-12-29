use super::*;

#[tokio::test]
async fn round_result_is_independent_of_activity() {
    let store = enrolled_store().await;
    let id = running(&store, "output").await;
    accept_report(&store, &id, settle_event(2, 1, RoundEndReason::Idle, T0)).await;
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
    let store = enrolled_store().await;
    let id = running(&store, "settle-progress").await;
    store
        .record_progress(worker(), id.clone(), progress(100, "work"), T0)
        .await
        .unwrap();
    accept_report(&store, &id, settle_event(2, 1, RoundEndReason::Idle, T0)).await;
    let round = store.task_round(id, 1).await.unwrap();
    assert_eq!(round.progress.expect("stored")[0].title, "work");
}

#[tokio::test]
async fn rounds_page_ascending_and_derive_task_stats() {
    let store = enrolled_store().await;
    let id = running(&store, "round-pages").await;
    accept_report(&store, &id, settle_event(2, 1, RoundEndReason::Idle, T0)).await;
    accept_report(&store, &id, begin(3, 2, Some("req"), T0 + 1)).await;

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
async fn round_pages_filter_started_at_ms_inclusively() {
    let store = enrolled_store().await;
    let id = running(&store, "rounds-since").await;
    accept_report(
        &store,
        &id,
        settle_event(2, 1, RoundEndReason::Idle, T0 + 10),
    )
    .await;
    accept_report(&store, &id, begin(3, 2, Some("req"), T0 + 20)).await;

    let first_start = store
        .task_rounds(id.clone(), None, 20)
        .await
        .unwrap()
        .rounds[0]
        .started_at_ms;
    let second_start = store
        .task_rounds(id.clone(), Some(1), 20)
        .await
        .unwrap()
        .rounds[0]
        .started_at_ms;

    let inclusive = store
        .task_rounds_since(id.clone(), None, 20, Some(first_start))
        .await
        .unwrap();
    assert_eq!(inclusive.rounds.len(), 2);
    let only_second = store
        .task_rounds_since(id, None, 20, Some(second_start))
        .await
        .unwrap();
    assert_eq!(only_second.rounds.len(), 1);
    assert_eq!(only_second.rounds[0].number, 2);
    assert_eq!(only_second.next_after, None);
}

#[tokio::test]
async fn a_round_output_from_another_task_is_never_associated() {
    let store = enrolled_store().await;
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
    accept_report(&store, &second, begin_first(T0)).await;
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
