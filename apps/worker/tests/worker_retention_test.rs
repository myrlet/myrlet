//! Local retention: a Task directory is pruned only once its handling is fully settled,
//! and a running, recovering, or still-reporting Task is never removed.

use std::path::PathBuf;
use std::time::Duration;

use myrlet_protocol::paths::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use myrlet_protocol::{SlotId, TaskId};
use myrlet_worker::{LocalTaskRecord, PendingProgress, TaskStore};
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;

mod support;

fn temp_home() -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    (directory, home)
}

fn tasks_dir(home: &MyrletHome) -> PathBuf {
    home.worker_tasks_dir()
}

async fn eventually(mut probe: impl FnMut() -> bool, limit: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < deadline {
        if probe() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    probe()
}

fn record(home: &MyrletHome, task_id: &str) -> LocalTaskRecord {
    let dir = tasks_dir(home).join(task_id);
    ensure_private_dir(&dir).expect("task dir");
    LocalTaskRecord::new(
        TaskId::new(task_id),
        SlotId::new("slot-1"),
        myrlet_protocol::inventory::ExecutorKind::Process,
        dir,
    )
}

/// A Task with an unreported Progress intent is not settled; once the intent clears it is.
#[test]
fn settled_requires_acknowledged_finish_and_no_pending_intent() {
    let (_directory, home) = temp_home();
    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "task_settled");
    task.finish_acked = true;
    store.register_if_absent(task).expect("register");
    assert!(store.settled(&TaskId::new("task_settled")));

    // An outstanding Progress intent keeps it unsettled.
    store
        .update(&TaskId::new("task_settled"), |record| {
            record.progress_pending = Some(PendingProgress {
                observed_at_ms: 1,
                sha256: "00".repeat(32),
                canonical: Vec::new(),
            });
        })
        .expect("update");
    assert!(!store.settled(&TaskId::new("task_settled")));

    store
        .update(&TaskId::new("task_settled"), |record| {
            record.progress_pending = None;
            record.finish_acked = false;
        })
        .expect("update");
    assert!(
        !store.settled(&TaskId::new("task_settled")),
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
    settled.finish_acked = true;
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

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}
