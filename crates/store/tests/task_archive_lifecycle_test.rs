//! Task archive lifecycle: a terminal Task keeps a stable Hub `terminal_at_ms`, is marked
//! Archived exactly 24 hours later, and is never physically deleted by Hub retention.

use std::collections::HashSet;

use protocol::{
    CancelTaskRequest, LifecycleEvent, LifecycleReport, RoundEndReason, TaskArchiveFilter, TaskId,
    TaskListQuery, TASK_ARCHIVE_AFTER_TERMINAL_MS,
};
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::task::{claim, definition, submit};
use common::worker::enrolled;
use common::T0;

fn artifacts_root() -> std::path::PathBuf {
    std::path::PathBuf::from("/nonexistent-myrlet-artifacts")
}

async fn finished_task(store: &HubStore, worker: &protocol::WorkerId, key: &str) -> TaskId {
    let task_id = submit(store, key, definition(key)).await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    let finish_at = T0 + 100;
    // A claimed Task with no Round proves a definite no-launch Finish.
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            LifecycleReport {
                seq: 1,
                observed_at_ms: finish_at,
                event: LifecycleEvent::Finish,
            },
            finish_at,
        )
        .await
        .unwrap();
    task_id
}

async fn cancelled_task(store: &HubStore, worker: &protocol::WorkerId, key: &str) -> TaskId {
    let task_id = submit(store, key, definition(key)).await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    store
        .cancel_task(
            format!("{key}-cancel"),
            task_id.clone(),
            CancelTaskRequest { reason: None },
            store::access::Coordinator::Admin,
            T0 + 200,
        )
        .await
        .unwrap();
    task_id
}

/// Both terminal statuses store the first terminal observation, not `updated_at_ms`.
#[tokio::test]
async fn finished_and_cancelled_tasks_store_their_own_terminal_stamp() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let finished = finished_task(&store, &worker, "finished").await;
    let cancelled = cancelled_task(&store, &worker, "cancelled").await;

    let finished = store.get_task(finished).await.unwrap();
    assert_eq!(
        finished.state,
        protocol::TaskState::Execution(protocol::TaskStatus::Finished)
    );
    assert_eq!(finished.terminal_at_ms, Some(T0 + 100));
    assert_eq!(finished.finished_at_ms, Some(T0 + 100));
    assert_eq!(finished.archived_at_ms, None);

    let cancelled = store.get_task(cancelled).await.unwrap();
    assert_eq!(
        cancelled.state,
        protocol::TaskState::Execution(protocol::TaskStatus::Cancelled)
    );
    assert_eq!(cancelled.terminal_at_ms, Some(T0 + 200));
    assert_eq!(
        cancelled.finished_at_ms, None,
        "a cancelled Task never claims a finished time"
    );
    assert_eq!(cancelled.archived_at_ms, None);
}

/// A Task is archived exactly at terminal + 24 hours, and later sweeps keep that stamp.
#[tokio::test]
async fn archival_lands_on_the_exact_boundary_and_the_stamp_never_moves() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let task_id = finished_task(&store, &worker, "boundary").await;
    let terminal_at_ms = T0 + 100;

    let before = store
        .prune_retained(
            0,
            0,
            artifacts_root(),
            0,
            terminal_at_ms + TASK_ARCHIVE_AFTER_TERMINAL_MS - 1,
        )
        .await
        .unwrap();
    assert_eq!(before.archived_tasks, 0);
    assert_eq!(
        store
            .get_task(task_id.clone())
            .await
            .unwrap()
            .archived_at_ms,
        None
    );

    let boundary = store
        .prune_retained(
            0,
            0,
            artifacts_root(),
            0,
            terminal_at_ms + TASK_ARCHIVE_AFTER_TERMINAL_MS,
        )
        .await
        .unwrap();
    assert_eq!(boundary.archived_tasks, 1);
    let archived_at_ms = terminal_at_ms + TASK_ARCHIVE_AFTER_TERMINAL_MS;
    assert_eq!(
        store
            .get_task(task_id.clone())
            .await
            .unwrap()
            .archived_at_ms,
        Some(archived_at_ms)
    );

    // A repeated sweep is idempotent and keeps the first archive stamp.
    let later = store
        .prune_retained(
            0,
            0,
            artifacts_root(),
            0,
            terminal_at_ms + 7 * TASK_ARCHIVE_AFTER_TERMINAL_MS,
        )
        .await
        .unwrap();
    assert_eq!(later.archived_tasks, 0);
    assert_eq!(
        store.get_task(task_id).await.unwrap().archived_at_ms,
        Some(archived_at_ms)
    );
}

/// Legacy terminal rows have no trustworthy terminal stamp and are never archived from
/// `updated_at_ms`, so their Worker directories are never cleaned up prematurely.
#[tokio::test]
async fn legacy_terminal_rows_without_a_stamp_are_never_archived() {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let database = directory.path().join("hub.sqlite");
    let store = HubStore::open(&database).unwrap();

    let legacy_id = TaskId::new("EEEE000000000001").unwrap();
    let definition_json = serde_json::to_string(&definition("legacy")).unwrap();
    {
        let conn = rusqlite::Connection::open(&database).unwrap();
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
             status, created_at_ms, updated_at_ms, finished_at_ms, terminal_at_ms, archived_at_ms) \
             VALUES (?1, ?1, 1, 'general', 'legacy', ?2, 'cancelled', 1, 2, NULL, NULL, NULL)",
            rusqlite::params![legacy_id.as_str(), definition_json],
        )
        .unwrap();
    }

    // Far in the future, a legacy cancelled row with an old `updated_at_ms` still has no
    // terminal stamp: inferring one would have archived it long ago.
    let sweep = store
        .prune_retained(
            0,
            0,
            artifacts_root(),
            0,
            100 * 365 * TASK_ARCHIVE_AFTER_TERMINAL_MS,
        )
        .await
        .unwrap();
    assert_eq!(sweep.archived_tasks, 0);
    let legacy = store.get_task(legacy_id).await.unwrap();
    assert_eq!(legacy.terminal_at_ms, None);
    assert_eq!(legacy.archived_at_ms, None);
}

/// Global housekeeping is unchanged: events, pairing codes, and idempotency keys still sweep.
#[tokio::test]
async fn global_housekeeping_keeps_working_alongside_archival() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let task_id = finished_task(&store, &worker, "housekeeping").await;

    let later = T0 + 8 * 24 * 60 * 60 * 1_000;
    let sweep = store
        .prune_retained(0, 7 * 24 * 60 * 60 * 1_000, artifacts_root(), 0, later)
        .await
        .unwrap();
    assert_eq!(
        sweep.idempotency_keys, 1,
        "the create key older than retention is still forgotten"
    );
    assert_eq!(sweep.archived_tasks, 1, "the terminal Task is archived");
    assert!(
        store.get_task(task_id).await.is_ok(),
        "the Task row itself is never deleted"
    );
}

/// The archive stamp reaches Snapshot and list summaries, and the list filter selects the
/// archived subset while `totalTasks` agrees with the same predicate.
#[tokio::test]
async fn summaries_carry_the_archive_stamp_and_the_list_filter_selects_it() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let active = submit(&store, "active", definition("active")).await;
    let terminal = finished_task(&store, &worker, "terminal").await;
    let archived_at_ms = T0 + 100 + TASK_ARCHIVE_AFTER_TERMINAL_MS;

    let sweep = store
        .prune_retained(0, 0, artifacts_root(), 0, archived_at_ms)
        .await
        .unwrap();
    assert_eq!(sweep.archived_tasks, 1);

    let snapshot = store
        .list_snapshot(HashSet::new(), Default::default(), 100, archived_at_ms)
        .await
        .unwrap();
    let summary = |id: &TaskId| {
        snapshot
            .tasks
            .iter()
            .find(|task| &task.id == id)
            .expect("the Task is on the Snapshot")
    };
    assert_eq!(summary(&active).archived_at_ms, None);
    assert_eq!(summary(&terminal).archived_at_ms, Some(archived_at_ms));

    for (archived, expected) in [
        (
            TaskArchiveFilter::Include,
            vec![active.clone(), terminal.clone()],
        ),
        (TaskArchiveFilter::Exclude, vec![active.clone()]),
        (TaskArchiveFilter::Only, vec![terminal.clone()]),
    ] {
        let page = store
            .list_tasks(TaskListQuery {
                archived,
                ..Default::default()
            })
            .await
            .unwrap();
        let ids: HashSet<TaskId> = page.tasks.iter().map(|task| task.id.clone()).collect();
        assert_eq!(ids, expected.into_iter().collect::<HashSet<_>>());
        assert_eq!(page.total_tasks, ids.len() as u64);
    }
}

/// A terminated Round uses the ordinary terminal stamp and never borrows finishedAtMs.
#[tokio::test]
async fn failed_tasks_store_the_terminal_stamp_without_a_finished_time() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let task_id = submit(&store, "failed", definition("failed")).await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            LifecycleReport {
                seq: 1,
                observed_at_ms: T0 + 50,
                event: LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
            },
            T0 + 50,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            LifecycleReport {
                seq: 2,
                observed_at_ms: T0 + 100,
                event: LifecycleEvent::Settle {
                    round_number: 1,
                    reason: RoundEndReason::Terminated,
                },
            },
            T0 + 100,
        )
        .await
        .unwrap();
    let failed = store.get_task(task_id).await.unwrap();
    assert_eq!(
        failed.state,
        protocol::TaskState::Execution(protocol::TaskStatus::Failed)
    );
    assert_eq!(failed.terminal_at_ms, Some(T0 + 100));
    assert_eq!(
        failed.finished_at_ms, None,
        "a failed Task never claims a finished time"
    );
}
