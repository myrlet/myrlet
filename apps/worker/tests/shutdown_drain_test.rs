//! Shutdown drain: the whole stop — waiting for owned work plus cancellation cleanup — must
//! stay inside `shutdownTimeoutMs`. Shutdown only signals and waits; it records no
//! cancellation answer, because the Hub never requested one. An execution that cannot be
//! shown to have ended keeps its Slot and stays honestly unresolved; no Finish is fabricated.

#![cfg(unix)]

mod support;

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use myrlet_protocol::paths::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use myrlet_worker::TaskStore;
use myrlet_worker_daemon::credentials::save_credentials;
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

/// Poll for the leader PID the harness script wrote.
fn poll_leader(path: &std::path::Path) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(pid) = text.trim().parse() {
                return pid;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the harness leader never started");
}

fn process_alive(pid: i32) -> bool {
    // SAFETY: `kill(pid, 0)` only probes for the process; it accesses no memory.
    let result = unsafe { libc::kill(pid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Wait for the owned group leader to disappear after it was signalled.
async fn wait_until_gone(pid: i32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !process_alive(pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the owned group leader was not reaped");
}

/// Read Worker frames until the Hub's cancellation answer arrives.
async fn wait_for_cancel_answer(hub: &mut support::StubHub) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        assert!(
            Instant::now() < deadline,
            "the Worker never answered the Hub's cancellation request"
        );
        let frame = hub.next_frame().await;
        if frame["kind"] == "task.cancelled" {
            return frame;
        }
    }
}

/// Kill the owned process group leader if the test fails before it is observed gone.
struct KillOnDrop(i32);
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if process_alive(self.0) {
            // SAFETY: negative pid targets the harness group; `kill` has no memory preconditions.
            unsafe { libc::kill(-self.0, libc::SIGKILL) };
            // SAFETY: as above; also covers a leader that left its own group.
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }
}

/// A drain with a budget below `CANCEL_ACK_BOUND` (12 s) that a responsive group reaps easily
/// finishes inside the budget and never fabricates a Finish for the merely-cancelled run.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_reaps_owned_groups_within_a_below_bound_budget() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let pid_file = home.worker_dir().join("leader.pid");
    // A group that exits on SIGTERM, so cancellation completes well inside the budget.
    let script = format!(
        "trap 'exit 0' TERM; echo $$ > {}; while :; do sleep 0.05; done",
        pid_file.display()
    );
    write_config(
        &home,
        &format!(
            "hub: {}\nshutdownTimeoutMs: 6000\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", {}]\n",
            hub.url,
            serde_json::to_string(&script).expect("script string")
        ),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    assert_eq!(config.shutdown_timeout_ms(), 6_000);
    assert!(
        Duration::from_millis(config.shutdown_timeout_ms()) < Duration::from_secs(12),
        "the budget is below CANCEL_ACK_BOUND"
    );
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_one"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let leader = poll_leader(&pid_file);
    let _guard = KillOnDrop(leader);

    let started = Instant::now();
    shutdown.send(true).expect("signal shutdown");
    let result = tokio::time::timeout(Duration::from_secs(8), worker)
        .await
        .expect("shutdown respects its drain bound")
        .expect("worker task");
    let elapsed = started.elapsed();
    assert!(result.is_ok(), "clean shutdown: {result:?}");
    assert!(
        elapsed < Duration::from_millis(6_000) + Duration::from_secs(1),
        "the whole shutdown stayed inside the configured bound: {elapsed:?}"
    );
    assert!(
        !process_alive(leader),
        "the owned, TERM-responsive process group was reaped within the budget"
    );
    assert!(
        !hub.saw_finish(),
        "shutdown must never fabricate a Finish for an execution it merely signalled"
    );
}

/// Shutdown preempts a handshake that is waiting for `hub.welcome`. The runtime must enter
/// the drain instead of blocking on the uncompleted handshake, so an execution owned by the
/// previous session is still reaped.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_preempts_a_stalled_handshake_and_runs_drain() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let pid_file = home.worker_dir().join("leader.pid");
    let script = format!(
        "trap 'exit 0' TERM; echo $$ > {}; while :; do sleep 0.05; done",
        pid_file.display()
    );
    write_config(
        &home,
        &format!(
            "hub: {}\nshutdownTimeoutMs: 5000\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", {}]\n",
            hub.url,
            serde_json::to_string(&script).expect("script string")
        ),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    // A short lease drops this session, so the Worker reconnects and reaches a handshake the
    // stub deliberately leaves unanswered.
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        100,
        200,
    ));
    hub.send_frame(support::wakeup_frame("task_one"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let leader = poll_leader(&pid_file);
    let _guard = KillOnDrop(leader);

    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    // No `hub.welcome` follows: the Worker is now inside `await_welcome`.

    let started = Instant::now();
    shutdown.send(true).expect("signal shutdown");
    let result = tokio::time::timeout(Duration::from_secs(3), worker)
        .await
        .expect("shutdown must preempt a pending handshake")
        .expect("worker task");
    let elapsed = started.elapsed();
    assert!(result.is_ok(), "clean shutdown: {result:?}");
    assert!(
        elapsed < Duration::from_secs(3),
        "shutdown must not wait out a handshake timeout: {elapsed:?}"
    );
    assert!(
        !process_alive(leader),
        "the drain ran after the preempted handshake and reaped the owned group"
    );
    assert!(
        !hub.saw_finish(),
        "shutdown must not fabricate a Finish after a stalled handshake"
    );
}

/// A budget below `CANCEL_ACK_BOUND` with a group that ignores TERM cannot be confirmed
/// stopped before the deadline. Shutdown still records no cancellation answer: the Hub never
/// asked for one. After a restart, the Hub's silence produces no `task.cancelled`; only a real
/// `task.cancel` signals the surviving group and is answered.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_records_no_cancel_answer_and_a_later_real_cancel_signals() {
    let mut hub = support::start().await;
    let home_directory = temp_home();
    let home = home_directory.1.clone();
    let pid_file = home.worker_dir().join("leader.pid");
    // The leader ignores TERM, so only an escalation past CANCEL_GRACE could free the group,
    // which a 3 s budget does not leave room for.
    let script = format!(
        "trap '' TERM; echo $$ > {}; while :; do sleep 0.05; done",
        pid_file.display()
    );
    write_config(
        &home,
        &format!(
            "hub: {}\nshutdownTimeoutMs: 3000\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", {}]\n",
            hub.url,
            serde_json::to_string(&script).expect("script string")
        ),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_one"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let leader = poll_leader(&pid_file);
    let _guard = KillOnDrop(leader);

    let started = Instant::now();
    shutdown.send(true).expect("signal shutdown");
    let result = tokio::time::timeout(Duration::from_secs(6), worker)
        .await
        .expect("shutdown honours the configured bound rather than the outer guard")
        .expect("worker task");
    let elapsed = started.elapsed();
    assert!(result.is_ok(), "clean shutdown: {result:?}");
    assert!(
        elapsed < Duration::from_millis(3_000) + Duration::from_millis(500),
        "the runtime exited within the configured 3 s budget: {elapsed:?}"
    );
    assert!(
        !hub.saw_finish(),
        "an unconfirmed cancellation must never be reported as a finished execution"
    );
    assert!(
        !hub.saw_cancelled(),
        "shutdown must not report a cancellation the Hub never requested"
    );

    // Shutdown signalled the group but recorded no answer: the next start's process-identity
    // probe alone decides the true state.
    let record = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&myrlet_protocol::TaskId::new("task_one"))
        .expect("retained Task record");
    assert!(
        record.cancel_report.is_none(),
        "shutdown records no cancellation answer"
    );
    assert!(!record.finish_pending, "no Finish is fabricated");
    assert!(
        process_alive(leader),
        "the TERM-immune execution remains honestly unresolved"
    );

    // Restart against the same home while the group still runs.
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    // Short heartbeats keep the long cancellation from tripping the frame read timeout.
    hub.send_welcome(1_000, 30_000);
    // The session's first heartbeat follows immediately; no answer is replayed because none
    // was ever recorded.
    let first = hub.next_frame().await;
    assert_ne!(
        first["kind"], "task.cancelled",
        "a restart must not replay an unsolicited cancellation"
    );
    assert_eq!(
        probe.occupied_slots(),
        vec![myrlet_protocol::SlotId::new("slot-1")],
        "an unprovable-later Slot stays occupied until the Hub asks"
    );

    // Only a real Hub request signals the surviving group and is answered.
    hub.send_frame(hub.cancel_frame("task_one"));
    let cancelled = wait_for_cancel_answer(&mut hub).await;
    assert_eq!(cancelled["payload"]["taskId"], "task_one");
    assert_eq!(cancelled["payload"]["state"], "confirmed");
    wait_until_gone(leader).await;

    shutdown.send(true).expect("signal shutdown");
    tokio::time::timeout(Duration::from_secs(8), worker)
        .await
        .expect("the restarted Worker stops")
        .expect("worker task")
        .expect("worker result");
}

/// Shutdown signals owned executions even when the local record cannot be rewritten: recording
/// a cancellation answer is not a shutdown concern, so no persistence step may gate the signal.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_signals_owned_executions_without_writing_an_answer() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let pid_file = home.worker_dir().join("leader.pid");
    let term_marker = home.worker_dir().join("terminated");
    let script = format!(
        "trap 'echo term > {}; exit 0' TERM; echo $$ > {}; while :; do sleep 0.05; done",
        term_marker.display(),
        pid_file.display()
    );
    write_config(
        &home,
        &format!(
            "hub: {}\nshutdownTimeoutMs: 3000\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", {}]\n",
            hub.url,
            serde_json::to_string(&script).expect("script string")
        ),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_write_failure"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let leader = poll_leader(&pid_file);
    let guard = KillOnDrop(leader);

    // Make the canonical Task directory unsafe, so persisting anything there would fail.
    let task_dir = home.worker_tasks_dir().join("task_write_failure");
    std::fs::set_permissions(&task_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    shutdown.send(true).expect("signal shutdown");
    tokio::time::timeout(Duration::from_secs(6), worker)
        .await
        .expect("shutdown respects its drain bound")
        .expect("worker task")
        .expect("worker result");

    assert!(
        term_marker.exists(),
        "cancellation is signalled without persisting a cancellation answer"
    );
    wait_until_gone(leader).await;
    drop(guard);
}
