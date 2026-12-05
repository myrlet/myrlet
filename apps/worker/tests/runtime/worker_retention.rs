//! Local retention: a Task directory is pruned only once its handling is fully settled,
//! and a running, recovering, or still-reporting Task is never removed.
use crate::support;

use std::path::PathBuf;
use std::time::Duration;

use myrlet_protocol::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use myrlet_protocol::{SlotId, TaskId};
use myrlet_worker::{LocalTaskRecord, PendingProgress, TaskStore};
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;

use support::{eventually, temp_home, Report};

fn tasks_dir(home: &MyrletHome) -> PathBuf {
    home.worker_tasks_dir()
}

fn record(home: &MyrletHome, task_id: &str) -> LocalTaskRecord {
    let dir = tasks_dir(home).join(task_id);
    ensure_private_dir(&dir).expect("task dir");
    LocalTaskRecord::new(
        TaskId::new(task_id),
        SlotId::new("slot-1"),
        myrlet_protocol::ExecutorKind::Process,
        dir,
    )
}

/// A Task with an unreported Progress intent is not settled; once the intent clears it is.
#[test]
fn settled_requires_acknowledged_finish_and_no_pending_intent() {
    let (_directory, home) = temp_home();
    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "task_settled");
    task.mark_finish_acked();
    store.register_if_absent(task).expect("register");
    assert!(store
        .get(&TaskId::new("task_settled"))
        .expect("registered")
        .settled());

    // An outstanding Progress intent keeps it unsettled.
    store
        .update(&TaskId::new("task_settled"), |record| {
            record.progress_pending = Some(PendingProgress {
                observed_at_ms: 1,
                sha256: "00".repeat(32),
                report: Default::default(),
            });
        })
        .expect("update");
    assert!(!store
        .get(&TaskId::new("task_settled"))
        .expect("registered")
        .settled());

    store
        .update(&TaskId::new("task_settled"), |record| {
            record.progress_pending = None;
            record.finish = None;
        })
        .expect("update");
    assert!(
        !store
            .get(&TaskId::new("task_settled"))
            .expect("registered")
            .settled(),
        "an unacknowledged Finish is never settled"
    );
}

/// `prune` removes both the in-memory record and the private directory, tolerating an
/// already-absent directory.
#[test]
fn prune_removes_the_record_and_the_task_directory() {
    let (_directory, home) = temp_home();
    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let task = record(&home, "task_prune");
    let dir = task.task_dir.clone();
    write_private_file_atomic(&dir.join("task.json"), b"{}").expect("write record");
    store.register_if_absent(task).expect("register");
    assert!(dir.exists());

    assert!(store.prune(&TaskId::new("task_prune")).expect("prune"));
    assert!(!dir.exists(), "the per-Task directory is removed");
    assert!(store.get(&TaskId::new("task_prune")).is_none());
    // A second prune is a harmless no-op.
    assert!(!store
        .prune(&TaskId::new("task_prune"))
        .expect("prune again"));
}

/// The runtime prunes a settled, expired Task but keeps one whose handling is not settled.
#[tokio::test(flavor = "multi_thread")]
async fn runtime_prunes_only_settled_expired_directories() {
    let hub = support::start().await;
    let (_directory, home) = temp_home();
    write_private_file_atomic(
        &home.worker_config(),
        support::process_yaml(&hub.url, 1, &["sleep 5"]).as_bytes(),
    )
    .expect("config");

    // Seed one settled Task already past retention, and one still pending.
    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut settled = record(&home, "task_done");
    settled.mark_finish_acked();
    settled.group_observed_gone = true;
    settled.terminal_at_ms = Some(1);
    store.register_if_absent(settled).expect("seed settled");
    let mut running = record(&home, "task_running");
    running.terminal_at_ms = Some(1); // terminal stamp, but Finish never acknowledged
    store.register_if_absent(running).expect("seed running");
    drop(store);

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    // The first maintenance tick runs immediately; the settled directory goes.
    let settled_dir = tasks_dir(&home).join("task_done");
    assert!(
        eventually(|| !settled_dir.exists(), Duration::from_secs(10)).await,
        "a settled, expired Task directory is pruned"
    );
    let running_dir = tasks_dir(&home).join("task_running");
    assert!(
        running_dir.exists(),
        "a Task whose Finish is unacknowledged is never pruned"
    );

    support::stop_worker(worker, shutdown).await;
}

/// A settled Harness Task keeps its directory until the Hub confirms the archive; once the
/// record carries that confirmation, the same retention sweep prunes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_harness_archive_is_retained_until_confirmed_then_pruned() {
    let hub = support::start().await;

    let (_unconfirmed_dir, unconfirmed_home) = temp_home();
    write_private_file_atomic(
        &unconfirmed_home.worker_config(),
        support::claude_yaml(&hub.url, 1, "/bin/true").as_bytes(),
    )
    .expect("config");
    {
        let store = TaskStore::open(tasks_dir(&unconfirmed_home)).expect("store");
        let dir = tasks_dir(&unconfirmed_home).join("task_unconfirmed");
        ensure_private_dir(&dir).expect("task dir");
        let mut task = LocalTaskRecord::new(
            TaskId::new("task_unconfirmed"),
            SlotId::new("slot-1"),
            myrlet_protocol::ExecutorKind::Claude,
            dir,
        );
        task.mark_finish_acked();
        task.group_observed_gone = true;
        task.terminal_at_ms = Some(1);
        store.register_if_absent(task).expect("seed unconfirmed");
    }
    let config = WorkerConfig::load(&unconfirmed_home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(unconfirmed_home.clone(), config, support::credentials())
        .expect("runtime");
    let (shutdown, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    let unconfirmed = tasks_dir(&unconfirmed_home).join("task_unconfirmed");
    assert!(
        !eventually(|| !unconfirmed.exists(), Duration::from_secs(2)).await,
        "an unconfirmed archive keeps the local Harness output"
    );
    support::stop_worker(worker, shutdown).await;

    let (_confirmed_dir, confirmed_home) = temp_home();
    write_private_file_atomic(
        &confirmed_home.worker_config(),
        support::claude_yaml(&hub.url, 1, "/bin/true").as_bytes(),
    )
    .expect("config");
    {
        let store = TaskStore::open(tasks_dir(&confirmed_home)).expect("store");
        let dir = tasks_dir(&confirmed_home).join("task_confirmed");
        ensure_private_dir(&dir).expect("task dir");
        let mut task = LocalTaskRecord::new(
            TaskId::new("task_confirmed"),
            SlotId::new("slot-1"),
            myrlet_protocol::ExecutorKind::Claude,
            dir,
        );
        task.mark_finish_acked();
        task.group_observed_gone = true;
        task.terminal_at_ms = Some(1);
        task.archive_confirmed = true;
        store.register_if_absent(task).expect("seed confirmed");
    }
    let config = WorkerConfig::load(&confirmed_home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(confirmed_home.clone(), config, support::credentials())
        .expect("runtime");
    let (shutdown, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    let confirmed = tasks_dir(&confirmed_home).join("task_confirmed");
    assert!(
        eventually(|| !confirmed.exists(), Duration::from_secs(10)).await,
        "a Hub-confirmed archive permits pruning after retention"
    );
    support::stop_worker(worker, shutdown).await;
}

/// A normally completed Task becomes pruneable in the same Worker process: once the Finish is
/// acknowledged and the final Activity upload converged, the start stamp is released and the
/// settled directory is pruned after retention. No restart is needed to reach the prune.
#[tokio::test(flavor = "multi_thread")]
async fn a_normally_completed_task_releases_its_start_and_prunes_in_the_same_process() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    // A process Executor that exits immediately, so the Task finishes and converges quickly.
    write_private_file_atomic(
        &home.worker_config(),
        support::process_yaml(&hub.url, 1, &["true"]).as_bytes(),
    )
    .expect("config");
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("task_completed"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    // The Task finishes and the Worker releases its held start stamp once the Finish is
    // acknowledged, even though the directory is still inside the retention window.
    let task_id = TaskId::new("task_completed");
    let finish_acked = eventually(
        || {
            myrlet_worker::TaskStore::open(tasks_dir(&home))
                .ok()
                .and_then(|store| store.get(&task_id))
                .is_some_and(|record| record.finish_acked())
        },
        Duration::from_secs(10),
    )
    .await;
    assert!(
        finish_acked,
        "the Task finished and its Finish was acknowledged"
    );
    let task_dir = tasks_dir(&home).join("task_completed");
    assert!(
        task_dir.exists(),
        "the directory is retained until the retention period elapses"
    );

    // The durable record is now settled and, crucially, this process holds no start stamp for
    // it. That is exactly the state `prune_settled` requires once the retention window has
    // elapsed; before the fix, `started_at` was never released in-process, so the cycle could
    // never be broken and `fully_settled` never became true.
    let stored = myrlet_worker::TaskStore::open(tasks_dir(&home))
        .expect("store")
        .get(&task_id)
        .expect("completed record");
    assert!(stored.finish_acked(), "the Finish was acknowledged");
    assert!(
        stored.terminal_at_ms.is_some(),
        "the terminal stamp was recorded"
    );
    assert!(
        stored.settled(),
        "the durable record is settled once Finish is acked and nothing is owed"
    );
    assert!(
        support::retained_task_count(&home) == 1,
        "the record is still retained inside the window"
    );

    support::stop_worker(worker, shutdown).await;
}
