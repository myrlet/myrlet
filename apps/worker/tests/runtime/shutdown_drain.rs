//! Shutdown drain: the whole stop — waiting for owned work plus cancellation cleanup — must
//! stay inside `shutdownTimeoutMs`. Shutdown only signals and waits; it records no
//! cancellation answer, because the Hub never requested one. An execution that cannot be
//! shown to have ended keeps its Slot and stays honestly unresolved; no Finish is fabricated.
#![cfg(unix)]

use crate::support;

use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

use execution::TaskStore;
use execution::WorkerConfig;
use support::{process_alive, temp_home, write_config, KillOnDrop, Report};
use tokio::sync::watch;
use worker::runtime::WorkerRuntime;
use worker_sdk::credentials::save_credentials;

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
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    assert_eq!(config.shutdown_timeout_ms(), 6_000);
    assert!(
        Duration::from_millis(config.shutdown_timeout_ms()) < Duration::from_secs(12),
        "the budget is below CANCEL_ACK_BOUND"
    );
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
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
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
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
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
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
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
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
        .get(&protocol::TaskId::new("CDD5NYYMD1MVK3KK").unwrap())
        .expect("retained Task record");
    assert!(
        record.cancel.is_none(),
        "shutdown records no cancellation answer"
    );
    assert!(!record.finish_pending(), "no Finish is fabricated");
    assert!(
        process_alive(leader),
        "the TERM-immune execution remains honestly unresolved"
    );

    // Restart against the same home while the group still runs.
    let (worker, shutdown) = support::spawn_configured(&home);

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
        support::occupied_slots(&home),
        vec![protocol::SlotId::new("slot-1")],
        "an unprovable-later Slot stays occupied until the Hub asks"
    );

    // Only a real Hub request signals the surviving group and is answered.
    hub.send_frame(hub.cancel_frame("CDD5NYYMD1MVK3KK"));
    let cancelled = wait_for_cancel_answer(&mut hub).await;
    assert_eq!(cancelled["payload"]["taskId"], "CDD5NYYMD1MVK3KK");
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
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("PJVRVB46M5WSAPR6"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // Wait for the observed start: it durably records the execution identity the drain must
    // signal, and opens Round 1. Without it, making the Task directory unsafe would race the
    // admission write and leave the Worker unable to prove the owned group.
    assert!(matches!(
        hub.next_report().await,
        Report::Lifecycle {
            event: protocol::LifecycleEvent::Begin {
                round_number: 1,
                ..
            },
            ..
        }
    ));
    let leader = poll_leader(&pid_file);
    let guard = KillOnDrop(leader);

    // Make the canonical Task directory unsafe, so persisting anything there would fail.
    let task_dir = home.worker_tasks_dir().join("PJVRVB46M5WSAPR6");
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

/// Shutdown that arrives while an explicit Hub cancel is still in flight lets that cancel
/// finish and persist its answer; after restart the Worker replays the same immutable
/// answer (even against a Hub replay with a different reason) and retires it on ACK.
#[tokio::test(flavor = "multi_thread")]
async fn shutdown_completes_a_pending_cancel_and_restart_replays_the_same_answer() {
    const TASK: &str = "V6G2YR8TMZX9Q4KE";
    // Finish is not acknowledged, so the Task stays retained across the restart, and the
    // stub never sends `task.cancelled_ack`, keeping the recorded answer pending.
    let mut hub = support::start_with_failing_finish().await;
    let (_directory, home) = temp_home();
    let pid_file = home.worker_dir().join("leader.pid");
    let term_marker = home.worker_dir().join("terminated");
    // The leader records SIGTERM and stays alive through the cancellation grace, so
    // shutdown can be signalled deterministically while the cancel is still in progress.
    let script = format!(
        "trap 'echo term > {}' TERM; echo $$ > {}; while :; do sleep 0.05; done",
        term_marker.display(),
        pid_file.display()
    );
    write_config(
        &home,
        &format!(
            "hub: {}\nshutdownTimeoutMs: 8000\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", {}]\n",
            hub.url,
            serde_json::to_string(&script).expect("script string")
        ),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    // Fast heartbeats keep the session observably alive through the cancellation grace.
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        500,
        60_000,
    ));
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let leader = poll_leader(&pid_file);
    let _guard = KillOnDrop(leader);

    hub.send_frame(hub.cancel_frame(TASK));
    assert!(
        support::eventually(|| term_marker.exists(), Duration::from_secs(10)).await,
        "the explicit Hub cancel reached the owned process group"
    );
    assert!(
        process_alive(leader),
        "the cancellation is still inside its SIGTERM grace when shutdown arrives"
    );

    // Shutdown races the in-flight cancellation: the session must let the answer complete
    // and persist instead of abandoning it.
    shutdown.send(true).expect("signal shutdown");
    let cancelled = wait_for_cancel_answer(&mut hub).await;
    assert_eq!(cancelled["payload"]["taskId"], TASK);
    assert_eq!(cancelled["payload"]["state"], "confirmed", "{cancelled}");
    assert_eq!(
        cancelled["payload"]["reason"], "test cancel",
        "the Hub-provided reason is carried in the answer"
    );

    let stopped = tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("shutdown finishes once the in-flight cancel completes")
        .expect("worker task");
    assert!(stopped.is_ok(), "clean shutdown: {stopped:?}");
    wait_until_gone(leader).await;

    let answer = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&protocol::TaskId::new(TASK).unwrap())
        .expect("retained Task record")
        .cancel
        .expect("the completed cancellation answer was persisted during shutdown");
    assert_eq!(answer.state, protocol::CancelState::Confirmed);
    assert_eq!(answer.reason.as_deref(), Some("test cancel"));
    assert!(!answer.acked, "the Hub never acknowledged the answer");

    // Restart against the same home. The unacknowledged cancel keeps the Task retained.
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.expect_authorized().await;
    let hello = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
            if frame["kind"] == "worker.hello" {
                return frame;
            }
        }
    })
    .await
    .expect("the restarted Worker completes its handshake");
    assert!(
        hello["payload"]["retainedTaskIds"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(TASK))),
        "the unacknowledged cancellation keeps the Task in retainedTaskIds"
    );
    hub.send_frame(support::welcome_frame());

    // The restarted Worker replays the durable answer unchanged.
    let replay = wait_for_cancel_answer(&mut hub).await;
    assert_eq!(
        replay["payload"], cancelled["payload"],
        "restart replays the same immutable answer"
    );

    // The Hub's own replay carries a different reason; the recorded answer is unchanged.
    hub.send_frame(support::hub_frame(
        "task.cancel",
        serde_json::json!({ "taskId": TASK, "reason": "replayed with another reason" }),
    ));
    let replayed_answer = wait_for_cancel_answer(&mut hub).await;
    assert_eq!(
        replayed_answer["payload"], cancelled["payload"],
        "a repeated task.cancel never replaces the recorded answer"
    );

    hub.send_frame(support::cancelled_ack(TASK, true));
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK)
                .and_then(|record| record.cancel)
                .is_some_and(|answer| answer.acked),
            Duration::from_secs(5)
        )
        .await,
        "the Hub ACK retires the replayed answer"
    );

    shutdown.send(true).expect("signal shutdown");
    let restarted = tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("restarted Worker stops")
        .expect("worker task");
    assert!(restarted.is_ok(), "clean restarted shutdown: {restarted:?}");
}
