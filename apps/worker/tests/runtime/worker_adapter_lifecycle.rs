//! Adapter lifecycle and recovery: a committed Task keeps the adapter that admitted it
//! until its handling ends, a resolved claim leaves no adapter pinned behind, and a
//! restarted Worker re-probes each recorded execution.

#![cfg(unix)]

use crate::support;

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use execution::{
    AdapterError, ExecutorAdapter, HandlingEnded, LocalTaskRecord, SubmitRequest, TaskStore,
    WorkerConfig,
};
use protocol::{
    ensure_private_dir, write_private_file_atomic, CancelState, ExecutionRef, ExecutorKind,
    MyrletHome, SlotId, TaskId,
};
use support::{eventually, temp_home, write_config, Report};
use tokio::sync::{mpsc::Sender, watch};
use worker::runtime::WorkerRuntime;

async fn wait_for_task(home: &MyrletHome, task_id: &str) {
    let record = home.worker_tasks_dir().join(task_id).join("task.json");
    assert!(
        eventually(|| record.exists(), Duration::from_secs(5)).await,
        "the Task {task_id} is registered on disk"
    );
}

async fn wait_for_report(
    hub: &mut support::StubHub,
    limit: Duration,
    mut predicate: impl FnMut(&Report) -> bool,
) -> Option<Report> {
    let deadline = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(report) if predicate(&report) => return Some(report),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

async fn wait_for_frame(
    hub: &mut support::StubHub,
    kind: &str,
    limit: Duration,
) -> Option<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_frame()).await {
            Ok(frame) if frame["kind"] == kind => return Some(frame),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    None
}

/// Records that it was chosen for a named ACP instance by failing with its own label.
struct MarkerAdapter(&'static str);

#[async_trait]
impl ExecutorAdapter for MarkerAdapter {
    async fn submit(
        &self,
        _req: SubmitRequest,
        _on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        Err(AdapterError::Spawn {
            executor: self.0.to_owned(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "marker"),
        })
    }

    async fn cancel(&self, _execution_ref: &ExecutionRef) -> CancelState {
        CancelState::Unsupported
    }
}

/// Boot a Worker with two named ACP instances and return the durable record of the first
/// claimed Task after its selected adapter reports the submitted failure.
async fn named_acp_selection(
    fixture: support::ClaimFixture,
) -> (LocalTaskRecord, String, MyrletHome) {
    let mut hub = support::start_with_claim_fixture(ExecutorKind::Acp, fixture).await;
    let (_directory, home) = temp_home();
    let yaml = format!(
        "hub: {}\nslots: 1\nexecutors:\n  - kind: acp\n    name: dsh\n    path: /bin/true\n    models: [deepseek-chat]\n  - kind: acp\n    name: opencode\n    path: /bin/true\n    models: [anthropic/claude-sonnet-4]\n",
        hub.url
    );
    write_config(&home, &yaml);
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    worker_sdk::credentials::save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let mut runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    runtime.install_named_adapter(
        ExecutorKind::Acp,
        Some("dsh".into()),
        Arc::new(MarkerAdapter("dsh")),
    );
    runtime.install_named_adapter(
        ExecutorKind::Acp,
        Some("opencode".into()),
        Arc::new(MarkerAdapter("opencode")),
    );
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    hub.complete_handshake().await;
    let task_id = "ABCDEFGHJKMNPQRS";
    hub.send_frame(support::wakeup_frame(task_id));
    let id = TaskId::new(task_id).unwrap();
    let tasks = home.worker_tasks_dir();
    assert!(
        eventually(
            || TaskStore::open(tasks.clone())
                .ok()
                .and_then(|store| store.get(&id))
                .is_some_and(|record| record.submit_error.is_some()),
            Duration::from_secs(10),
        )
        .await,
        "the Task recorded its selected adapter's start failure"
    );
    let record = TaskStore::open(tasks)
        .expect("store")
        .get(&id)
        .expect("record");
    let _ = shutdown.send(true);
    let _ = worker.await;
    (record, hub.url, home)
}

/// A soft name preference selects that named ACP adapter and persists its alias; otherwise
/// an exact model match selects the matching instance.
#[tokio::test(flavor = "multi_thread")]
async fn named_acp_instances_route_by_alias_then_listed_model() {
    let (record, _url, _home) = named_acp_selection(support::ClaimFixture {
        preferred_executor_name: Some("opencode".into()),
        preferred_model: Some("deepseek-chat".into()),
        ..support::ClaimFixture::default()
    })
    .await;
    assert_eq!(record.executor_kind, ExecutorKind::Acp);
    assert_eq!(record.executor_name.as_deref(), Some("opencode"));
    assert!(record
        .submit_error
        .as_deref()
        .is_some_and(|error| error.contains("opencode")));

    let (record, _url, _home) = named_acp_selection(support::ClaimFixture {
        preferred_model: Some("anthropic/claude-sonnet-4".into()),
        ..support::ClaimFixture::default()
    })
    .await;
    assert_eq!(record.executor_name.as_deref(), Some("opencode"));
    assert!(record
        .submit_error
        .as_deref()
        .is_some_and(|error| error.contains("opencode")));

    let (record, _url, _home) = named_acp_selection(support::ClaimFixture {
        preferred_model: Some("unlisted-model".into()),
        ..support::ClaimFixture::default()
    })
    .await;
    assert_eq!(
        record.executor_name.as_deref(),
        Some("dsh"),
        "an unmatched model falls back to declaration order"
    );
}

/// A native Harness adapter whose slow open writes evidence before failing, so an Activity
/// tracker seeded before submission would upload an Activity timeline that never started.
struct SlowFailedHarness {
    event: String,
    written: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait]
impl ExecutorAdapter for SlowFailedHarness {
    async fn submit(
        &self,
        req: SubmitRequest,
        _on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        write_private_file_atomic(&req.task_dir.join("events.jsonl"), self.event.as_bytes())
            .expect("write native event");
        self.written.notify_one();
        self.release.notified().await;
        Err(AdapterError::Start {
            executor: "claude".to_owned(),
            diagnostic: "native session did not open".to_owned(),
            reason: protocol::RoundEndReason::Terminated,
            exit_success: Some(false),
            start_failure: false,
        })
    }

    async fn cancel(&self, _execution_ref: &ExecutionRef) -> CancelState {
        CancelState::Unsupported
    }
}

/// A Harness that submits successfully and emits native output, but then makes its own
/// Task directory invalid so persisting the execution identity fails.
struct IdentityWriteFailingHarness {
    event: String,
    execution_ref: ExecutionRef,
    exits: std::sync::Mutex<Option<Sender<HandlingEnded>>>,
}

impl IdentityWriteFailingHarness {
    fn new(event: String) -> Arc<Self> {
        Arc::new(Self {
            event,
            execution_ref: ExecutionRef::new("pg_identity_write_failed"),
            exits: std::sync::Mutex::new(None),
        })
    }

    async fn finish(&self, task_id: TaskId) {
        let sender = self
            .exits
            .lock()
            .unwrap()
            .take()
            .expect("submission stored the exit channel");
        sender
            .send(HandlingEnded {
                reason: protocol::RoundEndReason::Closed,
                exit_success: Some(true),
                task_id,
                execution_ref: self.execution_ref.clone(),
                group_gone: true,
            })
            .await
            .expect("end of handling sent");
    }
}

#[async_trait]
impl ExecutorAdapter for IdentityWriteFailingHarness {
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        use std::os::unix::fs::PermissionsExt;

        write_private_file_atomic(&req.task_dir.join("events.jsonl"), self.event.as_bytes())
            .expect("write native event");
        // Identity persistence verifies the Task directory is private; widening it makes
        // that write fail deterministically while leaving the Activity file readable.
        std::fs::set_permissions(&req.task_dir, std::fs::Permissions::from_mode(0o755))
            .expect("widen task dir mode");
        *self.exits.lock().unwrap() = Some(on_exit);
        Ok(self.execution_ref.clone())
    }

    async fn cancel(&self, _execution_ref: &ExecutionRef) -> CancelState {
        CancelState::Unsupported
    }
}

/// A fake adapter whose Runner exit callback is held until the test releases it, while its
/// recorded execution reference already probes as gone. The Slot probe must not preempt the
/// callback's authoritative exit classification.
struct HoldingExitHarness {
    execution_ref: ExecutionRef,
    exits: std::sync::Mutex<Option<Sender<HandlingEnded>>>,
}

impl HoldingExitHarness {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            execution_ref: ExecutionRef::new(far_past_gone_ref()),
            exits: std::sync::Mutex::new(None),
        })
    }

    async fn finish(
        &self,
        task_id: TaskId,
        reason: protocol::RoundEndReason,
        exit_success: Option<bool>,
    ) {
        let sender = self
            .exits
            .lock()
            .unwrap()
            .take()
            .expect("submission stored the exit channel");
        sender
            .send(HandlingEnded {
                reason,
                exit_success,
                task_id,
                execution_ref: self.execution_ref.clone(),
                group_gone: true,
            })
            .await
            .expect("end of handling sent");
    }
}

#[async_trait]
impl ExecutorAdapter for HoldingExitHarness {
    async fn submit(
        &self,
        _req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        *self.exits.lock().unwrap() = Some(on_exit);
        Ok(self.execution_ref.clone())
    }

    async fn cancel(&self, _execution_ref: &ExecutionRef) -> CancelState {
        CancelState::Unsupported
    }
}

/// A fake adapter that persists its execution reference through the spawn hook while its
/// `submit` future is still pending, then later hands ownership to the managed exit callback.
struct SpawnAndHoldHarness {
    execution_ref: ExecutionRef,
    spawned: tokio::sync::Notify,
    release: tokio::sync::Notify,
    exits: std::sync::Mutex<Option<Sender<HandlingEnded>>>,
}

impl SpawnAndHoldHarness {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            execution_ref: ExecutionRef::new(far_past_gone_ref()),
            spawned: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            exits: std::sync::Mutex::new(None),
        })
    }

    async fn finish(
        &self,
        task_id: TaskId,
        reason: protocol::RoundEndReason,
        exit_success: Option<bool>,
    ) {
        let sender = self
            .exits
            .lock()
            .unwrap()
            .take()
            .expect("submission stored the exit channel");
        sender
            .send(HandlingEnded {
                reason,
                exit_success,
                task_id,
                execution_ref: self.execution_ref.clone(),
                group_gone: true,
            })
            .await
            .expect("end of handling sent");
    }
}

#[async_trait]
impl ExecutorAdapter for SpawnAndHoldHarness {
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        *self.exits.lock().unwrap() = Some(on_exit);
        if let Some(on_spawn) = &req.on_spawn {
            on_spawn.record(&self.execution_ref).await;
        }
        self.spawned.notify_one();
        self.release.notified().await;
        Ok(self.execution_ref.clone())
    }

    async fn cancel(&self, _execution_ref: &ExecutionRef) -> CancelState {
        CancelState::Unsupported
    }
}

/// Restore the exact private Task directory mode even when the test fails early.
struct RestorePrivateDir(std::path::PathBuf);

impl RestorePrivateDir {
    fn block_writes(path: std::path::PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        Self(path)
    }

    fn restore(&self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

impl Drop for RestorePrivateDir {
    fn drop(&mut self) {
        self.restore();
    }
}

async fn next_lifecycle(hub: &mut support::StubHub, expected_seq: u64) -> protocol::LifecycleEvent {
    let report = wait_for_report(hub, Duration::from_secs(8), |report| {
        matches!(report, Report::Lifecycle { .. })
    })
    .await;
    let Some(Report::Lifecycle { seq, event, .. }) = report else {
        panic!("missing lifecycle report {expected_seq}");
    };
    assert_eq!(seq, expected_seq);
    event
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_write_retries_the_managed_exit_after_storage_recovers() {
    use protocol::{LifecycleEvent, RoundEndReason};
    const TASK: &str = "T4DYT6W8J2N5Q7R9";
    let mut hub = support::start().await;
    let adapter = HoldingExitHarness::new();
    let running = support::boot_with_adapter(
        &hub,
        &support::process_yaml(&hub.url, 1, &["true"]),
        ExecutorKind::Process,
        adapter.clone(),
    );
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(
        next_lifecycle(&mut hub, 1).await,
        LifecycleEvent::Begin { .. }
    ));
    assert!(
        eventually(
            || support::stored_record(&running.home, TASK)
                .is_some_and(|record| record.lifecycle.head().is_none()),
            Duration::from_secs(5)
        )
        .await
    );
    let restore = RestorePrivateDir::block_writes(running.home.worker_tasks_dir().join(TASK));
    adapter
        .finish(TaskId::new(TASK).unwrap(), RoundEndReason::Timeout, None)
        .await;
    assert!(
        wait_for_report(&mut hub, Duration::from_millis(750), |report| matches!(
            report,
            Report::Lifecycle { .. }
        ))
        .await
        .is_none()
    );
    restore.restore();
    assert_eq!(
        next_lifecycle(&mut hub, 2).await,
        LifecycleEvent::Settle {
            round_number: 1,
            reason: RoundEndReason::Timeout
        }
    );
    assert_eq!(next_lifecycle(&mut hub, 3).await, LifecycleEvent::Finish);
    running.stop().await;
}

#[derive(Default)]
struct MissingBinary {
    submissions: std::sync::atomic::AtomicUsize,
    failed: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait]
impl ExecutorAdapter for MissingBinary {
    async fn submit(
        &self,
        req: SubmitRequest,
        _on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        self.submissions
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let source = std::process::Command::new(req.task_dir.join("no-such-harness"))
            .spawn()
            .unwrap_err();
        self.failed.notify_one();
        self.release.notified().await;
        Err(AdapterError::Spawn {
            executor: "no-such-harness".into(),
            source,
        })
    }

    async fn cancel(&self, _execution_ref: &ExecutionRef) -> CancelState {
        CancelState::Unsupported
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_write_retries_missing_binary_without_resubmitting() {
    use protocol::LifecycleEvent;
    const TASK: &str = "H7K3M9Q2R5T8W6NX";
    let mut hub = support::start_with_claude_executor().await;
    let adapter = Arc::new(MissingBinary::default());
    let running = support::boot_with_adapter(
        &hub,
        &support::claude_yaml(&hub.url, 1, "/bin/sh"),
        ExecutorKind::Claude,
        adapter.clone(),
    );
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    tokio::time::timeout(Duration::from_secs(5), adapter.failed.notified())
        .await
        .unwrap();
    let restore = RestorePrivateDir::block_writes(running.home.worker_tasks_dir().join(TASK));
    adapter.release.notify_one();
    tokio::time::sleep(Duration::from_millis(250)).await;
    restore.restore();
    assert!(
        support::stored_record(&running.home, TASK).is_some_and(|record| !record.finish_pending())
    );
    assert!(
        matches!(next_lifecycle(&mut hub, 1).await, LifecycleEvent::Terminated { diagnostic } if diagnostic.contains("no-such-harness"))
    );
    assert_eq!(next_lifecycle(&mut hub, 2).await, LifecycleEvent::Finish);
    assert!(
        eventually(
            || support::stored_record(&running.home, TASK)
                .is_some_and(|record| record.finish_acked() && record.lifecycle.head().is_none()),
            Duration::from_secs(5)
        )
        .await
    );
    assert_eq!(
        adapter
            .submissions
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    running.stop().await;
}

// Keep the child alive until the test observes its durable execution identity.
fn wait_for_release(marker: &std::path::Path) -> String {
    format!(
        "i=0; while [ ! -f '{}' ]; do i=$((i+1)); [ $i -lt 500 ] || exit 1; sleep 0.02; done",
        marker.display()
    )
}

async fn release_started_task(home: &MyrletHome, task: &str, marker: &std::path::Path) {
    assert!(
        eventually(
            || support::stored_record(home, task)
                .is_some_and(|record| record.execution_ref.is_some()),
            Duration::from_secs(5)
        )
        .await,
        "execution identity persisted for {task}"
    );
    std::fs::write(marker, []).expect("release started child");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_task_releases_its_pinned_adapter_and_slot() {
    let mut hub = support::start().await;
    let (directory, home) = temp_home();
    let marker = directory.path().join("release");
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[&wait_for_release(&marker)]),
    );
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("GTAWJR6J12RSW289"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&home, "GTAWJR6J12RSW289").await;
    release_started_task(&home, "GTAWJR6J12RSW289", &marker).await;

    let finish = wait_for_report(&mut hub, Duration::from_secs(8), |report| {
        matches!(
            report,
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            }
        )
    })
    .await;
    assert!(finish.is_some(), "the Task finished");
    assert!(
        eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "an acknowledged Finish frees the Slot",
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_committed_claim_runs_the_executor_kind_the_hub_resolved() {
    // The Hub answers the claim with `claude` while the Worker's default (first) Executor is
    // `process`. The Worker must run the resolved kind, not the default adapter it pinned
    // while choosing a Slot; each Executor writes its own marker so the started process is
    // observable rather than inferred.
    let mut hub = support::start_with_claude_executor().await;
    let (directory, home) = temp_home();
    let process_marker = directory.path().join("process-ran");
    let claude_marker = directory.path().join("claude-ran");
    let fake = support::write_script(
        directory.path(),
        "claude",
        &format!(
            "#!/bin/sh\n: > '{}'\nexec sleep 5\n",
            claude_marker.display()
        ),
    );
    write_config(
        &home,
        &format!(
            "hub: {}\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: ['-c', ': > {}']\n  - kind: claude\n    path: {}\n",
            hub.url,
            process_marker.display(),
            fake.display()
        ),
    );
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("DV3PRNPCRA5E23M1"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&home, "DV3PRNPCRA5E23M1").await;

    assert!(
        eventually(|| claude_marker.exists(), Duration::from_secs(5)).await,
        "the Hub-resolved `claude` Executor ran"
    );
    assert!(
        !process_marker.exists(),
        "the default `process` Executor pinned while choosing a Slot must not run"
    );
    let record = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("DV3PRNPCRA5E23M1").unwrap())
        .expect("registered Task");
    assert_eq!(record.executor_kind, ExecutorKind::Claude);

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_claim_drops_its_pending_adapter() {
    let mut hub = support::start_with_refused_claim().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;

    hub.send_frame(support::wakeup_frame("23S8D4RQE07Z1D4P"));
    let claim = hub.next_report().await;
    assert!(
        matches!(&claim, Report::Claim { task_id, .. } if task_id == "23S8D4RQE07Z1D4P"),
        "the claim is attempted: {claim:?}",
    );

    let registered = home.worker_tasks_dir().join("23S8D4RQE07Z1D4P/task.json");
    assert!(!registered.exists(), "a refused claim registers no Task");

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_context_refusal_clears_the_claim_and_a_later_wakeup_retries() {
    let mut hub = support::start_with_oversized_first_claim().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("VZ9K6TKDFCAWYKJ8"));
    assert!(
        matches!(hub.next_report().await, Report::Claim { task_id, .. } if task_id == "VZ9K6TKDFCAWYKJ8"),
        "the first claim is attempted"
    );
    let registered = home.worker_tasks_dir().join("VZ9K6TKDFCAWYKJ8/task.json");
    assert!(
        !registered.exists(),
        "an oversized refusal registers no Task"
    );

    // The refusal is definite, so the Worker holds no pending claim: once the Context is
    // corrected the Hub hints again and the same Worker claims and admits the Task.
    hub.send_frame(support::wakeup_frame("VZ9K6TKDFCAWYKJ8"));
    assert!(
        matches!(hub.next_report().await, Report::Claim { task_id, .. } if task_id == "VZ9K6TKDFCAWYKJ8"),
        "a later wakeup retries the claim"
    );
    wait_for_task(&home, "VZ9K6TKDFCAWYKJ8").await;

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unacknowledged_cancel_retries_until_acked_and_retires() {
    // The Hub fails every lifecycle Finish, so only the cancellation acknowledgement can release
    // the pinned adapter.
    let mut hub = support::start_with_failing_finish().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("DKHV42K6B86VYZFV"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&home, "DKHV42K6B86VYZFV").await;

    hub.send_frame(hub.cancel_frame("DKHV42K6B86VYZFV"));
    let cancelled = wait_for_frame(&mut hub, "task.cancelled", Duration::from_secs(20))
        .await
        .expect("the Worker reports the cancellation answer");
    assert_eq!(cancelled["payload"]["state"], "confirmed", "{cancelled}");
    assert_eq!(cancelled["payload"]["taskId"], "DKHV42K6B86VYZFV");

    // No ACK reached the Worker: the same immutable answer retries on the live session.
    let retry = wait_for_frame(&mut hub, "task.cancelled", Duration::from_secs(5))
        .await
        .expect("pending answer retried without reconnect");
    assert_eq!(cancelled["payload"], retry["payload"]);

    // An accepted ACK retires the pending answer; no further retry follows.
    hub.send_frame(support::cancelled_ack("DKHV42K6B86VYZFV", true));
    let settled = eventually(
        || {
            support::stored_record(&home, "DKHV42K6B86VYZFV")
                .is_some_and(|record| record.cancel.is_some_and(|cancel| cancel.acked))
        },
        Duration::from_secs(5),
    )
    .await;
    assert!(settled, "an acknowledged cancellation is recorded");
    assert!(
        wait_for_frame(&mut hub, "task.cancelled", Duration::from_millis(2_500))
            .await
            .is_none(),
        "an acknowledged cancellation is not retried"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_authoritatively_declined_cancel_retires_without_retrying() {
    // Cancel racing Finish/Failed makes the Hub authoritatively decline the answer
    // (`recorded: false`). The pending answer must retire instead of looping every two seconds.
    let mut hub = support::start_with_failing_finish().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("DKHV42K6B86VYZFV"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&home, "DKHV42K6B86VYZFV").await;

    hub.send_frame(hub.cancel_frame("DKHV42K6B86VYZFV"));
    let cancelled = wait_for_frame(&mut hub, "task.cancelled", Duration::from_secs(20))
        .await
        .expect("the Worker reports the cancellation answer");
    assert_eq!(cancelled["payload"]["state"], "confirmed", "{cancelled}");

    hub.send_frame(support::cancelled_ack("DKHV42K6B86VYZFV", false));
    let retired = eventually(
        || {
            support::stored_record(&home, "DKHV42K6B86VYZFV")
                .is_some_and(|record| record.cancel.is_some_and(|cancel| cancel.acked))
        },
        Duration::from_secs(5),
    )
    .await;
    assert!(
        retired,
        "an authoritative decline retires the pending cancellation answer"
    );
    assert!(
        wait_for_frame(&mut hub, "task.cancelled", Duration::from_millis(2_500))
            .await
            .is_none(),
        "an authoritatively declined answer must not retry forever"
    );

    support::stop_worker(worker, shutdown).await;
}

/// A record written by a previous Worker whose process group is gone is recovered as
/// "handling ended": the restarted Worker posts a Finish and frees the Slot.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_reports_finish_for_a_gone_group() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    // Seed a Task record whose executionRef names an already-dead group on this boot.
    seed_record(
        &home,
        "SA1RAF6KZMGAC1XC",
        "slot-1",
        &far_past_gone_ref(),
        /*finish=*/ false,
    )
    .await;

    let (worker, shutdown) = support::spawn_configured(&home);

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(
        hello["payload"]["retainedTaskIds"],
        serde_json::json!(["SA1RAF6KZMGAC1XC"]),
        "the retained non-terminal Task is listed so the Hub can replay cancels"
    );
    hub.send_frame(support::welcome_frame());

    let finish = wait_for_report(
        &mut hub,
        Duration::from_secs(8),
        |report| matches!(report, Report::Lifecycle { event: protocol::LifecycleEvent::Finish, task_id, .. } if task_id == "SA1RAF6KZMGAC1XC"),
    )
    .await;
    assert!(finish.is_some(), "a gone group is reported as finished");
    assert!(
        eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the recovered Slot frees after the Finish is acknowledged",
    );

    support::stop_worker(worker, shutdown).await;
}

/// An unprovable `executionRef` is never signalled and never fabricates a terminal report.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_leaves_an_unprovable_group_occupied() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    seed_record(
        &home,
        "GRRCC7P34AM59F7W",
        "slot-1",
        "exec_opaque_ref",
        false,
    )
    .await;

    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;

    // No Finish is fabricated for an execution the Worker cannot prove ended.
    let finish = wait_for_report(&mut hub, Duration::from_secs(2), |report| {
        matches!(
            report,
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            }
        )
    })
    .await;
    assert!(finish.is_none(), "no Finish for an unprovable execution");
    assert_eq!(
        support::occupied_slots(&home),
        vec![SlotId::new("slot-1")],
        "an unprovable Slot stays occupied",
    );

    support::stop_worker(worker, shutdown).await;
}

/// Write a `task.json` under the Task directory as a previous Worker would have left it.
async fn seed_record(
    home: &MyrletHome,
    task_id: &str,
    slot: &str,
    execution_ref: &str,
    finish: bool,
) {
    seed_record_for_kind(
        home,
        task_id,
        slot,
        execution_ref,
        finish,
        ExecutorKind::Process,
    )
    .await;
}

async fn seed_record_for_kind(
    home: &MyrletHome,
    task_id: &str,
    slot: &str,
    execution_ref: &str,
    finish: bool,
    kind: ExecutorKind,
) {
    let tasks_dir = home.worker_tasks_dir();
    ensure_private_dir(&tasks_dir).expect("tasks dir");
    let dir = tasks_dir.join(task_id);
    ensure_private_dir(&dir).expect("task dir");
    let mut record = LocalTaskRecord::new(
        TaskId::new(task_id).unwrap(),
        SlotId::new(slot),
        kind,
        dir.clone(),
    );
    record.execution_ref = Some(protocol::ExecutionRef::new(execution_ref));
    if finish {
        record.mark_finish_pending();
    }
    let store = TaskStore::open(tasks_dir).expect("store");
    store.register_if_absent(record).expect("seed record");
}

/// An `executionRef` that cannot name a live execution on this boot: an unmistakably other
/// boot ID makes `probe_identity` report `Gone` without touching any process table entry.
fn far_past_gone_ref() -> String {
    "pg:00000000-0000-0000-0000-000000000000:4000000:1".to_owned()
}

fn recovery_group() -> tokio::process::Child {
    tokio::process::Command::new("sleep")
        .arg("60")
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .expect("spawn a process that outlives recovery")
}

/// A recorded execution whose identity cannot be proven is never signalled; only a later
/// observation that the group is gone frees the Slot and posts Finish
/// (`worker-protocol.md#restart-recovery`, `#slot-release`).
///
/// The recorded group is one this test starts itself and whose real leader start time is
/// replaced, so `probe_identity` answers `Unprovable` while it runs and `Gone` once it ends.
/// The fake Worker never claims anything, so the record is the only thing in the store.
#[tokio::test(flavor = "multi_thread")]
async fn an_unprovable_then_gone_group_frees_its_slot_and_finishes() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 60"]));

    // Its own process group: a child that merely inherits the test's group has no group of
    // its own, so the probe would answer `Gone` (no such group) instead of `Unprovable`.
    let mut child = recovery_group();
    let pgid = child.id().expect("live child");
    let mut identity = execution::ProcessIdentity::capture(pgid).expect("capture identity");
    identity.leader_start = "mismatched-start-time".to_owned();
    seed_record(
        &home,
        "8P49YYC9M3NRRYPK",
        "slot-1",
        &identity.encode(),
        false,
    )
    .await;

    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;

    // Observe the live group across multiple probe intervals before killing it.
    let early_finish = wait_for_report(&mut hub, Duration::from_millis(1200), |report| {
        matches!(
            report,
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            }
        )
    })
    .await;
    assert!(early_finish.is_none(), "no Finish while the group is live");
    assert!(child.try_wait().expect("probe leader").is_none());
    assert_eq!(
        support::occupied_slots(&home),
        vec![SlotId::new("slot-1")],
        "an unprovable Slot stays occupied while its group runs"
    );

    // SAFETY: `kill` takes two integers; a negative pid targets the recorded group.
    unsafe {
        libc::kill(-(pgid as i32), libc::SIGKILL);
    }
    child.wait().await.expect("reap recovery group leader");

    let finish = wait_for_report(
        &mut hub,
        Duration::from_secs(10),
        |report| matches!(report, Report::Lifecycle { event: protocol::LifecycleEvent::Finish, task_id, .. } if task_id == "8P49YYC9M3NRRYPK"),
    )
    .await;
    assert!(
        finish.is_some(),
        "an observed-gone group reports Finish even though recovery could not prove it"
    );
    assert!(
        eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the Slot is freed once the group is observed gone"
    );

    support::stop_worker(worker, shutdown).await;
}

/// A slow native open can emit Harness stdout before it reports failure. No Activity may be
/// uploaded until submission succeeds.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_failed_submission_never_uploads_activity() {
    const TASK: &str = "H7K3M9Q2R5T8W6NX";
    let mut hub = support::start_with_claude_executor().await;
    let adapter = Arc::new(SlowFailedHarness {
        event: format!(
            "{}\n",
            serde_json::json!({
                "type": "assistant",
                "message": { "content": [ { "type": "text", "text": "opening" } ] },
                "parent_tool_use_id": null
            })
        ),
        written: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let running = support::boot_with_adapter(
        &hub,
        &support::claude_yaml(&hub.url, 1, "/bin/sh"),
        ExecutorKind::Claude,
        adapter.clone(),
    );

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    tokio::time::timeout(Duration::from_secs(5), adapter.written.notified())
        .await
        .expect("native evidence written during submit");
    // Observe a full upload window while submission is still pending.
    let early = wait_for_report(&mut hub, Duration::from_millis(1500), |report| {
        matches!(report, Report::Activity { .. } | Report::Lifecycle { .. })
    })
    .await;
    adapter.release.notify_one();
    assert!(
        early.is_none(),
        "no Activity or lifecycle before submit returns"
    );
    let mut saw_activity = false;
    let mut saw_terminated = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let finished = loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break false;
        }
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Activity { .. }) => saw_activity = true,
            Ok(Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Terminated { .. },
                ..
            }) if task_id == TASK => saw_terminated = true,
            Ok(Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            }) if task_id == TASK => break true,
            Ok(_) => {}
            Err(_) => break false,
        }
    };
    assert!(
        finished,
        "a slow failed submission converges through Finish"
    );
    assert!(
        saw_terminated,
        "a failed submission reports terminated before Finish"
    );
    saw_activity |= hub.saw_activity();
    assert!(
        !saw_activity,
        "Activity must not be uploaded before submission succeeds"
    );
    assert!(
        eventually(
            || support::occupied_slots(&running.home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the failed Slot is released"
    );

    running.stop().await;
}

/// A successful submit keeps its Activity timeline even when persisting the execution
/// identity fails afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn activity_from_a_successful_submit_survives_an_identity_write_failure() {
    const TASK: &str = "T4DYT6W8J2N5Q7R9";
    let mut hub = support::start_with_claude_executor().await;
    let adapter = IdentityWriteFailingHarness::new(format!(
        "{}\n",
        serde_json::json!({
            "type": "assistant",
            "message": { "content": [ { "type": "text", "text": "submitted work" } ] },
            "parent_tool_use_id": null
        })
    ));
    let running = support::boot_with_adapter(
        &hub,
        &support::claude_yaml(&hub.url, 1, "/bin/sh"),
        ExecutorKind::Claude,
        adapter.clone(),
    );
    let restore = RestorePrivateDir(running.home.worker_tasks_dir().join(TASK));

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&running.home, TASK).await;
    let activity = wait_for_report(&mut hub, Duration::from_secs(8), |report| {
        matches!(report, Report::Activity { .. })
    })
    .await;
    assert!(
        activity.is_some(),
        "Activity from the running Harness must not be dropped when the identity write fails"
    );

    // The on-disk identity write failed; the directory is still widened so the record stayed
    // at its registered state without execution_ref or started_at_ms.
    let raw = std::fs::read(running.home.worker_tasks_dir().join(TASK).join("task.json"))
        .expect("task record");
    let record: LocalTaskRecord = serde_json::from_slice(&raw).expect("record json");
    assert!(
        record.execution_ref.is_none() && record.started_at_ms.is_none(),
        "identity persistence must have failed before the Activity assertion: {record:?}"
    );

    restore.restore();
    adapter.finish(TaskId::new(TASK).unwrap()).await;
    let finish = wait_for_report(&mut hub, Duration::from_secs(8), |report| {
        matches!(
            report,
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                task_id,
                ..
            } if task_id == TASK
        )
    })
    .await;
    assert!(finish.is_some(), "the corrected Task converges Finish");
    assert!(
        eventually(
            || support::occupied_slots(&running.home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the Slot is released after Finish"
    );
    running.stop().await;
}

/// The shim exited without a ready line. Its exit is not proof that no Harness launched.
#[tokio::test(flavor = "multi_thread")]
async fn lost_shim_ready_keeps_the_registered_slot_uncertain() {
    use execution::{shim::ShimProgram, HarnessCliAdapter, HarnessKind};

    const TASK: &str = "QFQRDA5W964XHN5D";
    let mut hub = support::start_with_claude_executor().await;
    let running = support::boot_with_adapter(
        &hub,
        &support::claude_yaml(&hub.url, 1, "/bin/sh"),
        ExecutorKind::Claude,
        Arc::new(HarnessCliAdapter::with_args_and_shim(
            HarnessKind::Claude,
            Some("/bin/sh".into()),
            Vec::new(),
            ShimProgram::Binary("/bin/true".into()),
        )),
    );
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&running.home, TASK).await;

    // Cancel waits for admission to finish, so we're observing the post-handshake state.
    hub.send_frame(hub.cancel_frame(TASK));
    let answer = wait_for_frame(&mut hub, "task.cancelled", Duration::from_secs(5))
        .await
        .expect("cancel answer");
    assert_eq!(answer["payload"]["state"], "uncertain");
    let record = support::stored_record(&running.home, TASK).unwrap();
    assert!(record.execution_ref.is_none());
    assert!(record.submit_error.is_none());
    assert!(record.lifecycle.head().is_none());
    assert!(record.finish.is_none());
    assert!(!record.group_observed_gone);
    assert_eq!(
        support::occupied_slots(&running.home),
        [SlotId::new("slot-1")]
    );
    running.stop().await;
}

/// A post-registration `submit()` failure does not strand the Task: the Worker records the
/// start failure, reports a zero-round terminated diagnostic before Finish, releases the
/// Slot, and never uploads a fabricated Activity `seq 0`.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_submission_reports_terminated_without_activity() {
    // The Hub resolves `claude`; the configured binary does not exist, so spawn fails
    // after the Task is durably registered.
    let mut hub = support::start_with_claude_executor().await;
    let (_directory, home) = temp_home();
    let missing = home.worker_dir().join("no-such-harness");
    write_config(
        &home,
        &support::claude_yaml(&hub.url, 1, missing.to_str().unwrap()),
    );
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("QFQRDA5W964XHN5D"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&home, "QFQRDA5W964XHN5D").await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut diagnostic = None;
    let mut finished = false;
    while tokio::time::Instant::now() < deadline && !finished {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Lifecycle {
                task_id,
                event:
                    protocol::LifecycleEvent::Terminated {
                        diagnostic: reported,
                    },
                ..
            }) if task_id == "QFQRDA5W964XHN5D" => diagnostic = Some(reported),
            Ok(Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            }) if task_id == "QFQRDA5W964XHN5D" => finished = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(finished, "the start failure converges as Finish");
    let diagnostic = diagnostic.expect("a zero-round terminated report precedes Finish");
    assert!(
        diagnostic.contains("no-such-harness") || diagnostic.contains("spawn"),
        "the termination diagnostic names the spawn failure: {diagnostic}"
    );
    assert!(diagnostic.len() <= protocol::MAX_FAILURE_DIAGNOSTIC_BYTES);

    // No Harness ever ran, so nothing is uploaded as Activity `seq 0`.
    assert!(
        !hub.saw_activity(),
        "a start failure must not fabricate an Activity timeline"
    );

    // The Slot is released once the start failure is observed gone (before the Finish is
    // acknowledged), and the local record converges once the Hub acknowledges it.
    assert!(
        eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the Slot of a failed submission is released"
    );
    let acknowledged = eventually(
        || {
            TaskStore::open(home.worker_tasks_dir())
                .ok()
                .and_then(|store| store.get(&TaskId::new("QFQRDA5W964XHN5D").unwrap()))
                .is_some_and(|record| record.finish_acked())
        },
        Duration::from_secs(5),
    )
    .await;
    assert!(acknowledged, "the Finish was acknowledged");
    let record = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("QFQRDA5W964XHN5D").unwrap())
        .expect("registered Task");
    assert!(record.finish_acked(), "the Finish was acknowledged");
    assert!(
        record
            .submit_error
            .as_deref()
            .is_some_and(|error| error.contains("no-such-harness") || error.contains("spawn")),
        "the local record keeps the start-failure observation: {:?}",
        record.submit_error
    );
    assert!(
        record.execution_ref.is_none(),
        "a failed submission records no execution to re-adopt"
    );

    support::stop_worker(worker, shutdown).await;
}

/// A Harness binary that starts but exits nonzero before Round 1 opens reports a zero-round
/// `terminated` with the bounded stderr head instead of a normal Finish.
#[tokio::test(flavor = "multi_thread")]
async fn a_zero_round_nonzero_exit_reports_terminated_with_bounded_stderr() {
    const TASK: &str = "M3N4P5Q6R7S8T9V2";
    let mut hub = support::start_with_claude_executor().await;
    let (directory, home) = temp_home();
    let script = support::write_script(
        directory.path(),
        "claude-exits-before-round",
        "#!/bin/sh\n\
printf 'fatal: node: command not found\\n' >&2\n\
i=0\n\
while [ \"$i\" -lt 400 ]; do printf '0123456789abcdef' >&2; i=$((i + 1)); done\n\
exit 7\n",
    );
    write_config(
        &home,
        &support::claude_yaml(&hub.url, 1, script.to_str().unwrap()),
    );
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut diagnostic = None;
    let mut finished = false;
    let mut saw_round = false;
    while tokio::time::Instant::now() < deadline && !finished {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Lifecycle {
                task_id,
                event:
                    protocol::LifecycleEvent::Terminated {
                        diagnostic: reported,
                    },
                ..
            }) if task_id == TASK => diagnostic = Some(reported),
            Ok(Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            }) if task_id == TASK => finished = true,
            Ok(Report::Lifecycle {
                task_id,
                event:
                    protocol::LifecycleEvent::Begin { .. } | protocol::LifecycleEvent::Settle { .. },
                ..
            }) if task_id == TASK => saw_round = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(finished, "the failed launch converges Finish");
    assert!(
        !saw_round,
        "a zero-round launch failure opens and settles no Round"
    );
    let diagnostic = diagnostic.expect("terminated precedes Finish");
    assert!(
        diagnostic.starts_with("fatal: node: command not found"),
        "stderr head is the readable diagnostic: {diagnostic}"
    );
    assert!(
        diagnostic.len() <= protocol::MAX_FAILURE_DIAGNOSTIC_BYTES,
        "diagnostic is bounded to 2 KiB: {} bytes",
        diagnostic.len()
    );
    assert!(!hub.saw_activity(), "a failed launch uploads no Activity");
    assert!(
        eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the failed Slot is released"
    );
    support::stop_worker(worker, shutdown).await;
}

/// A Harness that accepted the startup prompt but exited abnormally before producing any
/// native execution evidence is still a zero-round failure: it uploads neither Activity nor
/// a raw archive, even after Finish is acknowledged.
#[tokio::test(flavor = "multi_thread")]
async fn a_started_zero_round_abnormal_exit_uploads_no_activity_or_archive() {
    const TASK: &str = "N4P5Q6R7S8T9V2W3";
    let mut hub = support::start_with_claude_executor().await;
    let (directory, home) = temp_home();
    let marker = directory.path().join("release");
    let script = support::write_script(
        directory.path(),
        "claude-exits-before-evidence",
        &format!(
            r#"#!/bin/sh
IFS= read -r line || true
{}
printf 'fatal: exited before execution evidence\n' >&2
exit 7
"#,
            wait_for_release(&marker)
        ),
    );
    write_config(
        &home,
        &support::claude_yaml(&hub.url, 1, script.to_str().unwrap()),
    );
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    release_started_task(&home, TASK, &marker).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    let mut diagnostic = None;
    let mut finished = false;
    let mut saw_activity = false;
    let mut saw_archive = false;
    let mut saw_round = false;
    while !finished && tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Lifecycle {
                task_id,
                event:
                    protocol::LifecycleEvent::Terminated {
                        diagnostic: reported,
                    },
                ..
            }) if task_id == TASK => diagnostic = Some(reported),
            Ok(Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            }) if task_id == TASK => finished = true,
            Ok(Report::Lifecycle {
                task_id,
                event:
                    protocol::LifecycleEvent::Begin { .. } | protocol::LifecycleEvent::Settle { .. },
                ..
            }) if task_id == TASK => saw_round = true,
            Ok(Report::Activity { .. }) => saw_activity = true,
            Ok(Report::Archive { .. }) => saw_archive = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(
        finished,
        "the abnormal zero-round execution converges Finish"
    );
    assert!(
        !saw_round,
        "an execution with no native evidence opens no Round"
    );
    let diagnostic = diagnostic.expect("the abnormal exit reports zero-round terminated");
    assert!(
        diagnostic.contains("exited before execution evidence"),
        "the zero-round diagnostic keeps the stderr observation: {diagnostic}"
    );

    // Archive delivery has its own 3-second loop after Finish. Keep recording requests for
    // longer than one interval so an archive or late Activity upload cannot escape the test.
    let quiet = tokio::time::Instant::now() + Duration::from_millis(3_500);
    while tokio::time::Instant::now() < quiet {
        let remaining = quiet.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Activity { .. }) => saw_activity = true,
            Ok(Report::Archive { .. }) => saw_archive = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(
        !saw_activity,
        "no Activity request is posted for an abnormal zero-round execution"
    );
    assert!(
        !saw_archive && hub.archive_attempts() == 0,
        "no raw archive request is posted for an abnormal zero-round execution"
    );

    support::stop_worker(worker, shutdown).await;
}

/// The Hub commits `codex`, but the claim-time snapshot advertised only `claude`. Admission
/// must not launch the other configured adapter: it registers the committed Task, records the
/// start failure, and converges through the ordinary Finish path with no Activity.
#[tokio::test(flavor = "multi_thread")]
async fn a_committed_kind_absent_from_the_snapshot_never_launches_another_adapter() {
    let mut hub = support::start_with_held_codex_claim().await;
    let (directory, home) = temp_home();
    let claude_marker = directory.path().join("claude-ran");
    let fake_claude = support::write_script(
        directory.path(),
        "claude",
        &format!(
            "#!/bin/sh\n: > '{}'\nexec sleep 5\n",
            claude_marker.display()
        ),
    );
    write_config(
        &home,
        &support::claude_yaml(&hub.url, 1, fake_claude.to_str().unwrap()),
    );
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("N4QN64VB1EJ3TVSE"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // The claim snapshot advertises only `claude`; the Hub then commits `codex`.
    hub.release_claim();

    let terminated = wait_for_report(
        &mut hub,
        Duration::from_secs(8),
        |report| matches!(report, Report::Lifecycle { event: protocol::LifecycleEvent::Terminated { .. }, task_id, .. } if task_id == "N4QN64VB1EJ3TVSE"),
    )
    .await;
    let Some(Report::Lifecycle {
        event: protocol::LifecycleEvent::Terminated { diagnostic },
        ..
    }) = terminated
    else {
        panic!("the start failure reports terminated");
    };
    assert!(
        diagnostic.contains("not advertised"),
        "the diagnostic names the missing adapter snapshot: {diagnostic}"
    );
    let finish = wait_for_report(
        &mut hub,
        Duration::from_secs(8),
        |report| matches!(report, Report::Lifecycle { event: protocol::LifecycleEvent::Finish, task_id, .. } if task_id == "N4QN64VB1EJ3TVSE"),
    )
    .await;
    assert!(finish.is_some(), "the start failure converges as Finish");
    assert!(
        !claude_marker.exists(),
        "a kind absent from the snapshot must never launch another adapter"
    );
    assert!(
        !hub.saw_activity(),
        "a start failure must not fabricate an Activity timeline"
    );
    assert!(
        eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the failed Slot is released"
    );

    let record = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("N4QN64VB1EJ3TVSE").unwrap())
        .expect("registered Task");
    assert_eq!(record.executor_kind, ExecutorKind::Codex);
    assert!(
        record
            .submit_error
            .as_deref()
            .is_some_and(|error| error.contains("not advertised")),
        "the local record keeps the start-failure observation: {:?}",
        record.submit_error
    );
    assert!(record.execution_ref.is_none());

    support::stop_worker(worker, shutdown).await;
}

/// Force the Slot probe to run before the Runner exit callback: a normal exit 0, nonzero
/// exit, and timeout must each be finalized by the authoritative callback, not the probe.
#[tokio::test(flavor = "multi_thread")]
async fn slot_probe_waits_for_the_authoritative_runner_exit_classification() {
    let cases = [
        (
            "N5P6Q7R8S9T2V3W4",
            protocol::RoundEndReason::Terminated,
            Some(true),
            false,
        ),
        (
            "X5Y6Z7A8B9C2D3E4",
            protocol::RoundEndReason::Terminated,
            Some(false),
            true,
        ),
        (
            "F5G6H7J8K9M2N3P4",
            protocol::RoundEndReason::Timeout,
            None,
            false,
        ),
    ];
    for (task, reason, exit_success, expect_terminated) in cases {
        let mut hub = support::start_with_claude_executor().await;
        let adapter = HoldingExitHarness::new();
        let running = support::boot_with_adapter(
            &hub,
            &support::claude_yaml(&hub.url, 1, "/bin/true"),
            ExecutorKind::Claude,
            adapter.clone(),
        );
        hub.complete_handshake().await;
        hub.send_frame(support::wakeup_frame(task));
        assert!(matches!(hub.next_report().await, Report::Claim { .. }));
        wait_for_task(&running.home, task).await;
        assert!(
            eventually(
                || support::stored_record(&running.home, task)
                    .is_some_and(|record| record.execution_ref.is_some()),
                Duration::from_secs(5)
            )
            .await,
            "the execution identity is recorded before the probe window"
        );

        // Longer than two Slot-probe intervals: the reference already probes Gone, so the
        // old probe path would have finalized before the callback below.
        let quiet_until = tokio::time::Instant::now() + Duration::from_millis(1300);
        loop {
            let remaining = quiet_until.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, hub.next_report()).await {
                Ok(Report::Lifecycle { task_id, event, .. }) if task_id == task => {
                    panic!("the Slot probe preempted the exit callback with {event:?}")
                }
                Ok(_) => continue,
                Err(_) => break,
            }
        }

        adapter
            .finish(TaskId::new(task).unwrap(), reason, exit_success)
            .await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        let mut diagnostic = None;
        let mut finished = false;
        while tokio::time::Instant::now() < deadline && !finished {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, hub.next_report()).await {
                Ok(Report::Lifecycle {
                    task_id,
                    event:
                        protocol::LifecycleEvent::Terminated {
                            diagnostic: reported,
                        },
                    ..
                }) if task_id == task => diagnostic = Some(reported),
                Ok(Report::Lifecycle {
                    task_id,
                    event: protocol::LifecycleEvent::Finish,
                    ..
                }) if task_id == task => finished = true,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(finished, "{task}: the authoritative exit converges Finish");
        assert_eq!(
            diagnostic.is_some(),
            expect_terminated,
            "{task}: terminated diagnostic presence"
        );
        if let Some(diagnostic) = diagnostic {
            assert!(
                diagnostic.contains("exited abnormally before Round 1 started"),
                "{task}: {diagnostic}"
            );
        }
        running.stop().await;
    }
}

/// The spawn hook persists `execution_ref` before `adapter.submit` returns Ok. While submit
/// is still pending the execution is already Runner-managed: a Slot probe must not preempt
/// the eventual exit callback with `Terminated`/`None`, even if the group already probes gone.
#[tokio::test(flavor = "multi_thread")]
async fn slot_probe_does_not_preempt_a_persisted_spawn_before_submit_returns() {
    const TASK: &str = "S4T5V6W7X8Y9Z2A3";
    let mut hub = support::start_with_claude_executor().await;
    let adapter = SpawnAndHoldHarness::new();
    let running = support::boot_with_adapter(
        &hub,
        &support::claude_yaml(&hub.url, 1, "/bin/true"),
        ExecutorKind::Claude,
        adapter.clone(),
    );
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    tokio::time::timeout(Duration::from_secs(5), adapter.spawned.notified())
        .await
        .expect("the adapter reached the spawn hook");
    assert!(
        support::stored_record(&running.home, TASK)
            .is_some_and(|record| record.execution_ref.is_some()),
        "the execution reference is durable before submit returns"
    );

    // Hold across more than two Slot-probe intervals. The recorded reference already probes
    // Gone, so without Runner ownership the probe would record Terminated/None and Finish.
    let quiet_until = tokio::time::Instant::now() + Duration::from_millis(1700);
    loop {
        let remaining = quiet_until.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Lifecycle { task_id, event, .. }) if task_id == TASK => {
                panic!("the Slot probe preempted the pending managed Runner: {event:?}")
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    let record = support::stored_record(&running.home, TASK).expect("task record");
    assert!(
        !record.group_observed_gone && !record.finish_pending(),
        "the probe must not settle the execution while submit still owns it: {record:?}"
    );

    adapter.release.notify_one();
    adapter
        .finish(
            TaskId::new(TASK).unwrap(),
            protocol::RoundEndReason::Terminated,
            Some(false),
        )
        .await;
    let terminated = wait_for_report(&mut hub, Duration::from_secs(8), |report| {
        matches!(
            report,
            Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Terminated { .. },
                ..
            } if task_id == TASK
        )
    })
    .await;
    assert!(
        terminated.is_some(),
        "the authoritative runner failure classification is reported"
    );
    let finish = wait_for_report(&mut hub, Duration::from_secs(8), |report| {
        matches!(
            report,
            Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            } if task_id == TASK
        )
    })
    .await;
    assert!(finish.is_some(), "the authoritative exit converges Finish");
    running.stop().await;
}

/// Recovery of a zero-round Harness whose group disappeared has no exit classification; it
/// preserves the unknown status and finishes without fabricating a `terminated` failure.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_of_a_zero_round_harness_preserves_unknown_exit_status() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    seed_record_for_kind(
        &home,
        "W6X7Y8Z9A2B3C4D5",
        "slot-1",
        &far_past_gone_ref(),
        false,
        ExecutorKind::Claude,
    )
    .await;

    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut finished = false;
    let mut saw_terminated = false;
    while tokio::time::Instant::now() < deadline && !finished {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Terminated { .. },
                ..
            }) if task_id == "W6X7Y8Z9A2B3C4D5" => saw_terminated = true,
            Ok(Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            }) if task_id == "W6X7Y8Z9A2B3C4D5" => finished = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(finished, "a gone zero-round Harness converges Finish");
    assert!(
        !saw_terminated,
        "recovery must not invent terminated from an unknown exit status"
    );
    support::stop_worker(worker, shutdown).await;
}

async fn assert_handshake_end(
    kind: ExecutorKind,
    script: &str,
    timeout_seconds: Option<u64>,
    expect_terminated: bool,
) {
    const TASK: &str = "P7Q8R9S2T3V4W5X6";
    let mut hub = support::start_with_claim_fixture(
        kind,
        support::ClaimFixture {
            timeout_seconds,
            ..support::ClaimFixture::default()
        },
    )
    .await;
    let (directory, home) = temp_home();
    let program = support::write_script(directory.path(), "fake-harness", script);
    let yaml = format!(
        "hub: {}\nslots: 1\nexecutors:\n  - kind: {}\n    path: {}\n",
        hub.url,
        kind.as_str(),
        program.display()
    );
    write_config(&home, &yaml);
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    let mut diagnostic = None;
    let mut finished = false;
    while tokio::time::Instant::now() < deadline && !finished {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Lifecycle {
                task_id,
                event:
                    protocol::LifecycleEvent::Terminated {
                        diagnostic: reported,
                    },
                ..
            }) if task_id == TASK => diagnostic = Some(reported),
            Ok(Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            }) if task_id == TASK => finished = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(
        finished,
        "{}: the started process converges Finish",
        kind.as_str()
    );
    assert_eq!(
        diagnostic.is_some(),
        expect_terminated,
        "{}: terminated diagnostic presence",
        kind.as_str()
    );
    if let Some(diagnostic) = diagnostic {
        assert!(
            diagnostic.contains("fatal: handshake exit"),
            "{}: stderr diagnostic: {diagnostic}",
            kind.as_str()
        );
    }
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_and_acp_handshake_clean_exit_finishes_without_terminated() {
    for kind in [ExecutorKind::Codex, ExecutorKind::Acp] {
        assert_handshake_end(
            kind,
            "#!/bin/sh\nIFS= read -r line || true\nexit 0\n",
            None,
            false,
        )
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_and_acp_handshake_nonzero_exit_reports_terminated() {
    for kind in [ExecutorKind::Codex, ExecutorKind::Acp] {
        assert_handshake_end(
            kind,
            "#!/bin/sh\nIFS= read -r line || true\nprintf 'fatal: handshake exit\\n' >&2\nexit 7\n",
            None,
            true,
        )
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_and_acp_handshake_timeout_finishes_without_terminated() {
    for kind in [ExecutorKind::Codex, ExecutorKind::Acp] {
        assert_handshake_end(
            kind,
            "#!/bin/sh\nIFS= read -r line || true\nexec sleep 60\n",
            Some(1),
            false,
        )
        .await;
    }
}

/// An explicit native Session-open rejection (unsupported ACP protocolVersion) is a
/// zero-round `terminated` launch failure, not a normal `Finish` that would mark it finished.
#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_native_session_open_reports_terminated_without_activity() {
    const TASK: &str = "Z7Y6X5W4V3T2S1R9";
    let mut hub =
        support::start_with_claim_fixture(ExecutorKind::Acp, support::ClaimFixture::default())
            .await;
    let (directory, home) = temp_home();
    let program = support::write_script(
        directory.path(),
        "rejecting-acp",
        "#!/bin/sh\n\
IFS= read -r line || true\n\
printf '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":2}}\\n'\n\
sleep 5\n",
    );
    let yaml = format!(
        "hub: {}\nslots: 1\nexecutors:\n  - kind: acp\n    path: {}\n",
        hub.url,
        program.display()
    );
    write_config(&home, &yaml);
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    let mut diagnostic = None;
    let mut finished = false;
    let mut saw_round = false;
    while tokio::time::Instant::now() < deadline && !finished {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Lifecycle {
                task_id,
                event:
                    protocol::LifecycleEvent::Terminated {
                        diagnostic: reported,
                    },
                ..
            }) if task_id == TASK => diagnostic = Some(reported),
            Ok(Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            }) if task_id == TASK => finished = true,
            Ok(Report::Lifecycle { task_id, event, .. }) if task_id == TASK => {
                if matches!(
                    event,
                    protocol::LifecycleEvent::Begin { .. }
                        | protocol::LifecycleEvent::Settle { .. }
                ) {
                    saw_round = true;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(finished, "the rejected open converges through Finish");
    assert!(!saw_round, "a zero-round open failure opens no Round");
    let diagnostic = diagnostic.expect("a zero-round terminated report precedes Finish");
    assert!(
        diagnostic.contains("protocolVersion"),
        "diagnostic names the rejection: {diagnostic}"
    );
    assert!(!hub.saw_activity(), "a failed open uploads no Activity");
    assert!(
        eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the failed Slot is released"
    );
    support::stop_worker(worker, shutdown).await;
}

/// Restart recovery still ends a proven live interactive execution when its named ACP
/// Executor alias was removed/renamed from worker.yaml before the restart.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_ends_a_live_execution_with_a_missing_executor_alias() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 60"]));

    let mut child = recovery_group();
    let pgid = child.id().expect("live child");
    let reaper = tokio::spawn(async move { child.wait().await });
    let identity = execution::ProcessIdentity::capture(pgid).expect("capture identity");
    let tasks_dir = home.worker_tasks_dir();
    ensure_private_dir(&tasks_dir).expect("tasks dir");
    let task_id = TaskId::new("M1N2B3V4C5X6Z7A8").unwrap();
    let task_dir = tasks_dir.join(task_id.as_str());
    ensure_private_dir(&task_dir).expect("task dir");
    let mut record = LocalTaskRecord::new(
        task_id.clone(),
        SlotId::new("slot-1"),
        ExecutorKind::Acp,
        task_dir,
    );
    record.executor_name = Some("dsh".into());
    record.execution_ref = Some(protocol::ExecutionRef::new(identity.encode()));
    TaskStore::open(tasks_dir)
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");

    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    let finish = wait_for_report(
        &mut hub,
        Duration::from_secs(12),
        |report| matches!(report, Report::Lifecycle { event: protocol::LifecycleEvent::Finish, task_id, .. } if *task_id == "M1N2B3V4C5X6Z7A8"),
    )
    .await;
    assert!(
        finish.is_some(),
        "recovery must end the live execution even when its Executor alias is gone"
    );
    tokio::time::timeout(Duration::from_secs(5), reaper)
        .await
        .expect("group leader exited")
        .expect("reaper joined")
        .expect("reaped leader");
    assert!(
        eventually(
            || !support::process_alive(i32::try_from(pgid).unwrap()),
            Duration::from_secs(5)
        )
        .await,
        "the re-adopted process group is terminated"
    );
    assert!(
        eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the recovered Slot is freed after Finish"
    );
    support::stop_worker(worker, shutdown).await;
}

/// An adapter standing in for a rejected native Session open whose cancellation could not be
/// confirmed. It falls back to tracking the execution and holds the exit callback; the Worker
/// must keep the Slot occupied with no Finish until the watcher proves the group gone.
struct UnconfirmedOpenHarness {
    execution_ref: ExecutionRef,
    exits: std::sync::Mutex<Option<Sender<HandlingEnded>>>,
}

impl UnconfirmedOpenHarness {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            execution_ref: ExecutionRef::new("exec_unconfirmed_open"),
            exits: std::sync::Mutex::new(None),
        })
    }

    async fn finish(&self, task_id: TaskId) {
        let sender = self
            .exits
            .lock()
            .unwrap()
            .take()
            .expect("submission stored the exit channel");
        sender
            .send(HandlingEnded {
                reason: protocol::RoundEndReason::Terminated,
                exit_success: Some(false),
                task_id,
                execution_ref: self.execution_ref.clone(),
                group_gone: true,
            })
            .await
            .expect("end of handling sent");
    }
}

#[async_trait]
impl ExecutorAdapter for UnconfirmedOpenHarness {
    async fn submit(
        &self,
        _req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        *self.exits.lock().unwrap() = Some(on_exit);
        Ok(self.execution_ref.clone())
    }

    async fn cancel(&self, _execution_ref: &ExecutionRef) -> CancelState {
        CancelState::Uncertain
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unconfirmed_open_failure_keeps_the_slot_without_finish_until_observed_gone() {
    const TASK: &str = "K7M8N9P2Q3R4S5T6";
    let mut hub = support::start_with_claude_executor().await;
    let adapter = UnconfirmedOpenHarness::new();
    let running = support::boot_with_adapter(
        &hub,
        &support::claude_yaml(&hub.url, 1, "/bin/true"),
        ExecutorKind::Claude,
        adapter.clone(),
    );
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    assert!(
        eventually(
            || support::stored_record(&running.home, TASK)
                .is_some_and(|record| record.execution_ref.is_some()),
            Duration::from_secs(5),
        )
        .await,
        "the execution reference is recorded while the open outcome is unconfirmed"
    );

    // No Finish may be fabricated while the group has not been proven gone.
    let finish = wait_for_report(&mut hub, Duration::from_secs(2), |report| {
        matches!(
            report,
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            }
        )
    })
    .await;
    assert!(
        finish.is_none(),
        "an unconfirmed open failure must not report Finish"
    );
    assert_eq!(
        support::occupied_slots(&running.home),
        vec![SlotId::new("slot-1")],
        "the Slot stays occupied while termination is unconfirmed"
    );

    adapter.finish(TaskId::new(TASK).unwrap()).await;
    let finish = wait_for_report(&mut hub, Duration::from_secs(8), |report| {
        matches!(
            report,
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                task_id,
                ..
            } if task_id == TASK
        )
    })
    .await;
    assert!(
        finish.is_some(),
        "the observed end converges through Finish"
    );
    assert!(
        eventually(
            || support::occupied_slots(&running.home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the Slot is released once the group is observed gone"
    );
    running.stop().await;
}
