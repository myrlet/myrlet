#![cfg(unix)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use execution::{
    AdapterError, ExecutorAdapter, HandlingEnded, ProcessAdapter, ProcessIdentity, SubmitRequest,
    WorkerConfig,
};
use protocol::{CancelState, ExecutionRef, ExecutorKind, MyrletHome};
use serde_json::{json, Value};
use tokio::sync::mpsc::Sender;
use tokio::sync::{watch, Notify};
use worker::runtime::WorkerRuntime;
use worker_sdk::credentials::save_credentials;

use crate::support::{self, Report, StubHub};

const TASK: &str = "CDD5NYYMD1MVK3KK";
const OTHER_TASK: &str = "GRRCC7P34AM59F7W";

fn sleeping_process() -> ProcessAdapter {
    ProcessAdapter::new(
        Some("/bin/sh".into()),
        vec!["-c".into(), "exec sleep 30".into()],
    )
}

struct GatedSubmitAdapter {
    inner: ProcessAdapter,
    submit_started: Notify,
    release_submit: Notify,
    cancels: AtomicUsize,
}

impl GatedSubmitAdapter {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: sleeping_process(),
            submit_started: Notify::new(),
            release_submit: Notify::new(),
            cancels: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl ExecutorAdapter for GatedSubmitAdapter {
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        self.submit_started.notify_one();
        self.release_submit.notified().await;
        self.inner.submit(req, on_exit).await
    }

    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        self.inner.cancel(execution_ref).await
    }
}

struct GatedCancelAdapter {
    inner: ProcessAdapter,
    cancel_started: Notify,
    release_cancel: Notify,
    cancels: AtomicUsize,
}

impl GatedCancelAdapter {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: sleeping_process(),
            cancel_started: Notify::new(),
            release_cancel: Notify::new(),
            cancels: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl ExecutorAdapter for GatedCancelAdapter {
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        self.inner.submit(req, on_exit).await
    }

    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        self.cancel_started.notify_one();
        self.release_cancel.notified().await;
        self.inner.cancel(execution_ref).await
    }
}

struct UncertainFirstCancelAdapter {
    inner: ProcessAdapter,
    cancels: AtomicUsize,
}

impl UncertainFirstCancelAdapter {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: sleeping_process(),
            cancels: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl ExecutorAdapter for UncertainFirstCancelAdapter {
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        self.inner.submit(req, on_exit).await
    }

    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        if self.cancels.fetch_add(1, Ordering::SeqCst) == 0 {
            CancelState::Uncertain
        } else {
            self.inner.cancel(execution_ref).await
        }
    }
}

fn cancel_frame(task_id: &str, reason: &str) -> Value {
    support::hub_frame(
        "task.cancel",
        json!({ "taskId": task_id, "reason": reason }),
    )
}

async fn claim(hub: &mut StubHub) {
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(
        hub.next_report().await,
        Report::Claim { task_id, .. } if task_id == TASK
    ));
}

async fn frame_of(hub: &mut StubHub, kind: &str, limit: Duration) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let frame =
            tokio::time::timeout(remaining, hub.next_frame_within(Duration::from_secs(3_600)))
                .await
                .ok()?;
        if frame["kind"] == kind {
            return Some(frame);
        }
    }
}

async fn report_matching(
    hub: &mut StubHub,
    limit: Duration,
    mut matches: impl FnMut(&Report) -> bool,
) -> Option<Report> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(report) if matches(&report) => return Some(report),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

async fn wait_for_execution(hub: &mut StubHub, home: &MyrletHome) {
    report_matching(hub, Duration::from_secs(10), |report| {
        matches!(
            report,
            Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Begin {
                    round_number: 1,
                    ..
                },
                ..
            } if task_id == TASK
        )
    })
    .await
    .expect("Round 1 begins");
    assert!(
        support::eventually(
            || support::stored_record(home, TASK)
                .is_some_and(|record| record.execution_ref.is_some()),
            Duration::from_secs(5),
        )
        .await
    );
}

async fn assert_replayed_cancel(hub: &mut StubHub, reason: &str, expected_state: &str) {
    let first = frame_of(hub, "task.cancelled", Duration::from_secs(20))
        .await
        .expect("the cancellation is answered");
    let duplicate = frame_of(hub, "task.cancelled", Duration::from_secs(10))
        .await
        .expect("the duplicate cancellation is answered");
    assert_eq!(first["payload"]["state"], expected_state);
    assert_eq!(first["payload"]["reason"], reason);
    assert_eq!(duplicate["payload"], first["payload"]);
}

async fn finish_and_release_slot(hub: &mut StubHub, home: &MyrletHome) {
    assert!(report_matching(hub, Duration::from_secs(10), |report| {
        matches!(
            report,
            Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            } if task_id == TASK
        )
    })
    .await
    .is_some());
    assert!(
        support::eventually(
            || support::occupied_slots(home).is_empty(),
            Duration::from_secs(5),
        )
        .await
    );
}

async fn acknowledge_cancel(hub: &mut StubHub, home: &MyrletHome) {
    hub.send_frame(support::cancelled_ack(TASK, true));
    assert!(
        support::eventually(
            || support::stored_record(home, TASK)
                .and_then(|record| record.cancel)
                .is_some_and(|cancel| cancel.acked),
            Duration::from_secs(5),
        )
        .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_while_starting_waits_for_admission_and_replays_one_answer() {
    let mut hub = support::start().await;
    let adapter = GatedSubmitAdapter::new();
    let running = support::boot_with_adapter(
        &hub,
        &support::process_yaml(&hub.url, 1, &["sleep 30"]),
        ExecutorKind::Process,
        Arc::clone(&adapter) as Arc<dyn ExecutorAdapter>,
    );
    claim(&mut hub).await;
    tokio::time::timeout(Duration::from_secs(5), adapter.submit_started.notified())
        .await
        .expect("submit is in progress");

    assert_eq!(
        support::occupied_slots(&running.home),
        [protocol::SlotId::new("slot-1")]
    );
    let starting = support::stored_record(&running.home, TASK).unwrap();
    assert!(starting.execution_ref.is_none());
    assert!(starting.cancel.is_none());

    hub.send_frame(cancel_frame(TASK, "starting cancel"));
    hub.await_cancel_sent(TASK).await;
    hub.send_frame(cancel_frame(TASK, "different starting reason"));
    hub.await_cancel_sent(TASK).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(adapter.cancels.load(Ordering::SeqCst), 0);

    adapter.release_submit.notify_one();
    assert_replayed_cancel(&mut hub, "starting cancel", "confirmed").await;
    assert_eq!(adapter.cancels.load(Ordering::SeqCst), 1);

    acknowledge_cancel(&mut hub, &running.home).await;
    finish_and_release_slot(&mut hub, &running.home).await;
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_while_running_keeps_the_slot_until_termination_and_replays_one_answer() {
    let mut hub = support::start().await;
    let adapter = GatedCancelAdapter::new();
    let running = support::boot_with_adapter(
        &hub,
        &support::process_yaml(&hub.url, 1, &["sleep 30"]),
        ExecutorKind::Process,
        Arc::clone(&adapter) as Arc<dyn ExecutorAdapter>,
    );
    claim(&mut hub).await;
    wait_for_execution(&mut hub, &running.home).await;

    hub.send_frame(cancel_frame(TASK, "running cancel"));
    hub.await_cancel_sent(TASK).await;
    tokio::time::timeout(Duration::from_secs(5), adapter.cancel_started.notified())
        .await
        .expect("cancellation reaches the adapter");
    assert_eq!(
        support::occupied_slots(&running.home),
        [protocol::SlotId::new("slot-1")]
    );
    assert!(support::stored_record(&running.home, TASK)
        .unwrap()
        .cancel
        .is_none());

    hub.send_frame(cancel_frame(TASK, "different running reason"));
    hub.await_cancel_sent(TASK).await;
    adapter.release_cancel.notify_one();
    assert_replayed_cancel(&mut hub, "running cancel", "confirmed").await;
    assert_eq!(adapter.cancels.load(Ordering::SeqCst), 1);

    acknowledge_cancel(&mut hub, &running.home).await;
    finish_and_release_slot(&mut hub, &running.home).await;
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_while_idle_ends_the_execution_and_replays_one_answer() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    support::write_fake_claude(&fake);
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    claim(&mut hub).await;
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK).is_some_and(|record| {
                record.execution_ref.is_some()
                    && !record.rounds.is_empty()
                    && record
                        .rounds
                        .iter()
                        .all(|round| round.ended_at_ms.is_some())
                    && record.open_round().is_none()
            }),
            Duration::from_secs(15),
        )
        .await
    );
    assert_eq!(
        support::occupied_slots(&running.home),
        [protocol::SlotId::new("slot-1")]
    );

    hub.send_frame(cancel_frame(TASK, "idle cancel"));
    hub.await_cancel_sent(TASK).await;
    hub.send_frame(cancel_frame(TASK, "different idle reason"));
    hub.await_cancel_sent(TASK).await;
    assert_replayed_cancel(&mut hub, "idle cancel", "confirmed").await;

    acknowledge_cancel(&mut hub, &running.home).await;
    finish_and_release_slot(&mut hub, &running.home).await;
    assert_eq!(
        support::turns_received(&running.home.worker_tasks_dir().join(TASK)),
        1
    );
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn uncertain_cancel_keeps_the_claim_until_shutdown_cleanup_proves_termination() {
    let mut hub = support::start().await;
    let (_directory, home) = support::temp_home();
    support::write_config(
        &home,
        &format!(
            "hub: {}\nshutdownTimeoutMs: 3000\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n",
            hub.url
        ),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let adapter = UncertainFirstCancelAdapter::new();
    let mut runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    runtime.install_adapter(
        ExecutorKind::Process,
        Arc::clone(&adapter) as Arc<dyn ExecutorAdapter>,
    );
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    claim(&mut hub).await;
    wait_for_execution(&mut hub, &home).await;
    let execution_ref = support::stored_record(&home, TASK)
        .unwrap()
        .execution_ref
        .unwrap();
    let identity = ProcessIdentity::parse(execution_ref.as_str()).unwrap();
    let _guard = support::KillOnDrop(identity.pgid);

    hub.send_frame(cancel_frame(TASK, "uncertain cancel"));
    hub.await_cancel_sent(TASK).await;
    let answered = frame_of(&mut hub, "task.cancelled", Duration::from_secs(10))
        .await
        .expect("the uncertain cancellation is answered");
    assert_eq!(answered["payload"]["state"], "uncertain");
    assert_eq!(answered["payload"]["reason"], "uncertain cancel");
    assert_eq!(adapter.cancels.load(Ordering::SeqCst), 1);
    assert!(support::process_alive(identity.pgid));
    let record = support::stored_record(&home, TASK).unwrap();
    assert_eq!(
        record.cancel.as_ref().map(|cancel| cancel.state),
        Some(CancelState::Uncertain)
    );
    assert_eq!(
        support::occupied_slots(&home),
        [protocol::SlotId::new("slot-1")]
    );
    acknowledge_cancel(&mut hub, &home).await;

    hub.send_frame(support::wakeup_frame(OTHER_TASK));
    hub.send_frame(cancel_frame(TASK, "different uncertain reason"));
    hub.await_cancel_sent(TASK).await;
    let replay = frame_of(&mut hub, "task.cancelled", Duration::from_secs(10))
        .await
        .expect("the stored uncertain answer is replayed");
    assert_eq!(replay["payload"], answered["payload"]);
    assert_eq!(adapter.cancels.load(Ordering::SeqCst), 1);
    let claimed_other = report_matching(
        &mut hub,
        Duration::from_millis(100),
        |report| matches!(report, Report::Claim { task_id, .. } if task_id == OTHER_TASK),
    )
    .await;
    assert!(
        claimed_other.is_none(),
        "the retained claim keeps the only Slot occupied"
    );

    shutdown.send(true).expect("shutdown");
    let result = tokio::time::timeout(Duration::from_secs(6), worker)
        .await
        .expect("shutdown respects its bound")
        .expect("worker task");
    assert!(result.is_ok());
    assert_eq!(adapter.cancels.load(Ordering::SeqCst), 2);
    assert!(!support::process_alive(identity.pgid));
    assert!(!hub.saw_finish(), "shutdown fabricates no Finish");
    let after = support::stored_record(&home, TASK).unwrap();
    assert_eq!(
        after.cancel.as_ref().map(|cancel| cancel.state),
        Some(CancelState::Uncertain)
    );
    assert_eq!(
        after
            .cancel
            .as_ref()
            .and_then(|cancel| cancel.reason.as_deref()),
        Some("uncertain cancel")
    );
}
