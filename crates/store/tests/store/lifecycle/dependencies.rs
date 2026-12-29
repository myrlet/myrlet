use super::*;

#[tokio::test]
async fn auto_round_completion_settles_idle_closes_and_promotes_idle_dependents() {
    let store = enrolled_store().await;
    let prereq = submit(&store, "auto-prereq", definition("auto-prereq")).await;
    let dependent = submit(&store, "idle-dependent", {
        let mut def = definition("idle-dependent");
        def.dependencies = vec![protocol::Dependency::idle(prereq.id.clone())];
        def
    })
    .await;
    assert_eq!(
        store.get_task(dependent.id.clone()).await.unwrap().status,
        TaskStatus::Held
    );
    store
        .claim_task(worker(), claim(&prereq.id), T0)
        .await
        .unwrap();
    accept_report(&store, &prereq.id, begin_first(T0)).await;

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
        closing.status,
        TaskStatus::Closing,
        "auto completion settles idle but closes without exposing Task status idle"
    );
    assert!(
        closing.claim_released_at_ms.is_none(),
        "Closing retains the claim until Finish"
    );
    let round = store.task_round(prereq.id.clone(), 1).await.unwrap();
    assert_eq!(round.summary.reason, Some(RoundEndReason::Idle));
    let promoted = store.get_task(dependent.id.clone()).await.unwrap();
    assert_eq!(promoted.status, TaskStatus::Queued);
    assert!(promoted.blocked_by.is_empty());
    assert!(
        events.iter().any(|event| {
            event.kind == "task.queued" && event.payload["taskId"] == dependent.id.as_str()
        }),
        "the durable idle Round promotes the idle-dependent Task: {events:?}"
    );
    accept_report(&store, &prereq.id, finish_at(3, T0 + 3)).await;
    let finished = store.get_task(prereq.id).await.unwrap();
    assert_eq!(finished.status, TaskStatus::Finished);
    assert_eq!(finished.claim_released_at_ms, Some(T0 + 3));
}

#[tokio::test]
async fn an_auto_task_stays_live_idle_after_interrupt_and_yields_only_an_idle_dependency() {
    let store = enrolled_store().await;
    let auto = claimed(&store, definition("auto-interrupt"), "auto-interrupt").await;
    // Round 1 settles `interrupted`: the session-preserving Interrupt path.
    accept_report(&store, &auto.id, begin_first(T0)).await;
    accept_report(
        &store,
        &auto.id,
        settle_event(2, 1, RoundEndReason::Interrupted, T0 + 1),
    )
    .await;
    let idle = store.get_task(auto.id.clone()).await.unwrap();
    assert_eq!(idle.status, TaskStatus::Idle);
    assert!(
        idle.claim_released_at_ms.is_none(),
        "Interrupted keeps the live claim and Slot"
    );
    // An Auto Task may Begin the next Round from Idle only after Interrupted.
    accept_report(
        &store,
        &auto.id,
        begin(3, 2, Some("append_after_interrupt"), T0 + 2),
    )
    .await;
    assert_eq!(
        store.get_task(auto.id.clone()).await.unwrap().status,
        TaskStatus::Running
    );
    // A normal Closed settlement of an Auto Task moves to Closing.
    accept_report(
        &store,
        &auto.id,
        settle_event(4, 2, RoundEndReason::Closed, T0 + 3),
    )
    .await;
    assert_eq!(
        store.get_task(auto.id.clone()).await.unwrap().status,
        TaskStatus::Closing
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
    assert!(matches!(rejected, Err(StoreError::InvalidTransition)));
}

#[tokio::test]
async fn interrupted_does_not_satisfy_an_idle_dependency() {
    let store = enrolled_store().await;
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
    accept_report(&store, &blocker.id, begin_first(T0)).await;
    accept_report(
        &store,
        &blocker.id,
        settle_event(2, 1, RoundEndReason::Interrupted, T0 + 1),
    )
    .await;
    assert_eq!(
        store.get_task(dependent.id.clone()).await.unwrap().status,
        TaskStatus::Held,
        "Interrupted does not satisfy an idle dependency"
    );
    // Starting another Round and settling it as Idle satisfies the idle dependency.
    accept_report(
        &store,
        &blocker.id,
        begin(3, 2, Some("resume_manual"), T0 + 2),
    )
    .await;
    accept_report(&store, &blocker.id, settle_idle(4, 2, T0 + 3)).await;
    assert_eq!(
        store.get_task(dependent.id).await.unwrap().status,
        TaskStatus::Queued
    );
}
