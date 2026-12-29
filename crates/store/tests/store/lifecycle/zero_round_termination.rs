use super::*;

#[tokio::test]
async fn zero_round_terminated_marks_task_failed_and_blocks_dependents() {
    let store = enrolled_store().await;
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
    assert_eq!(failed.status, TaskStatus::Failed);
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
    assert_eq!(held.status, TaskStatus::Held);
    assert_eq!(held.blocked_by[0].status, TaskStatus::Failed);

    accept_report(&store, &crashed.id, finish_at(2, T0 + 6)).await;
    let after_finish = store.get_task(crashed.id).await.unwrap();
    assert_eq!(after_finish.status, TaskStatus::Failed);
    assert_eq!(after_finish.finished_at_ms, None);
    assert_eq!(after_finish.claim_released_at_ms, Some(T0 + 6));
    assert_eq!(
        after_finish.failure_diagnostic.as_deref(),
        Some("fatal: node: command not found")
    );
}

#[tokio::test]
async fn zero_round_terminated_requires_no_open_round_and_a_bounded_diagnostic() {
    let store = enrolled_store().await;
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

    let store = enrolled_store().await;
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
        store.get_task(claimed.id).await.unwrap().status,
        TaskStatus::Starting
    );
}

#[tokio::test]
async fn zero_round_terminated_is_rejected_after_any_round_opened() {
    // Manual settled Round -> idle, then zero-round Terminated must be refused.
    let store = enrolled_store().await;
    let manual_idle = submit(&store, "manual-idle", manual_definition("manual-idle"))
        .await
        .id;
    store
        .claim_task(worker(), claim(&manual_idle), T0)
        .await
        .unwrap();
    accept_report(&store, &manual_idle, begin_first(T0)).await;
    accept_report(&store, &manual_idle, settle_idle(2, 1, T0 + 1)).await;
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
    assert_eq!(after.status, TaskStatus::Idle);
    assert_eq!(after.failure_diagnostic, None);

    // Auto ordinary settlement -> closing, then zero-round Terminated must be refused.
    let store = enrolled_store().await;
    let auto_closing = submit(&store, "auto-closing", definition("auto-closing"))
        .await
        .id;
    store
        .claim_task(worker(), claim(&auto_closing), T0)
        .await
        .unwrap();
    accept_report(&store, &auto_closing, begin_first(T0)).await;
    accept_report(&store, &auto_closing, settle_idle(2, 1, T0 + 1)).await;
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
        store.get_task(auto_closing).await.unwrap().status,
        TaskStatus::Closing
    );

    // Interrupted Round -> idle, then zero-round Terminated must be refused.
    let store = enrolled_store().await;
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
    accept_report(&store, &interrupted, begin_first(T0)).await;
    accept_report(
        &store,
        &interrupted,
        settle_event(2, 1, RoundEndReason::Interrupted, T0 + 1),
    )
    .await;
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
        store.get_task(interrupted).await.unwrap().status,
        TaskStatus::Idle
    );
}

#[tokio::test]
async fn true_zero_round_idle_and_closing_accept_terminated() {
    let store = enrolled_store().await;
    let idle = submit(&store, "zero-idle", manual_definition("zero-idle"))
        .await
        .id;
    store.claim_task(worker(), claim(&idle), T0).await.unwrap();
    accept_report(&store, &idle, rejected(1, None, T0)).await;
    assert_eq!(
        store.get_task(idle.clone()).await.unwrap().status,
        TaskStatus::Idle
    );
    accept_report(
        &store,
        &idle,
        report(
            2,
            T0 + 1,
            LifecycleEvent::Terminated {
                diagnostic: "missing node".into(),
            },
        ),
    )
    .await;
    let failed_idle = store.get_task(idle).await.unwrap();
    assert_eq!(failed_idle.status, TaskStatus::Failed);
    assert_eq!(failed_idle.rounds.observed, 0);
    assert_eq!(
        failed_idle.failure_diagnostic.as_deref(),
        Some("missing node")
    );

    let store = enrolled_store().await;
    let closing = submit(&store, "zero-closing", definition("zero-closing"))
        .await
        .id;
    store
        .claim_task(worker(), claim(&closing), T0)
        .await
        .unwrap();
    accept_report(&store, &closing, rejected(1, None, T0)).await;
    assert_eq!(
        store.get_task(closing.clone()).await.unwrap().status,
        TaskStatus::Closing
    );
    accept_report(
        &store,
        &closing,
        report(
            2,
            T0 + 1,
            LifecycleEvent::Terminated {
                diagnostic: "missing node".into(),
            },
        ),
    )
    .await;
    let failed_closing = store.get_task(closing).await.unwrap();
    assert_eq!(failed_closing.status, TaskStatus::Failed);
    assert_eq!(failed_closing.rounds.observed, 0);
    assert_eq!(
        failed_closing.failure_diagnostic.as_deref(),
        Some("missing node")
    );
}
