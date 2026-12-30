use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use execution::{
    AdapterError, ExecutorAdapter, HandlingEnded, LocalRound, LocalTaskRecord, Probe,
    ProcessIdentity, RecoverRequest, RecoveryOutcome, SubmitRequest,
};
use protocol::{
    ensure_private_dir, CancelState, ExecutionRef, ExecutorKind, LifecycleEvent, MyrletHome,
    RoundEndReason, SlotId, TaskId, WorkerId,
};
use tokio::time::{sleep, timeout};

use super::RECOVERY_CONCURRENCY;
use crate::runtime::{WorkerConfig, WorkerCredentials, WorkerRuntime, REPORT_POLL};

struct BlockingRecovery {
    barrier: Option<Arc<tokio::sync::Barrier>>,
    entered: AtomicUsize,
    active: AtomicUsize,
    max_active: AtomicUsize,
}

impl BlockingRecovery {
    fn with_barrier(count: usize) -> Arc<Self> {
        Arc::new(Self {
            barrier: Some(Arc::new(tokio::sync::Barrier::new(count))),
            entered: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
        })
    }

    fn hanging() -> Arc<Self> {
        Arc::new(Self {
            barrier: None,
            entered: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
        })
    }
}

struct BoundedRecovery {
    release: Arc<tokio::sync::Semaphore>,
    started: AtomicUsize,
    progress: tokio::sync::watch::Sender<usize>,
    active: AtomicUsize,
    max_active: AtomicUsize,
}

impl BoundedRecovery {
    fn new() -> (Arc<Self>, tokio::sync::watch::Receiver<usize>) {
        let (progress, started) = tokio::sync::watch::channel(0);
        (
            Arc::new(Self {
                release: Arc::new(tokio::sync::Semaphore::new(0)),
                started: AtomicUsize::new(0),
                progress,
                active: AtomicUsize::new(0),
                max_active: AtomicUsize::new(0),
            }),
            started,
        )
    }
}

struct ActiveGuard<'a>(&'a AtomicUsize);

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl ExecutorAdapter for BlockingRecovery {
    async fn submit(
        &self,
        _req: SubmitRequest,
        _on_exit: tokio::sync::mpsc::Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        panic!("recovery test adapter never submits");
    }

    async fn cancel(&self, _execution_ref: &ExecutionRef) -> CancelState {
        CancelState::Unsupported
    }

    async fn recover(
        &self,
        _request: RecoverRequest,
        _on_exit: tokio::sync::mpsc::Sender<HandlingEnded>,
    ) -> RecoveryOutcome {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        self.entered.fetch_add(1, Ordering::SeqCst);
        let _guard = ActiveGuard(&self.active);
        if let Some(barrier) = &self.barrier {
            let _ = barrier.wait().await;
        } else {
            std::future::pending::<()>().await;
        }
        RecoveryOutcome::Live
    }
}

#[async_trait]
impl ExecutorAdapter for BoundedRecovery {
    async fn submit(
        &self,
        _req: SubmitRequest,
        _on_exit: tokio::sync::mpsc::Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        panic!("bounded recovery test adapter never submits");
    }

    async fn cancel(&self, _execution_ref: &ExecutionRef) -> CancelState {
        CancelState::Unsupported
    }

    async fn recover(
        &self,
        _request: RecoverRequest,
        _on_exit: tokio::sync::mpsc::Sender<HandlingEnded>,
    ) -> RecoveryOutcome {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        let started = self.started.fetch_add(1, Ordering::SeqCst) + 1;
        self.progress.send_replace(started);
        let permit = self
            .release
            .acquire()
            .await
            .expect("recovery release semaphore stays open");
        permit.forget();
        self.active.fetch_sub(1, Ordering::SeqCst);
        RecoveryOutcome::Live
    }
}

async fn await_recovery_started(
    started: &mut tokio::sync::watch::Receiver<usize>,
    expected: usize,
) {
    timeout(Duration::from_secs(3), async {
        loop {
            if *started.borrow_and_update() >= expected {
                return;
            }
            started.changed().await.expect("started watch stays open");
        }
    })
    .await
    .unwrap_or_else(|_| panic!("recovery did not start {expected} probes"));
}

fn recovery_runtime(directory: &tempfile::TempDir) -> (WorkerRuntime, MyrletHome) {
    let home = MyrletHome::resolve(Some(directory.path())).unwrap();
    ensure_private_dir(&home.worker_dir()).unwrap();
    protocol::write_private_file_atomic(
        &home.worker_config(),
        b"hub: http://127.0.0.1:1\nslots: 10\nexecutors:\n  - kind: claude\n    path: /bin/sh\n",
    )
    .unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let credentials = WorkerCredentials {
        worker_id: WorkerId::new("0000000000000000").unwrap(),
        credential: "recovery-test-credential".to_owned(),
    };
    let runtime = WorkerRuntime::new(home.clone(), config, credentials).unwrap();
    (runtime, home)
}

fn seed_shim_recovery(
    store: &execution::TaskStore,
    home: &MyrletHome,
    index: usize,
    execution_ref: &str,
) {
    let id = TaskId::new(format!("000000000000000{index}")).unwrap();
    let dir = home.worker_tasks_dir().join(id.as_str());
    ensure_private_dir(&dir).unwrap();
    let mut record = LocalTaskRecord::new(
        id,
        SlotId::new(format!("slot-{index}")),
        ExecutorKind::Claude,
        dir.clone(),
    );
    record.execution_ref = Some(ExecutionRef::new(execution_ref));
    record.shim_pid = Some(1);
    record.shim_socket = Some(dir.join("shim.sock"));
    store.register_if_absent(record).unwrap();
}

enum Fault {
    Read,
    SettleSave,
}

#[tokio::test]
async fn unresolved_managed_watcher_hands_the_slot_back_to_the_probe() {
    let directory = tempfile::tempdir().unwrap();
    let home = MyrletHome::resolve(Some(directory.path())).unwrap();
    ensure_private_dir(&home.worker_dir()).unwrap();
    protocol::write_private_file_atomic(
        &home.worker_config(),
        b"hub: http://127.0.0.1:1\nslots: 1\nexecutors:\n  - kind: process\n",
    )
    .unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let credentials = WorkerCredentials {
        worker_id: WorkerId::new("0000000000000000").unwrap(),
        credential: "test-worker-credential".to_owned(),
    };
    let runtime = WorkerRuntime::new(home.clone(), config, credentials).unwrap();
    let core = runtime.core;
    let id = TaskId::new("0000000000000001").unwrap();
    let dir = home.worker_tasks_dir().join(id.as_str());
    ensure_private_dir(&dir).unwrap();

    let mut child = tokio::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let identity = ProcessIdentity::capture(child.id().unwrap()).unwrap();
    let execution_ref = ExecutionRef::new(identity.encode());
    let mut record = LocalTaskRecord::new(
        id.clone(),
        SlotId::new("slot-1"),
        ExecutorKind::Process,
        dir,
    );
    record.execution_ref = Some(execution_ref.clone());
    core.store.register_if_absent(record).unwrap();
    core.registry.entry(&id).set_runner_managed();

    let exit_handler = tokio::spawn(core.clone().run_exit_handler());
    let probe = tokio::spawn(core.clone().run_slot_probe());
    core.on_exit
        .send(execution::HandlingEnded {
            reason: RoundEndReason::Terminated,
            exit_success: None,
            task_id: id.clone(),
            execution_ref,
            group_gone: false,
        })
        .await
        .unwrap();

    timeout(Duration::from_secs(2), async {
        while core.registry.entry(&id).runner_managed() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the unresolved watcher releases managed ownership");
    assert_eq!(execution::probe_identity(&identity), Probe::Alive);
    let pending = core.store.get(&id).unwrap();
    assert!(!pending.group_observed_gone);
    assert!(!pending.finish_pending());
    assert!(core.store.pending_group_probe(&id).is_some());

    child.kill().await.unwrap();
    let finished = timeout(Duration::from_secs(3), async {
        loop {
            let record = core.store.get(&id).unwrap();
            if record.group_observed_gone && record.finish_pending() {
                break record;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the Slot probe reconciles the group after it disappears");
    assert!(finished.lifecycle_is_finishing());

    probe.abort();
    exit_handler.abort();
}

#[tokio::test]
async fn dead_shim_retries_unreadable_native_records() {
    recover_after(Fault::Read).await;
}

#[tokio::test]
async fn dead_shim_retries_failed_settle_save() {
    recover_after(Fault::SettleSave).await;
}

async fn recover_after(fault: Fault) {
    let directory = tempfile::tempdir().unwrap();
    let home = MyrletHome::resolve(Some(directory.path())).unwrap();
    ensure_private_dir(&home.worker_dir()).unwrap();
    protocol::write_private_file_atomic(
        &home.worker_config(),
        b"hub: http://127.0.0.1:1\nslots: 2\nexecutors:\n  - kind: claude\n    path: /bin/sh\n",
    )
    .unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let credentials = WorkerCredentials {
        worker_id: WorkerId::new("0000000000000000").unwrap(),
        credential: "test-worker-credential".to_owned(),
    };
    let id = TaskId::new("0000000000000001").unwrap();
    let dir = home.worker_tasks_dir().join(id.as_str());
    let runtime = WorkerRuntime::new(home, config, credentials).unwrap();
    let core = runtime.core;
    ensure_private_dir(&dir).unwrap();
    let mut record = LocalTaskRecord::new(
        id.clone(),
        SlotId::new("slot-1"),
        ExecutorKind::Claude,
        dir.clone(),
    );
    record.execution_ref = Some(ExecutionRef::new("pg:previous-boot:123:1"));
    record.shim_pid = Some(1);
    record.shim_socket = Some(dir.join("shim.sock"));
    record.rounds.push(LocalRound {
        start_offset: Some(0),
        ..LocalRound::new(1, 1)
    });
    let events = record.events_path();
    let native =
        br#"{"type":"assistant","message":{"content":[{"type":"text","text":"native answer"}]}}
{"type":"result","subtype":"success","is_error":false,"result":"native answer"}
"#;
    protocol::write_private_file_atomic(&events, native).unwrap();
    core.store.register_if_absent(record).unwrap();

    // Keep the open Round in the store. Only its Settle needs a write during replay.
    let blocked = match fault {
        Fault::Read => events,
        Fault::SettleSave => dir.join("task.json"),
    };
    let saved = dir.join("saved");
    fs::rename(&blocked, &saved).unwrap();
    match fault {
        Fault::Read => std::os::unix::fs::symlink(&dir, &blocked).unwrap(),
        Fault::SettleSave => fs::create_dir(&blocked).unwrap(),
    }
    timeout(Duration::from_secs(3), core.clone().recover())
        .await
        .unwrap();
    let probe = tokio::spawn(core.clone().run_slot_probe());
    sleep(REPORT_POLL * 2).await;
    let pending = core.store.get(&id).unwrap();
    assert!(pending.open_round().is_some());
    assert!(!pending.group_observed_gone);
    assert!(!pending.finish_pending());
    assert!(pending.lifecycle.head().is_none());
    assert!(core.registry.entry(&id).runner_managed());

    if matches!(fault, Fault::SettleSave) {
        fs::remove_dir(&blocked).unwrap();
    }
    fs::rename(saved, blocked).unwrap();
    let mut record = timeout(Duration::from_secs(8), async {
        loop {
            let record = core.store.get(&id).unwrap();
            if record.lifecycle_is_finishing() {
                break record;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    probe.abort();
    assert_eq!(
        record.rounds[0].result_text.as_deref(),
        Some("native answer")
    );
    assert_eq!(record.rounds[0].end_offset, Some(native.len() as u64));
    assert_eq!(
        record.lifecycle.acknowledge(1),
        Some(LifecycleEvent::Settle {
            round_number: 1,
            reason: RoundEndReason::Idle,
        })
    );
    assert_eq!(
        record.lifecycle.acknowledge(2),
        Some(LifecycleEvent::Finish)
    );
    assert!(record.lifecycle.head().is_none());
}

#[tokio::test]
async fn surviving_shim_recovery_probes_run_concurrently() {
    let directory = tempfile::tempdir().unwrap();
    let (mut runtime, home) = recovery_runtime(&directory);
    let adapter = BlockingRecovery::with_barrier(RECOVERY_CONCURRENCY);
    runtime.install_adapter(ExecutorKind::Claude, adapter.clone());
    let core = runtime.core;
    for index in 1..=RECOVERY_CONCURRENCY {
        seed_shim_recovery(&core.store, &home, index, "opaque");
    }

    timeout(Duration::from_secs(2), core.clone().recover())
        .await
        .expect("all recovery probes entered the barrier concurrently");
    assert_eq!(adapter.entered.load(Ordering::SeqCst), RECOVERY_CONCURRENCY);
    assert_eq!(
        adapter.max_active.load(Ordering::SeqCst),
        RECOVERY_CONCURRENCY,
        "all probes were in flight at the same time"
    );
    assert_eq!(adapter.active.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn recovery_probes_are_bounded_and_drain_queued_tasks() {
    let directory = tempfile::tempdir().unwrap();
    let (mut runtime, home) = recovery_runtime(&directory);
    let (adapter, mut started) = BoundedRecovery::new();
    runtime.install_adapter(ExecutorKind::Claude, adapter.clone());
    let core = runtime.core;
    for index in 1..=RECOVERY_CONCURRENCY + 1 {
        seed_shim_recovery(&core.store, &home, index, "opaque");
    }

    let recovery = tokio::spawn(core.clone().recover());
    await_recovery_started(&mut started, RECOVERY_CONCURRENCY).await;
    assert_eq!(
        *started.borrow(),
        RECOVERY_CONCURRENCY,
        "the queued Task must wait for an in-flight probe to finish"
    );
    assert_eq!(adapter.active.load(Ordering::SeqCst), RECOVERY_CONCURRENCY);
    assert_eq!(
        adapter.max_active.load(Ordering::SeqCst),
        RECOVERY_CONCURRENCY
    );

    adapter.release.add_permits(1);
    await_recovery_started(&mut started, RECOVERY_CONCURRENCY + 1).await;
    assert_eq!(
        adapter.max_active.load(Ordering::SeqCst),
        RECOVERY_CONCURRENCY,
        "starting the queued probe must not raise active recovery above the bound"
    );
    assert_eq!(adapter.active.load(Ordering::SeqCst), RECOVERY_CONCURRENCY);

    adapter.release.add_permits(RECOVERY_CONCURRENCY);
    timeout(Duration::from_secs(3), recovery)
        .await
        .expect("recovery drains once permits are available")
        .expect("recovery task joins");
    assert_eq!(adapter.active.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn slow_shim_recovery_escalates_and_shutdown_aborts_every_task() {
    let directory = tempfile::tempdir().unwrap();
    let (mut runtime, home) = recovery_runtime(&directory);
    let adapter = BlockingRecovery::hanging();
    runtime.install_adapter(ExecutorKind::Claude, adapter.clone());
    let core = runtime.core;
    for index in 1..=RECOVERY_CONCURRENCY {
        // A different boot proves the recorded group gone, so escalation uses the short
        // replay wait instead of the full shim status bound.
        seed_shim_recovery(&core.store, &home, index, "pg:previous-boot:123:1");
    }

    timeout(Duration::from_secs(3), core.clone().recover())
        .await
        .expect("slow recovery escalates to the background");
    assert_eq!(
        adapter.active.load(Ordering::SeqCst),
        RECOVERY_CONCURRENCY,
        "every timed-out probe continues in the background"
    );
    assert!(
        core.lifecycle_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
            >= RECOVERY_CONCURRENCY,
        "background recoveries remain tracked for shutdown"
    );

    core.detach_drivers().await;
    assert_eq!(
        adapter.active.load(Ordering::SeqCst),
        0,
        "shutdown aborts every background recovery future"
    );
    assert!(
        core.lifecycle_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "shutdown drains and awaits every tracked recovery task"
    );
}
