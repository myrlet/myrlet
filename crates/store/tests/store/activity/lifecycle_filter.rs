use super::*;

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

    let (store, record) = claimed_task("lifecycle-noise").await;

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

#[tokio::test]
async fn filtered_lifecycle_attribution_conflicts_are_rejected_and_roll_back_the_batch() {
    use protocol::{LifecyclePhase as Phase, LifecycleScope as Scope};

    let (store, record) = claimed_task("conflict-filter").await;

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
