//! Latest-value Result reconciliation and stale-write fencing.

use crate::support::*;

#[tokio::test]
async fn result_reconciles_latest_content_and_clears_on_explicit_absence() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("r"), "r").await;
    let (receipt, event) = store
        .record_result(
            worker(),
            record.id.clone(),
            result(1, Some("# Findings")),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!receipt.duplicate && !receipt.cleared);
    let event = event.unwrap();
    assert_eq!(event.kind, "task.deliverable");
    assert_eq!(
        event.payload,
        serde_json::json!({ "taskId": record.id.as_str() }),
        "every Deliverable invalidation carries only the stable taskId payload"
    );

    let replay = store
        .record_result(
            worker(),
            record.id.clone(),
            result(2, Some("# Findings")),
            T0 + 2,
        )
        .await
        .unwrap()
        .0;
    assert!(replay.duplicate, "equal content is a no-op");

    for text in [None, Some("conflict")] {
        assert!(matches!(
            store
                .record_result(worker(), record.id.clone(), result(2, text), T0 + 2)
                .await,
            Err(StoreError::StaleWrite)
        ));
    }
    // Different content replaces the value; there is no write-once rule.
    let changed = store
        .record_result(
            worker(),
            record.id.clone(),
            result(3, Some("# Other")),
            T0 + 3,
        )
        .await
        .unwrap()
        .0;
    assert!(!changed.duplicate && !changed.cleared);
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        detail
            .deliverable
            .result
            .as_ref()
            .map(|r| r.markdown.as_str()),
        Some("# Other")
    );
    assert_eq!(
        detail.deliverable.result.as_ref().map(|r| r.recorded_at_ms),
        Some(T0 + 3)
    );
    assert_eq!(
        detail.deliverable.result.as_ref().map(|r| r.sha256.len()),
        Some(64)
    );
    assert_eq!(
        detail.state,
        protocol::TaskState::Execution(TaskStatus::Dispatched),
        "result is not a verdict"
    );

    // Finish does not erase it, and sync keeps working afterwards.
    store
        .record_finish(worker(), record.id.clone(), finish(), T0 + 4)
        .await
        .unwrap();
    let after_finish = store
        .record_result(
            worker(),
            record.id.clone(),
            result(5, Some("# After finish")),
            T0 + 5,
        )
        .await
        .unwrap()
        .0;
    assert!(!after_finish.cleared);

    // A confirmed absence clears the Hub copy, and repeating it is harmless.
    let cleared = store
        .record_result(worker(), record.id.clone(), result(6, None), T0 + 6)
        .await
        .unwrap()
        .0;
    assert!(cleared.cleared && !cleared.duplicate);
    assert!(store
        .get_task(record.id.clone())
        .await
        .unwrap()
        .deliverable
        .result
        .is_none());
    let repeat = store
        .record_result(worker(), record.id.clone(), result(7, None), T0 + 7)
        .await
        .unwrap()
        .0;
    assert!(repeat.duplicate && !repeat.cleared);
}

#[tokio::test]
async fn an_omitted_result_text_is_rejected_without_clearing_the_stored_value() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("missing-text"), "missing-text").await;
    store
        .record_result(
            worker(),
            record.id.clone(),
            result(1, Some("# Kept")),
            T0 + 1,
        )
        .await
        .unwrap();

    let omitted: ResultReportRequest = serde_json::from_str(r#"{"observedAtMs":2}"#).unwrap();
    let rejected = store
        .record_result(worker(), record.id.clone(), omitted, T0 + 2)
        .await;
    assert!(
        matches!(rejected, Err(StoreError::InvalidInput(_))),
        "an omitted text is invalid input: {rejected:?}"
    );
    assert_eq!(
        store
            .get_task(record.id)
            .await
            .unwrap()
            .deliverable
            .result
            .as_ref()
            .map(|result| result.markdown.as_str()),
        Some("# Kept")
    );
}

#[tokio::test]
async fn a_delayed_older_result_never_undoes_a_newer_value() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("late"), "late").await;
    store
        .record_result(
            worker(),
            record.id.clone(),
            result(100, Some("# v1")),
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .record_result(
            worker(),
            record.id.clone(),
            result(200, Some("# v2")),
            T0 + 2,
        )
        .await
        .unwrap();
    let delayed = store
        .record_result(
            worker(),
            record.id.clone(),
            result(150, Some("# v1 delayed")),
            T0 + 3,
        )
        .await;
    assert!(matches!(delayed, Err(StoreError::StaleWrite)));
    assert_eq!(
        store
            .get_task(record.id)
            .await
            .unwrap()
            .deliverable
            .result
            .as_ref()
            .map(|r| r.markdown.as_str()),
        Some("# v2")
    );
}
