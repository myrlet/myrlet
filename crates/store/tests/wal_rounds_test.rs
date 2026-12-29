//! File-backed single-writer boundary: real WAL snapshots, replay and failure rollback.

use std::sync::Arc;

use protocol::{Dependency, TaskId, TaskStatus};
use rusqlite::{Connection, OpenFlags};
use store::{HubStore, StoreError};
use tokio::sync::Barrier;

#[path = "common/mod.rs"]
mod common;

use common::rounds::{begin_first, progress, settle_idle};
use common::task::{claim, manual_definition, submit};
use common::worker::{enrolled, worker};
use common::T0;

async fn claimed(dir: &tempfile::TempDir) -> (Arc<HubStore>, TaskId) {
    let store = Arc::new(HubStore::open(&dir.path().join("hub/hub.sqlite")).unwrap());
    enrolled(&store).await;
    let id = submit(&store, "manual", manual_definition("manual")).await;
    store.claim_task(worker(), claim(&id), T0).await.unwrap();
    (store, id)
}

#[tokio::test]
async fn deleting_tasks_cascades_claims_rounds_and_both_dependency_endpoints() {
    let dir = tempfile::tempdir().unwrap();
    let (store, first) = claimed(&dir).await;
    store
        .report_lifecycle(worker(), first.clone(), begin_first(T0 + 1), T0 + 2)
        .await
        .unwrap();
    let mut middle = manual_definition("middle");
    middle.dependencies = vec![Dependency::finished(first.clone())];
    let middle = submit(&store, "middle", middle).await;
    let mut last = manual_definition("last");
    last.dependencies = vec![Dependency::finished(middle.clone())];
    submit(&store, "last", last).await;

    let conn = Connection::open(dir.path().join("hub/hub.sqlite")).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    let counts = || -> (i64, i64, i64, i64) {
        conn.query_row(
            "SELECT (SELECT count(*) FROM tasks),
                    (SELECT count(*) FROM task_dependencies),
                    (SELECT count(*) FROM task_claims),
                    (SELECT count(*) FROM task_rounds)",
            [],
            |row| row.try_into(),
        )
        .unwrap()
    };
    assert_eq!(counts(), (3, 2, 1, 1));
    conn.execute("DELETE FROM tasks WHERE id = ?1", [middle.as_str()])
        .unwrap();
    assert_eq!(counts(), (2, 0, 1, 1));
    conn.execute("DELETE FROM tasks WHERE id = ?1", [first.as_str()])
        .unwrap();
    assert_eq!(counts(), (1, 0, 0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simultaneous_begin_replays_commit_once_while_a_reader_keeps_its_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let (store, id) = claimed(&dir).await;
    let mut reader = Connection::open_with_flags(
        dir.path().join("hub/hub.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(
        reader
            .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    let snapshot = |conn: &Connection| {
        conn.query_row(
            "SELECT t.status, c.lifecycle_seq, (SELECT count(*) FROM task_rounds WHERE task_id=t.id)
             FROM tasks t JOIN task_claims c ON c.task_id=t.id WHERE t.id=?1",
            [id.as_str()], |r| r.try_into(),
        ).unwrap()
    };
    let read = reader.transaction().unwrap();
    let before: (String, i64, i64) = snapshot(&read);
    assert_eq!(before, ("starting".into(), 0, 0));
    let barrier = Arc::new(Barrier::new(8));
    let mut jobs = tokio::task::JoinSet::new();
    for i in 0..8 {
        let (barrier, store, id) = (barrier.clone(), store.clone(), id.clone());
        jobs.spawn(async move {
            barrier.wait().await;
            store
                .report_lifecycle(worker(), id, begin_first(T0 + 1), T0 + 2 + i)
                .await
                .unwrap()
        });
    }
    let mut committed = 0;
    while let Some(outcome) = jobs.join_next().await {
        let (receipt, events) = outcome.unwrap();
        assert_eq!(events.len(), usize::from(!receipt.duplicate));
        committed += usize::from(!receipt.duplicate);
    }
    assert_eq!(committed, 1);
    assert_eq!(snapshot(&read), before);
    read.commit().unwrap();
    assert_eq!(snapshot(&reader), ("running".into(), 1, 1));
}

#[tokio::test]
async fn a_failed_settlement_fence_rolls_back_round_and_status_before_retry() {
    let dir = tempfile::tempdir().unwrap();
    let (store, id) = claimed(&dir).await;
    store
        .report_lifecycle(worker(), id.clone(), begin_first(T0 + 1), T0 + 2)
        .await
        .unwrap();
    store
        .execute_test_sql(
            "CREATE TEMP TRIGGER fail_fence BEFORE UPDATE OF lifecycle_seq ON task_claims
         BEGIN SELECT RAISE(ABORT, 'injected fence failure'); END;"
                .into(),
        )
        .await
        .unwrap();
    let settle = settle_idle(2, 1, T0 + 3);
    let err = store
        .report_lifecycle(worker(), id.clone(), settle.clone(), T0 + 4)
        .await
        .unwrap_err();
    assert!(
        matches!(err, StoreError::Sqlite(_)) && err.to_string().contains("injected fence failure")
    );
    let state = store
        .claim_lifecycle_state(worker(), id.clone())
        .await
        .unwrap();
    assert_eq!(
        (state.seq, state.task_status, state.open_round),
        (1, TaskStatus::Running, Some(1))
    );
    store
        .execute_test_sql("DROP TRIGGER fail_fence".into())
        .await
        .unwrap();
    let (receipt, _) = store
        .report_lifecycle(worker(), id.clone(), settle, T0 + 5)
        .await
        .unwrap();
    assert!(!receipt.duplicate);
    let state = store
        .claim_lifecycle_state(worker(), id.clone())
        .await
        .unwrap();
    assert_eq!(
        (state.seq, state.task_status, state.open_round),
        (2, TaskStatus::Idle, None)
    );
    let round = store.task_round(id, 1).await.unwrap();
    assert_eq!(round.summary.settled_received_at_ms, Some(T0 + 5));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn racing_progress_writes_keep_the_newest_value_and_first_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let (store, id) = claimed(&dir).await;
    store
        .report_lifecycle(worker(), id.clone(), begin_first(T0 + 1), T0 + 2)
        .await
        .unwrap();
    store
        .record_progress(worker(), id.clone(), progress(T0 + 3, "first"), T0 + 4)
        .await
        .unwrap();
    let mut jobs = tokio::task::JoinSet::new();
    for i in 1..=12 {
        let (store, id) = (store.clone(), id.clone());
        jobs.spawn(async move {
            store
                .record_progress(
                    worker(),
                    id,
                    progress(T0 + 10 + i, &i.to_string()),
                    T0 + 30 + i,
                )
                .await
        });
    }
    while let Some(outcome) = jobs.join_next().await {
        match outcome.unwrap() {
            Ok((receipt, event)) => {
                assert_eq!(receipt.first_accepted_at_ms, T0 + 4);
                assert!(event.is_some());
            }
            Err(StoreError::StaleWrite) => (),
            other => panic!("unexpected write outcome: {other:?}"),
        }
    }
    let (receipt, event) = store
        .record_progress(worker(), id, progress(T0 + 22, "12"), T0 + 100)
        .await
        .unwrap();
    assert!(receipt.duplicate && event.is_none());
    assert_eq!(
        (receipt.first_accepted_at_ms, receipt.accepted_at_ms),
        (T0 + 4, T0 + 42)
    );
}
