//! Shutdown drain: the whole stop — waiting for owned work plus cancellation cleanup — must
//! stay inside `shutdownTimeoutMs`. An execution that cannot be shown to have ended before
//! the deadline is recorded as `uncertain`; no Finish and no terminal verdict is fabricated.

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
        "shutdown must never fabricate a Finish for the cancelled execution"
    );
}

/// A budget below `CANCEL_ACK_BOUND` with a group that ignores TERM cannot be confirmed
/// stopped before the deadline. The runtime still exits inside the bound and records an honest
/// `uncertain` cancel answer rather than reaping late, posting a Finish, or inferring death.
#[tokio::test(flavor = "multi_thread")]
async fn a_term_immune_group_below_the_bound_exits_and_records_uncertainty() {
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

    // The cancellation that could not be confirmed before the deadline is recorded honestly.
    let record = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&myrlet_protocol::TaskId::new("task_one"))
        .expect("retained Task record");
    assert_eq!(
        record.cancel_report,
        Some((myrlet_protocol::CancelState::Uncertain, None)),
        "an unconfirmed shutdown cancellation is recorded as uncertain, not confirmed or finished"
    );
    assert!(!record.finish_pending, "no Finish is fabricated");
}

/// If the conservative `Uncertain` write fails, shutdown must stop instead of signalling the
/// execution and pretending the cancellation observation was durable.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_uncertainty_write_prevents_shutdown_cancellation() {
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

    // Make the canonical Task directory unsafe so the pre-cancel uncertainty write fails.
    let task_dir = home.worker_tasks_dir().join("task_write_failure");
    std::fs::set_permissions(&task_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    shutdown.send(true).expect("signal shutdown");
    tokio::time::timeout(Duration::from_secs(6), worker)
        .await
        .expect("shutdown returns after persistence failure")
        .expect("worker task")
        .expect("worker result");

    assert!(
        !term_marker.exists(),
        "cancellation must not be signalled when uncertainty could not be persisted"
    );
    assert!(
        process_alive(leader),
        "the execution remains honestly unresolved after the failed persistence"
    );
    drop(guard);
}
