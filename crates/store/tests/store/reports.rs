//! Progress and finish reports, watermarks, and plan semantics.

use crate::support::*;

#[tokio::test]
async fn progress_is_monotonic_and_only_the_claiming_worker_writes() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("p"), "p").await;
    let first = store
        .record_progress(worker(), record.id.clone(), progress(100, "one"), T0)
        .await
        .unwrap()
        .0;
    assert_eq!((first.first_accepted_at_ms, first.duplicate), (T0, false));
    let later = progress(200, "two");
    let second = store
        .record_progress(worker(), record.id.clone(), later.clone(), T0 + 10)
        .await
        .unwrap()
        .0;
    assert_eq!(
        (second.accepted_at_ms, second.first_accepted_at_ms),
        (T0 + 10, T0)
    );
    let backwards = store
        .record_progress(worker(), record.id.clone(), progress(150, "old"), T0 + 20)
        .await;
    assert!(matches!(backwards, Err(StoreError::StaleWrite)));
    assert!(matches!(
        store
            .record_progress(
                worker(),
                record.id.clone(),
                progress(200, "different"),
                T0 + 25
            )
            .await,
        Err(StoreError::StaleWrite)
    ));
    let duplicate = store
        .record_progress(worker(), record.id.clone(), later, T0 + 30)
        .await
        .unwrap();
    assert!(duplicate.0.duplicate && duplicate.1.is_none());
    let foreign = store
        .record_progress(
            WorkerId::new("ZZZZZZZZZZZZ0000"),
            record.id.clone(),
            progress(400, "x"),
            T0,
        )
        .await;
    assert!(matches!(foreign, Err(StoreError::Unauthorized)));
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        detail.state,
        protocol::TaskState::Execution(TaskStatus::Dispatched),
        "Progress is never a verdict"
    );
    let steps = detail.progress.expect("an accepted report is stored");
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].title, "two");
}

#[tokio::test]
async fn a_newer_stamp_advances_the_watermark_even_with_unchanged_content() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("watermark"), "watermark").await;

    // A@10 is stored, then the identical A@30 is acknowledged. The Hub persists every
    // newer stamp, so the stored observation watermark moves to 30 — the Worker, not the
    // Hub, filters unchanged content.
    let first = store
        .record_progress(worker(), record.id.clone(), progress(10, "same"), T0)
        .await
        .unwrap();
    assert!(!first.0.duplicate);
    let same_content = store
        .record_progress(worker(), record.id.clone(), progress(30, "same"), T0 + 1)
        .await
        .unwrap();
    assert!(
        !same_content.0.duplicate,
        "a newer stamp is accepted even when the content did not change"
    );
    assert_eq!(same_content.0.accepted_at_ms, T0 + 1);
    assert_eq!(
        same_content.0.first_accepted_at_ms, T0,
        "the first receipt stamp is immutable"
    );
    assert!(
        same_content.1.is_some(),
        "an accepted write emits the event"
    );

    // A delayed B@20 is now older than the watermark of 30 and must be rejected, not
    // accepted for being newer than the last *content* change.
    let delayed = store
        .record_progress(worker(), record.id.clone(), progress(20, "delayed"), T0 + 2)
        .await;
    assert!(matches!(delayed, Err(StoreError::StaleWrite)));

    // Replaying the newer stamp stays an idempotent duplicate with no event.
    let replay = store
        .record_progress(worker(), record.id.clone(), progress(30, "same"), T0 + 3)
        .await
        .unwrap();
    assert!(replay.0.duplicate && replay.1.is_none());
    assert_eq!(replay.0.accepted_at_ms, T0 + 1);
}

#[tokio::test]
async fn finish_without_progress_and_cancel_is_never_overwritten() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("n"), "n").await;
    let receipt = store
        .record_finish(worker(), record.id.clone(), finish(), T0)
        .await
        .unwrap()
        .0;
    assert!(receipt.changed);
    assert_eq!(receipt.task_status, TaskStatus::Finished);
    let replay = store
        .record_finish(worker(), record.id.clone(), finish(), T0)
        .await
        .unwrap()
        .0;
    assert!(!replay.changed);

    let cancelled = claimed(&store, definition("c"), "c").await;
    let outcome = store
        .cancel_task(
            "cc".into(),
            cancelled.id.clone(),
            cancel_request(),
            None,
            T0,
        )
        .await
        .unwrap();
    assert_eq!(
        outcome.0.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
    assert_eq!(outcome.1, Some(worker()));
    let late = store
        .record_finish(worker(), cancelled.id.clone(), finish(), T0)
        .await
        .unwrap()
        .0;
    assert!(!late.changed);
    assert_eq!(late.task_status, TaskStatus::Cancelled);
    assert_eq!(
        store.get_task(cancelled.id).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
}

#[tokio::test]
async fn progress_distinguishes_unreported_empty_and_skipped_plans() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("plans"), "plans").await;

    // Before any accepted report, both projections are `null`.
    let unreported = store.get_task(record.id.clone()).await.unwrap();
    assert!(unreported.progress.is_none());
    let listed = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == record.id)
        .unwrap();
    assert!(listed.progress_summary.is_none());

    // An accepted all-pending plan has zero resolved steps and a zero percentage.
    let plan: ProgressReportRequest = serde_json::from_value(serde_json::json!({
        "observedAtMs": 100,
        "progress": [
            { "index": 1, "title": "Plan", "status": "pending", "estimateMin": 5 },
            { "index": 2, "title": "Review", "status": "skipped", "estimateMin": 5 },
            { "index": 3, "title": "Ship", "status": "done", "estimateMin": 5, "startedAtMs": 10, "endedAtMs": 20 }
        ]
    }))
    .unwrap();
    store
        .record_progress(worker(), record.id.clone(), plan, T0)
        .await
        .unwrap();
    let detail = store.get_task(record.id.clone()).await.unwrap();
    let steps = detail.progress.expect("accepted report");
    assert_eq!(
        steps.iter().map(|step| step.index).collect::<Vec<_>>(),
        vec![1, 2, 3],
        "detail keeps every distinct status in index order"
    );
    let summary = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == record.id)
        .unwrap()
        .progress_summary
        .expect("derived summary");
    assert_eq!(
        (summary.resolved_steps, summary.total_steps),
        (2, 3),
        "done and skipped both resolve"
    );
    assert_eq!(summary.percentage, Some(66));

    // A later explicit empty plan replaces the steps and nulls the percentage.
    let empty: ProgressReportRequest =
        serde_json::from_value(serde_json::json!({ "observedAtMs": 200, "progress": [] })).unwrap();
    store
        .record_progress(worker(), record.id.clone(), empty, T0 + 1)
        .await
        .unwrap();
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(detail.progress.as_deref(), Some(&[][..]));
    let summary = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == record.id)
        .unwrap()
        .progress_summary
        .expect("an empty plan still has a summary");
    assert_eq!((summary.resolved_steps, summary.total_steps), (0, 0));
    assert_eq!(summary.percentage, None);
}

#[tokio::test]
async fn progress_step_estimate_revision_is_stored_and_steps_stay_untouched() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("estimate"), "estimate").await;
    let first: ProgressReportRequest = serde_json::from_value(serde_json::json!({
        "observedAtMs": 100,
        "progress": [{ "index": 1, "title": "Work", "status": "running", "estimateMin": 5 }]
    }))
    .unwrap();
    store
        .record_progress(worker(), record.id.clone(), first, T0)
        .await
        .unwrap();
    let revised: ProgressReportRequest = serde_json::from_value(serde_json::json!({
        "observedAtMs": 200,
        "progress": [{ "index": 1, "title": "Work", "status": "running", "estimateMin": 9 }]
    }))
    .unwrap();
    let receipt = store
        .record_progress(worker(), record.id.clone(), revised, T0 + 1)
        .await
        .unwrap()
        .0;
    assert!(!receipt.duplicate, "a revised step estimate is forwarded");
    let detail = store.get_task(record.id).await.unwrap();
    let steps = detail.progress.expect("accepted report");
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].estimate_min, 9);
    let summary = store.list_tasks(list_limit(10)).await.unwrap().tasks;
    let summary = summary
        .iter()
        .find(|task| task.id == detail.id)
        .unwrap()
        .progress_summary
        .as_ref()
        .unwrap();
    assert_eq!(summary.total_steps, 1);
    assert_eq!(summary.percentage, Some(0));
}

#[tokio::test]
async fn progress_step_estimate_round_trips_the_full_u32_range() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("huge"), "huge").await;
    let extreme: ProgressReportRequest = serde_json::from_value(serde_json::json!({
        "observedAtMs": 100,
        "progress": [{ "index": 1, "title": "Waiting", "status": "blocked", "estimateMin": u32::MAX }]
    }))
    .unwrap();
    store
        .record_progress(worker(), record.id.clone(), extreme, T0)
        .await
        .expect("u32::MAX minutes is a valid step estimate");
    let detail = store.get_task(record.id).await.unwrap();
    assert_eq!(detail.progress.expect("report")[0].estimate_min, u32::MAX);
}

#[tokio::test]
async fn finish_releases_ready_siblings_in_the_same_commit() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let first = submit(&store, "a", child("a", &root.id)).await;
    let mut second_definition = child("b", &root.id);
    second_definition.dependencies = vec![first.id.clone()];
    let second = submit(&store, "b", second_definition).await;
    let _ = enrolled(&store).await;
    store
        .claim_task(worker(), claim(&first.id), T0)
        .await
        .unwrap();
    store
        .record_finish(worker(), first.id.clone(), finish(), T0)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(second.id).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
}

#[tokio::test]
async fn progress_and_result_are_independent_latest_values() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("both"), "both").await;

    store
        .record_progress(worker(), record.id.clone(), progress(100, "working"), T0)
        .await
        .unwrap();
    store
        .record_result(
            worker(),
            record.id.clone(),
            result(1, Some("# Draft")),
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .record_progress(worker(), record.id.clone(), progress(200, "later"), T0 + 2)
        .await
        .unwrap();
    let summary = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == record.id)
        .unwrap();
    let progress_summary = summary.progress_summary.expect("a summary is derived");
    assert_eq!(
        (
            progress_summary.resolved_steps,
            progress_summary.total_steps
        ),
        (0, 1)
    );
    assert_eq!(progress_summary.percentage, Some(0));
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        detail
            .deliverable
            .result
            .as_ref()
            .map(|r| r.markdown.as_str()),
        Some("# Draft")
    );
    assert_eq!(
        detail.state,
        protocol::TaskState::Execution(TaskStatus::Dispatched)
    );

    store
        .record_result(
            worker(),
            record.id.clone(),
            result(2, Some("# Revised")),
            T0 + 3,
        )
        .await
        .unwrap();
    let detail = store.get_task(record.id).await.unwrap();
    assert_eq!(
        detail
            .deliverable
            .result
            .as_ref()
            .map(|r| r.markdown.as_str()),
        Some("# Revised"),
        "a new Result leaves Progress untouched"
    );
}
