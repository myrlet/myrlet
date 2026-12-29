use super::*;

#[tokio::test]
async fn terminated_settlement_marks_task_failed_and_blocks_dependents() {
    let store = enrolled_store().await;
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
    accept_report(&store, &crashed.id, begin_first(T0)).await;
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
    assert_eq!(failed.status, TaskStatus::Failed);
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
            held.status,
            TaskStatus::Held,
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
        after_finish.status,
        TaskStatus::Failed,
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
async fn terminated_second_manual_round_marks_failed_and_preserves_round_one_result() {
    let store = enrolled_store().await;
    let id = submit(&store, "manual-crash", manual_definition("manual-crash"))
        .await
        .id;
    store.claim_task(worker(), claim(&id), T0).await.unwrap();
    accept_report(&store, &id, begin_first(T0)).await;
    accept_report(&store, &id, settle_idle(2, 1, T0 + 1)).await;
    assert_eq!(
        store.get_task(id.clone()).await.unwrap().status,
        TaskStatus::Idle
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
    accept_report(&store, &id, begin(3, 2, Some("req-2"), T0 + 2)).await;
    accept_report(
        &store,
        &id,
        settle_event(4, 2, RoundEndReason::Terminated, T0 + 3),
    )
    .await;
    let failed = store.get_task(id.clone()).await.unwrap();
    assert_eq!(failed.status, TaskStatus::Failed);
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
        store.get_task(id).await.unwrap().status,
        TaskStatus::Failed,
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
    accept_report(&store, &id, begin_first(T0)).await;
    accept_report(
        &store,
        &id,
        settle_event(2, 1, RoundEndReason::Terminated, T0 + 5),
    )
    .await;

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
        after.status,
        TaskStatus::Failed,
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
