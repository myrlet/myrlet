//! Adapter lifecycle and recovery: a committed Task keeps the adapter that admitted it
//! until its handling ends, a resolved claim leaves no adapter pinned behind, and a
//! restarted Worker re-probes each recorded execution.

#![cfg(unix)]

mod support;

use std::time::Duration;

use myrlet_protocol::inventory::ExecutorKind;
use myrlet_protocol::paths::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use myrlet_protocol::{SlotId, TaskId};
use myrlet_worker::{LocalTaskRecord, TaskStore};
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use support::Report;
use tokio::sync::watch;

fn temp_home() -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    (directory, home)
}

fn write_config(home: &MyrletHome, yaml: &str) {
    write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("write config");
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

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_task_releases_its_pinned_adapter_and_slot() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 1.2"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_release"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&home, "task_release").await;

    assert!(
        eventually(|| probe.pinned_adapter_count() == 1, Duration::from_secs(5)).await,
        "a committed Task pins its adapter",
    );

    let finish = wait_for_report(&mut hub, Duration::from_secs(8), |report| {
        matches!(report, Report::Finish { .. })
    })
    .await;
    assert!(finish.is_some(), "the Task finished");
    assert!(
        eventually(|| probe.pinned_adapter_count() == 0, Duration::from_secs(5)).await,
        "a finished Task releases its pinned adapter",
    );
    assert!(
        eventually(|| probe.occupied_slots().is_empty(), Duration::from_secs(5)).await,
        "an acknowledged Finish frees the Slot",
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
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
    let fake = directory.path().join("claude");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\n: > '{}'\nexec sleep 5\n",
            claude_marker.display()
        ),
    )
    .expect("write fake claude");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    write_config(
        &home,
        &format!(
            "hub: {}\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: ['-c', ': > {}']\n  - kind: claude\n    path: {}\n",
            hub.url,
            process_marker.display(),
            fake.display()
        ),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_preferred"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&home, "task_preferred").await;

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
        .get(&TaskId::new("task_preferred"))
        .expect("registered Task");
    assert_eq!(record.executor_kind, ExecutorKind::Claude);

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_claim_drops_its_pending_adapter() {
    let mut hub = support::start_with_refused_claim().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    hub.send_frame(support::wakeup_frame("task_refused"));
    let claim = hub.next_report().await;
    assert!(
        matches!(&claim, Report::Claim { task_id, .. } if task_id == "task_refused"),
        "the claim is attempted: {claim:?}",
    );

    let registered = home.worker_tasks_dir().join("task_refused/task.json");
    assert!(
        eventually(|| probe.pinned_adapter_count() == 0, Duration::from_secs(5)).await,
        "a refused claim leaves no adapter pinned",
    );
    assert!(!registered.exists(), "a refused claim registers no Task");

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancellation_ack_releases_the_pinned_adapter_on_its_own() {
    // The Hub fails every `/finish`, so only the cancellation acknowledgement can release
    // the pinned adapter.
    let mut hub = support::start_with_failing_finish().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_cancel"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&home, "task_cancel").await;
    assert!(
        eventually(|| probe.pinned_adapter_count() == 1, Duration::from_secs(5)).await,
        "the live Task pins its adapter",
    );

    hub.send_frame(hub.cancel_frame("task_cancel"));
    let cancelled = wait_for_frame(&mut hub, "task.cancelled", Duration::from_secs(20))
        .await
        .expect("the Worker reports the cancellation answer");
    assert_eq!(cancelled["payload"]["state"], "confirmed", "{cancelled}");
    assert_eq!(cancelled["payload"]["taskId"], "task_cancel");

    assert_eq!(
        probe.pinned_adapter_count(),
        1,
        "an unacknowledged cancellation keeps the adapter",
    );

    // Keep the ACK back until the Worker has actually processed a failed Finish and
    // retried. A temporary HTTP failure does not supersede the live control socket.
    for attempt in 1..=2 {
        let posted = wait_for_report(&mut hub, Duration::from_secs(4), |report| {
            matches!(report, Report::Finish { task_id, connection_id } if task_id == "task_cancel" && connection_id.as_deref() == Some(support::CONNECTION_ID))
        }).await;
        assert!(
            posted.is_some(),
            "missing Finish attempt {attempt} on the live connection"
        );
    }
    hub.send_frame(support::cancelled_ack("task_cancel", true));
    assert!(
        eventually(|| probe.pinned_adapter_count() == 0, Duration::from_secs(5)).await,
        "an acknowledged cancellation releases the pinned adapter",
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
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
        "task_gone",
        "slot-1",
        &far_past_gone_ref(),
        /*finish_pending=*/ false,
    )
    .await;

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(
        hello["payload"]["retainedTaskIds"],
        serde_json::json!(["task_gone"]),
        "the retained non-terminal Task is listed so the Hub can replay cancels"
    );
    hub.send_frame(support::welcome_frame());

    let finish = wait_for_report(
        &mut hub,
        Duration::from_secs(8),
        |report| matches!(report, Report::Finish { task_id, .. } if task_id == "task_gone"),
    )
    .await;
    assert!(finish.is_some(), "a gone group is reported as finished");
    assert!(
        eventually(|| probe.occupied_slots().is_empty(), Duration::from_secs(5)).await,
        "the recovered Slot frees after the Finish is acknowledged",
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// An unprovable `executionRef` is never signalled and never fabricates a terminal report.
#[tokio::test(flavor = "multi_thread")]
async fn restart_recovery_leaves_an_unprovable_group_occupied() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    seed_record(&home, "task_unknown", "slot-1", "exec_opaque_ref", false).await;

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // No Finish is fabricated for an execution the Worker cannot prove ended.
    let finish = wait_for_report(&mut hub, Duration::from_secs(2), |report| {
        matches!(report, Report::Finish { .. })
    })
    .await;
    assert!(finish.is_none(), "no Finish for an unprovable execution");
    assert_eq!(
        probe.occupied_slots(),
        vec![SlotId::new("slot-1")],
        "an unprovable Slot stays occupied",
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// Write a `task.json` under the Task directory as a previous Worker would have left it.
async fn seed_record(
    home: &MyrletHome,
    task_id: &str,
    slot: &str,
    execution_ref: &str,
    finish: bool,
) {
    let tasks_dir = home.worker_tasks_dir();
    ensure_private_dir(&tasks_dir).expect("tasks dir");
    let dir = tasks_dir.join(task_id);
    ensure_private_dir(&dir).expect("task dir");
    let mut record = LocalTaskRecord::new(
        TaskId::new(task_id),
        SlotId::new(slot),
        ExecutorKind::Process,
        dir.clone(),
    );
    record.execution_ref = Some(myrlet_protocol::ExecutionRef::new(execution_ref));
    record.finish_pending = finish;
    let store = TaskStore::open(tasks_dir).expect("store");
    store.register_if_absent(record).expect("seed record");
}

/// An `executionRef` that cannot name a live execution on this boot: an unmistakably other
/// boot ID makes `probe_identity` report `Gone` without touching any process table entry.
fn far_past_gone_ref() -> String {
    "pg:00000000-0000-0000-0000-000000000000:4000000:1".to_owned()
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
    let mut command = std::process::Command::new("sleep");
    command.arg("60");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .spawn()
        .expect("spawn a process that outlives recovery");
    let pgid = child.id();
    let mut identity =
        myrlet_worker::process_group::ProcessIdentity::capture(pgid).expect("capture identity");
    identity.leader_start = "mismatched-start-time".to_owned();
    seed_record(&home, "task_probe", "slot-1", &identity.encode(), false).await;

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(
        probe.occupied_slots(),
        vec![SlotId::new("slot-1")],
        "an unprovable Slot stays occupied while its group runs"
    );

    // SAFETY: `kill` takes two integers; a negative pid targets the recorded group.
    unsafe {
        libc::kill(-(pgid as i32), libc::SIGKILL);
    }
    let _ = child.wait();

    let finish = wait_for_report(
        &mut hub,
        Duration::from_secs(10),
        |report| matches!(report, Report::Finish { task_id, .. } if task_id == "task_probe"),
    )
    .await;
    assert!(
        finish.is_some(),
        "an observed-gone group reports Finish even though recovery could not prove it"
    );
    assert!(
        eventually(|| probe.occupied_slots().is_empty(), Duration::from_secs(5)).await,
        "the Slot is freed once the group is observed gone"
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// A post-registration `submit()` failure does not strand the Task: the Worker records the
/// start failure, reports Finish through the existing channel, releases the Slot, and never
/// uploads a fabricated Activity `seq 0`.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_submission_converges_through_finish_without_activity() {
    // The Hub resolves `claude`; the configured binary does not exist, so spawn fails
    // after the Task is durably registered.
    let mut hub = support::start_with_claude_executor().await;
    let (_directory, home) = temp_home();
    let missing = home.worker_dir().join("no-such-harness");
    write_config(
        &home,
        &support::claude_yaml(&hub.url, 1, missing.to_str().unwrap()),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_bad_submit"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    wait_for_task(&home, "task_bad_submit").await;

    let finish = wait_for_report(
        &mut hub,
        Duration::from_secs(8),
        |report| matches!(report, Report::Finish { task_id, .. } if task_id == "task_bad_submit"),
    )
    .await;
    assert!(finish.is_some(), "the start failure converges as Finish");

    // No Harness ever ran, so nothing is uploaded as Activity `seq 0`.
    assert!(
        !hub.saw_activity(),
        "a start failure must not fabricate an Activity timeline"
    );

    // The Slot is released once the start failure is observed gone (before the Finish is
    // acknowledged), and the local record converges once the Hub acknowledges it.
    assert!(
        eventually(|| probe.occupied_slots().is_empty(), Duration::from_secs(5)).await,
        "the Slot of a failed submission is released"
    );
    let acknowledged = eventually(
        || {
            TaskStore::open(home.worker_tasks_dir())
                .ok()
                .and_then(|store| store.get(&TaskId::new("task_bad_submit")))
                .is_some_and(|record| record.finish_acked)
        },
        Duration::from_secs(5),
    )
    .await;
    assert!(acknowledged, "the Finish was acknowledged");
    let record = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("task_bad_submit"))
        .expect("registered Task");
    assert!(record.finish_acked, "the Finish was acknowledged");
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

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// The Hub commits `codex`, but the claim-time snapshot advertised only `claude`. Admission
/// must not launch the other configured adapter: it registers the committed Task, records the
/// start failure, and converges through the ordinary Finish path with no Activity.
#[tokio::test(flavor = "multi_thread")]
async fn a_committed_kind_absent_from_the_snapshot_never_launches_another_adapter() {
    let mut hub = support::start_with_held_codex_claim().await;
    let (directory, home) = temp_home();
    let claude_marker = directory.path().join("claude-ran");
    let fake_claude = directory.path().join("claude");
    std::fs::write(
        &fake_claude,
        format!(
            "#!/bin/sh\n: > '{}'\nexec sleep 5\n",
            claude_marker.display()
        ),
    )
    .expect("write fake claude");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_claude, std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
    }
    write_config(
        &home,
        &support::claude_yaml(&hub.url, 1, fake_claude.to_str().unwrap()),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_missing_kind"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // The claim snapshot advertises only `claude`; the Hub then commits `codex`.
    hub.release_claim();

    let finish = wait_for_report(
        &mut hub,
        Duration::from_secs(8),
        |report| matches!(report, Report::Finish { task_id, .. } if task_id == "task_missing_kind"),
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
        eventually(|| probe.occupied_slots().is_empty(), Duration::from_secs(5)).await,
        "the failed Slot is released"
    );

    let record = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("task_missing_kind"))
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

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}
