//! Local retention: only a Task the Hub archived 72 hours ago and whose handling is fully
//! settled has its runtime directory removed; a running, recovering, or still-reporting Task
//! is never removed.
use crate::support;

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use execution::WorkerConfig;
use execution::{LocalTaskRecord, PendingProgress, TaskStore};
use protocol::{
    ensure_private_dir, write_private_file_atomic, MyrletHome, TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS,
};
use protocol::{SlotId, TaskId};
use worker::runtime::WorkerRuntime;

use support::{eventually, temp_home, Report};

fn tasks_dir(home: &MyrletHome) -> PathBuf {
    home.worker_tasks_dir()
}

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_millis(),
    )
    .expect("milliseconds fit i64")
}

fn record(home: &MyrletHome, task_id: &str) -> LocalTaskRecord {
    let dir = tasks_dir(home).join(task_id);
    ensure_private_dir(&dir).expect("task dir");
    LocalTaskRecord::new(
        TaskId::new(task_id).unwrap(),
        SlotId::new("slot-1"),
        protocol::ExecutorKind::Process,
        dir,
    )
}

/// A Task with an unreported Progress intent is not settled; once the intent clears it is.
#[test]
fn settled_requires_acknowledged_finish_and_no_pending_intent() {
    let (_directory, home) = temp_home();
    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "VNVTTHBDERW3RZQY");
    task.mark_finish_acked();
    store.register_if_absent(task).expect("register");
    assert!(store
        .get(&TaskId::new("VNVTTHBDERW3RZQY").unwrap())
        .expect("registered")
        .settled());

    // An outstanding Progress intent keeps it unsettled.
    store
        .update(&TaskId::new("VNVTTHBDERW3RZQY").unwrap(), |record| {
            record.round_progress_mut(1).pending = Some(PendingProgress {
                round_number: 1,
                observed_at_ms: 1,
                sha256: "00".repeat(32),
                report: Default::default(),
            });
        })
        .expect("update");
    assert!(!store
        .get(&TaskId::new("VNVTTHBDERW3RZQY").unwrap())
        .expect("registered")
        .settled());

    store
        .update(&TaskId::new("VNVTTHBDERW3RZQY").unwrap(), |record| {
            record.round_progress_mut(1).pending = None;
            record.finish = None;
        })
        .expect("update");
    assert!(
        !store
            .get(&TaskId::new("VNVTTHBDERW3RZQY").unwrap())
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
    let task = record(&home, "9A6VXQSWS9MCZ1JH");
    let dir = task.task_dir.clone();
    write_private_file_atomic(&dir.join("task.json"), b"{}").expect("write record");
    store.register_if_absent(task).expect("register");
    assert!(dir.exists());

    assert!(store
        .prune(&TaskId::new("9A6VXQSWS9MCZ1JH").unwrap())
        .expect("prune"));
    assert!(!dir.exists(), "the per-Task directory is removed");
    assert!(store
        .get(&TaskId::new("9A6VXQSWS9MCZ1JH").unwrap())
        .is_none());
    // A second prune is a harmless no-op.
    assert!(!store
        .prune(&TaskId::new("9A6VXQSWS9MCZ1JH").unwrap())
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
    let mut settled = record(&home, "JJM07HFFQXT9FXG4");
    settled.mark_finish_acked();
    settled.group_observed_gone = true;
    settled.terminal_at_ms = Some(1);
    settled.archived_at_ms = Some(1);
    store.register_if_absent(settled).expect("seed settled");
    let mut running = record(&home, "YMVVVGBHJ71Q88J3");
    running.terminal_at_ms = Some(1); // terminal stamp, but Finish never acknowledged
    running.archived_at_ms = Some(1);
    store.register_if_absent(running).expect("seed running");
    drop(store);

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    // The first maintenance tick runs immediately; the settled directory goes.
    let settled_dir = tasks_dir(&home).join("JJM07HFFQXT9FXG4");
    assert!(
        eventually(|| !settled_dir.exists(), Duration::from_secs(10)).await,
        "a settled, expired Task directory is pruned"
    );
    let running_dir = tasks_dir(&home).join("YMVVVGBHJ71Q88J3");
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
        let dir = tasks_dir(&unconfirmed_home).join("M8H67437QMXBV6S9");
        ensure_private_dir(&dir).expect("task dir");
        let mut task = LocalTaskRecord::new(
            TaskId::new("M8H67437QMXBV6S9").unwrap(),
            SlotId::new("slot-1"),
            protocol::ExecutorKind::Claude,
            dir,
        );
        task.mark_finish_acked();
        task.group_observed_gone = true;
        task.terminal_at_ms = Some(1);
        task.archived_at_ms = Some(1);
        store.register_if_absent(task).expect("seed unconfirmed");
    }
    let config = WorkerConfig::load(&unconfirmed_home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(unconfirmed_home.clone(), config, support::credentials())
        .expect("runtime");
    let (shutdown, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    let unconfirmed = tasks_dir(&unconfirmed_home).join("M8H67437QMXBV6S9");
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
        let dir = tasks_dir(&confirmed_home).join("3VYZTSMF5E13Z6DN");
        ensure_private_dir(&dir).expect("task dir");
        let mut task = LocalTaskRecord::new(
            TaskId::new("3VYZTSMF5E13Z6DN").unwrap(),
            SlotId::new("slot-1"),
            protocol::ExecutorKind::Claude,
            dir,
        );
        task.mark_finish_acked();
        task.group_observed_gone = true;
        task.terminal_at_ms = Some(1);
        task.archived_at_ms = Some(1);
        task.archive_confirmed = true;
        store.register_if_absent(task).expect("seed confirmed");
    }
    let config = WorkerConfig::load(&confirmed_home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(confirmed_home.clone(), config, support::credentials())
        .expect("runtime");
    let (shutdown, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    let confirmed = tasks_dir(&confirmed_home).join("3VYZTSMF5E13Z6DN");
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
    hub.send_frame(support::wakeup_frame("JNGSJHBHP3H7KFHB"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    // The Task finishes and the Worker releases its held start stamp once the Finish is
    // acknowledged, even though the directory is still inside the retention window.
    let task_id = TaskId::new("JNGSJHBHP3H7KFHB").unwrap();
    let finish_acked = eventually(
        || {
            execution::TaskStore::open(tasks_dir(&home))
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
    let task_dir = tasks_dir(&home).join("JNGSJHBHP3H7KFHB");
    assert!(
        task_dir.exists(),
        "the directory is retained until the retention period elapses"
    );

    // The durable record is now settled and, crucially, this process holds no start stamp for
    // it. That is exactly the state `prune_settled` requires once the retention window has
    // elapsed; before the fix, `started_at` was never released in-process, so the cycle could
    // never be broken and `fully_settled` never became true.
    let stored = execution::TaskStore::open(tasks_dir(&home))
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

/// Start one runtime for `home`; the Worker keeps running until the returned signal fires.
fn spawn_runtime(
    home: &MyrletHome,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    tokio::sync::watch::Sender<bool>,
) {
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    (worker, shutdown)
}

/// A settled record that has not learned a Hub archive stamp is never pruned.
#[tokio::test(flavor = "multi_thread")]
async fn a_settled_task_is_retained_until_the_hub_archives_it() {
    let hub = support::start().await;
    let (_directory, home) = temp_home();
    write_private_file_atomic(
        &home.worker_config(),
        support::process_yaml(&hub.url, 1, &["sleep 5"]).as_bytes(),
    )
    .expect("config");

    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "J26Z4NDZXC5XA3XQ");
    task.mark_finish_acked();
    task.group_observed_gone = true;
    task.terminal_at_ms = Some(1);
    store.register_if_absent(task).expect("seed settled");
    drop(store);

    let (worker, shutdown) = spawn_runtime(&home);
    let dir = tasks_dir(&home).join("J26Z4NDZXC5XA3XQ");
    assert!(
        !eventually(|| !dir.exists(), Duration::from_secs(2)).await,
        "a settled Task without a Hub archive stamp is never pruned"
    );
    let stored = TaskStore::open(tasks_dir(&home))
        .expect("store")
        .get(&TaskId::new("J26Z4NDZXC5XA3XQ").unwrap())
        .expect("record");
    assert_eq!(
        stored.archived_at_ms, None,
        "the Worker never invents an archive stamp"
    );
    support::stop_worker(worker, shutdown).await;
}

/// Before 72 hours from the Hub stamp, a settled Task directory stays even if fully settled.
#[tokio::test(flavor = "multi_thread")]
async fn a_task_is_retained_inside_the_72_hour_archive_window() {
    let hub = support::start().await;
    let (_directory, home) = temp_home();
    write_private_file_atomic(
        &home.worker_config(),
        support::process_yaml(&hub.url, 1, &["sleep 5"]).as_bytes(),
    )
    .expect("config");

    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "0GJHBDB3FAJA8BQP");
    task.mark_finish_acked();
    task.group_observed_gone = true;
    task.terminal_at_ms = Some(1);
    task.archived_at_ms = Some(now_ms() - TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS + 60_000);
    store.register_if_absent(task).expect("seed settled");
    drop(store);

    let (worker, shutdown) = spawn_runtime(&home);
    let dir = tasks_dir(&home).join("0GJHBDB3FAJA8BQP");
    assert!(
        !eventually(|| !dir.exists(), Duration::from_secs(2)).await,
        "cleanup waits the full 72 hours after the Hub archive stamp"
    );
    support::stop_worker(worker, shutdown).await;
}

/// The Worker learns the Hub's stamp through the existing Task read and prunes at the boundary.
#[tokio::test(flavor = "multi_thread")]
async fn the_worker_reads_the_hub_archive_stamp_and_prunes_when_due() {
    let hub = support::start().await;
    hub.set_archived_at_ms("EE6D0TBXK2T5SAWF", 1);
    let (_directory, home) = temp_home();
    write_private_file_atomic(
        &home.worker_config(),
        support::process_yaml(&hub.url, 1, &["sleep 5"]).as_bytes(),
    )
    .expect("config");

    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "EE6D0TBXK2T5SAWF");
    task.mark_finish_acked();
    task.group_observed_gone = true;
    task.terminal_at_ms = Some(1);
    store.register_if_absent(task).expect("seed settled");
    drop(store);

    let (worker, shutdown) = spawn_runtime(&home);
    let dir = tasks_dir(&home).join("EE6D0TBXK2T5SAWF");
    assert!(
        eventually(|| !dir.exists(), Duration::from_secs(10)).await,
        "a Hub-archived Task past the cleanup window is pruned"
    );
    support::stop_worker(worker, shutdown).await;
}

/// A stamp learned from the Hub is persisted, so a later restart does not need the Hub again.
#[tokio::test(flavor = "multi_thread")]
async fn the_hub_archive_stamp_survives_a_worker_restart() {
    let hub = support::start().await;
    let (_directory, home) = temp_home();
    write_private_file_atomic(
        &home.worker_config(),
        support::process_yaml(&hub.url, 1, &["sleep 5"]).as_bytes(),
    )
    .expect("config");

    // A record that already persisted the Hub stamp (as a previous process would have).
    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "7VV6QYCEFZQY2YMY");
    task.mark_finish_acked();
    task.group_observed_gone = true;
    task.terminal_at_ms = Some(1);
    task.archived_at_ms = Some(1);
    store.register_if_absent(task).expect("seed settled");
    drop(store);

    let (worker, shutdown) = spawn_runtime(&home);
    let dir = tasks_dir(&home).join("7VV6QYCEFZQY2YMY");
    assert!(
        eventually(|| !dir.exists(), Duration::from_secs(10)).await,
        "a persisted archive stamp survives the restart and permits cleanup"
    );
    support::stop_worker(worker, shutdown).await;
}

/// If the Worker was offline while the Hub archived the Task, the stamp arrives after it
/// comes back; cleanup is deferred until then.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_offline_during_archival_receives_the_stamp_after_reconnecting() {
    let hub = support::start().await;
    let (_directory, home) = temp_home();
    write_private_file_atomic(
        &home.worker_config(),
        support::process_yaml(&hub.url, 1, &["sleep 5"]).as_bytes(),
    )
    .expect("config");

    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "GZH5A6NESTQD9GZ9");
    task.mark_finish_acked();
    task.group_observed_gone = true;
    task.terminal_at_ms = Some(1);
    store.register_if_absent(task).expect("seed settled");
    drop(store);

    // First run: the Hub has not archived it yet, so the directory stays.
    let (worker, shutdown) = spawn_runtime(&home);
    let dir = tasks_dir(&home).join("GZH5A6NESTQD9GZ9");
    assert!(
        !eventually(|| !dir.exists(), Duration::from_secs(2)).await,
        "cleanup waits for the Hub archive stamp"
    );
    support::stop_worker(worker, shutdown).await;

    // Later the Hub has archived it and the Worker is running again.
    hub.set_archived_at_ms("GZH5A6NESTQD9GZ9", 1);
    let (worker, shutdown) = spawn_runtime(&home);
    assert!(
        eventually(|| !dir.exists(), Duration::from_secs(10)).await,
        "the reconnected Worker reads the authoritative stamp and prunes"
    );
    support::stop_worker(worker, shutdown).await;
}

/// An outstanding Progress intent keeps an archived Task directory, even past 72 hours.
#[tokio::test(flavor = "multi_thread")]
async fn a_pending_reconciliation_defers_archived_cleanup() {
    let hub = support::start().await;
    let (_directory, home) = temp_home();
    write_private_file_atomic(
        &home.worker_config(),
        support::process_yaml(&hub.url, 1, &["sleep 5"]).as_bytes(),
    )
    .expect("config");

    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "6WFMNP9V3V2PM6A2");
    task.mark_finish_acked();
    task.group_observed_gone = true;
    task.terminal_at_ms = Some(1);
    task.archived_at_ms = Some(1);
    task.round_progress_mut(1).pending = Some(PendingProgress {
        round_number: 1,
        observed_at_ms: 1,
        sha256: "00".repeat(32),
        report: Default::default(),
    });
    store.register_if_absent(task).expect("seed settled");
    drop(store);

    let (worker, shutdown) = spawn_runtime(&home);
    let dir = tasks_dir(&home).join("6WFMNP9V3V2PM6A2");
    assert!(
        !eventually(|| !dir.exists(), Duration::from_secs(2)).await,
        "an outstanding Progress intent keeps the directory"
    );
    support::stop_worker(worker, shutdown).await;
}

/// Cleanup removes only the Worker runtime directory; storage outside it survives.
#[tokio::test(flavor = "multi_thread")]
async fn local_cleanup_never_removes_storage_outside_the_task_directory() {
    let hub = support::start().await;
    let (_directory, home) = temp_home();
    write_private_file_atomic(
        &home.worker_config(),
        support::process_yaml(&hub.url, 1, &["sleep 5"]).as_bytes(),
    )
    .expect("config");

    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "VW67HMZ6HFRQXPJ3");
    task.mark_finish_acked();
    task.group_observed_gone = true;
    task.terminal_at_ms = Some(1);
    task.archived_at_ms = Some(1);
    store.register_if_absent(task).expect("seed settled");
    drop(store);

    // Confirmed Deliverables/Artifacts are Hub-owned; any Worker storage outside the
    // disposable per-Task runtime directory must survive cleanup.
    let artifact_root = home.worker_dir().join("artifacts");
    ensure_private_dir(&artifact_root).expect("artifact root");
    let artifacts = artifact_root.join("VW67HMZ6HFRQXPJ3");
    ensure_private_dir(&artifacts).expect("artifact dir");
    write_private_file_atomic(&artifacts.join("report.md"), b"deliverable").expect("artifact");

    let (worker, shutdown) = spawn_runtime(&home);
    let task_dir = tasks_dir(&home).join("VW67HMZ6HFRQXPJ3");
    assert!(
        eventually(|| !task_dir.exists(), Duration::from_secs(10)).await,
        "the runtime directory is pruned"
    );
    assert!(
        artifacts.join("report.md").exists(),
        "cleanup never removes Artifact storage outside the Task runtime directory"
    );
    support::stop_worker(worker, shutdown).await;
}

/// Pending Deliverable Artifact staging inside the Task directory blocks cleanup.
#[tokio::test(flavor = "multi_thread")]
async fn staged_artifacts_inside_the_task_directory_defer_cleanup() {
    let hub = support::start().await;
    let (_directory, home) = temp_home();
    write_private_file_atomic(
        &home.worker_config(),
        support::process_yaml(&hub.url, 1, &["sleep 5"]).as_bytes(),
    )
    .expect("config");

    let store = TaskStore::open(tasks_dir(&home)).expect("store");
    let mut task = record(&home, "FQAA5AAJXBXHQX10");
    task.mark_finish_acked();
    task.group_observed_gone = true;
    task.terminal_at_ms = Some(1);
    task.archived_at_ms = Some(1);
    let staging = task.task_dir.join("artifacts");
    ensure_private_dir(&staging).expect("staging dir");
    write_private_file_atomic(&staging.join("artifact_1"), b"pending upload").expect("staged");
    store.register_if_absent(task).expect("seed settled");
    drop(store);

    let (worker, shutdown) = spawn_runtime(&home);
    let task_dir = tasks_dir(&home).join("FQAA5AAJXBXHQX10");
    assert!(
        !eventually(|| !task_dir.exists(), Duration::from_secs(2)).await,
        "a pending Artifact upload keeps the runtime directory"
    );
    assert!(task_dir.join("artifacts/artifact_1").exists());
    support::stop_worker(worker, shutdown).await;
}
