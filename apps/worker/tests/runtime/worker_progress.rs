//! Progress reconciliation semantics: bounded private reads, normalized digests, durable
//! pending intent persisted before sending, replay after a lost acknowledgement, the
//! A -> B -> A case, restart recovery, and missing/invalid/empty behaviour.
#![cfg(unix)]

use crate::support;

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use execution::LocalTaskRecord;
use execution::WorkerConfig;
use protocol::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use protocol::{LocalCommand, LocalReply, TaskId};
use support::{temp_home, write_config, Report};
use tokio::sync::watch;
use worker::runtime::WorkerRuntime;

/// Write the Harness-owned Progress file with a private mode, as a Harness would.
///
/// The versioned layout is `rounds/<number>/progress.json`, so both private parents are
/// created: a Harness may write before the Worker has opened the Round directory itself.
fn write_progress(path: &Path, body: &str) {
    let round_dir = path.parent().expect("round dir");
    if let Some(rounds_dir) = round_dir.parent() {
        ensure_private_dir(rounds_dir).expect("rounds dir");
    }
    ensure_private_dir(round_dir).expect("round dir");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .expect("open progress");
    file.write_all(body.as_bytes()).expect("write progress");
    file.sync_all().expect("sync progress");
}

fn assert_progress_unavailable(home: &MyrletHome) {
    assert!(
        protocol::send(
            &home.worker_control_socket(),
            &LocalCommand::Progress {
                task_id: TaskId::new("CDD5NYYMD1MVK3KK").unwrap(),
            },
        )
        .is_err(),
        "a stopped Worker must not accept progress sync"
    );
}

/// Send one `progress sync` and return the reply.
fn sync(home: &MyrletHome, task_id: &str) -> LocalReply {
    protocol::send(
        &home.worker_control_socket(),
        &LocalCommand::Progress {
            task_id: TaskId::new(task_id).unwrap(),
        },
    )
    .expect("control socket reachable")
}

/// One record for a Task already claimed by a stub, so no real process is needed.
fn seed_task(home: &MyrletHome, task_id: &str) {
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    let dir = home.worker_tasks_dir().join(task_id);
    ensure_private_dir(&dir).expect("task dir");
    let mut record = LocalTaskRecord::new(
        TaskId::new(task_id).unwrap(),
        protocol::SlotId::new("slot-1"),
        protocol::ExecutorKind::Process,
        dir.clone(),
    );
    // A registered, still-running Task: the Slot is occupied and no Finish was posted. Its
    // first Round is open, which is the Round a local Progress report resolves.
    record.rounds.push(execution::LocalRound {
        number: 1,
        started_at_ms: 1,
        ended_at_ms: None,
        start_offset: None,
        end_offset: None,
        request_id: None,
        result_text: None,
        usage: None,
        tool_duration_ms: None,
        tool_call_count: None,
        tool_error_count: None,
        tool_observed_at_ms: None,
        result_pending: false,
        usage_pending: false,
        tool_pending: false,
    });
    execution::TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");
    ensure_private_dir(&dir.join("rounds")).expect("rounds dir");
    ensure_private_dir(&dir.join("rounds/1")).expect("round dir");
}

/// Consume the ordered `Begin` the serialized driver publishes once actual execution starts.
///
/// The Round directory and the durable execution identity exist only after that transition,
/// so a test that writes `rounds/1/progress.json` or relies on the owned process group must
/// wait for it rather than race the launch.
async fn wait_for_begin(hub: &mut support::StubHub, task_id: &str) {
    let report = hub.next_report().await;
    assert!(
        matches!(&report,Report::Lifecycle{task_id:reported,event:protocol::LifecycleEvent::Begin{round_number:1,..},..} if reported==task_id),
        "expected Begin for {task_id}, got {report:?}"
    );
}

/// Drive a Worker against a stub Hub: claim `CDD5NYYMD1MVK3KK`, welcome, and wait for the claim.
///
/// The Harness writes `progress.json` on its own schedule; `report_on_start` starts the
/// fallback poll with a valid snapshot the Worker relays and then retries after a lost ack.
async fn start_worker(
    hub: &mut support::StubHub,
    home: &MyrletHome,
    report_on_start: bool,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    watch::Sender<bool>,
) {
    write_config(home, &support::process_yaml(&hub.url, 1, &["sleep 60"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).expect("run");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // Wait for the durable record, then the observed start that opens Round 1. Only after
    // that transition do the Round directory and the Progress path exist.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/task.json")
        .exists()
    {
        assert!(Instant::now() < deadline, "Task was never registered");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    wait_for_begin(hub, "CDD5NYYMD1MVK3KK").await;
    // The stub sees the POST before the Worker saves its receipt. Fault injection
    // must wait for the Begin ACK to reach disk so it affects only Progress.
    let store_path = home.worker_tasks_dir();
    while execution::TaskStore::open(store_path.clone())
        .unwrap()
        .get(&TaskId::new("CDD5NYYMD1MVK3KK").unwrap())
        .unwrap()
        .lifecycle
        .head()
        .is_some()
    {
        assert!(Instant::now() < deadline, "Begin receipt was not saved");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    if report_on_start {
        write_progress(
            &home
                .worker_tasks_dir()
                .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json"),
            r#"{"progress":[{"index":1,"title":"A","status":"running","estimateMin":1}]}"#,
        );
    }
    (worker, shutdown)
}

/// Start a Worker that already owns a persisted record, reusing the configured drain bound.
/// It reconnects the record instead of consuming a fresh wakeup, so this waits for
/// hello/welcome and lets the periodic Progress poll recover the file.
async fn restart_worker_with_persisted_task(
    hub: &mut support::StubHub,
    home: &MyrletHome,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    watch::Sender<bool>,
) {
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).expect("run");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    hub.expect_authorized().await;
    loop {
        let frame = hub.next_frame().await;
        match frame["kind"].as_str() {
            Some("worker.hello") => break,
            Some("worker.heartbeat" | "worker.bye") => continue,
            other => panic!("expected worker.hello, got {other:?}"),
        }
    }
    hub.send_frame(support::welcome_frame());
    (worker, shutdown)
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_sync_sends_a_normalized_report_and_confirms_it() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;

    write_progress(
        &home
            .worker_tasks_dir()
            .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json"),
        // Out of order, unknown member, and old whole-Task estimate: all normalized on
        // the Worker; only the per-step estimates remain.
        r#"{"progress":[{"index":2,"title":"Test","status":"running","estimateMin":1},{"status":"done","title":"Build","index":1,"estimateMin":10}],"unknown":1,"estimatedRemainingMs":0}"#,
    );
    let reply = sync(&home, "CDD5NYYMD1MVK3KK");
    assert!(reply.local_receipt, "{reply:?}");
    assert_eq!(reply.hub_confirmed, Some(true), "{reply:?}");

    let report = hub.next_report().await;
    match report {
        Report::Progress {
            task_id, report, ..
        } => {
            assert_eq!(task_id, "CDD5NYYMD1MVK3KK");
            assert_eq!(
                report.progress.iter().map(|s| s.index).collect::<Vec<_>>(),
                vec![1, 2],
                "steps are ordered by index"
            );
            assert_eq!(
                report.progress[1].estimate_min, 1,
                "the step estimate is forwarded"
            );
        }
        other => panic!("expected a Progress report, got {other:?}"),
    }

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn harness_actual_timestamps_survive_and_are_never_synthesized() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let path = home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json");

    // The Harness owns the file and supplies the actual timestamps.
    write_progress(
        &path,
        r#"{"progress":[{"index":1,"title":"Build","status":"done","estimateMin":10,"startedAtMs":1,"endedAtMs":2},{"index":2,"title":"Test","status":"done","estimateMin":5}]}"#,
    );
    assert_eq!(sync(&home, "CDD5NYYMD1MVK3KK").hub_confirmed, Some(true));
    let before = std::fs::read(&path).expect("read unchanged progress file");
    match hub.next_report().await {
        Report::Progress { report, .. } => {
            let step = &report.progress[0];
            assert_eq!(step.estimate_min, 10);
            assert_eq!(step.started_at_ms, Some(1));
            assert_eq!(
                step.ended_at_ms,
                Some(2),
                "the Worker preserves the Harness actual end"
            );
            assert_eq!(
                report.progress[1].ended_at_ms, None,
                "a done step without an end must not receive one"
            );
        }
        other => panic!("expected a Progress report, got {other:?}"),
    }
    assert_eq!(
        std::fs::read(&path).expect("read unchanged progress file"),
        before,
        "the Worker must never modify the Harness-owned Progress file"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_snapshot_confirms_without_a_second_write() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;

    let path = home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json");
    write_progress(
        &path,
        r#"{"progress":[{"index":1,"title":"A","status":"running","estimateMin":1}]}"#,
    );
    assert_eq!(sync(&home, "CDD5NYYMD1MVK3KK").hub_confirmed, Some(true));
    assert!(matches!(hub.next_report().await, Report::Progress { .. }));

    // An identical snapshot never posts again, but still reports Hub confirmation.
    let again = sync(&home, "CDD5NYYMD1MVK3KK");
    assert_eq!(again.hub_confirmed, Some(true), "{again:?}");
    let next = tokio::time::timeout(Duration::from_millis(700), hub.next_report()).await;
    assert!(
        next.is_err(),
        "an unchanged snapshot must not write the Hub again: {next:?}"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_progress_value_that_reverts_to_an_older_confirmed_one_is_reported() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;

    let path = home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json");
    let a = r#"{"progress":[{"index":1,"title":"A","status":"running","estimateMin":1}]}"#;
    let b = r#"{"progress":[{"index":1,"title":"B","status":"running","estimateMin":1}]}"#;

    write_progress(&path, a);
    assert_eq!(sync(&home, "CDD5NYYMD1MVK3KK").hub_confirmed, Some(true));
    let first = hub.next_report().await;
    write_progress(&path, b);
    assert_eq!(sync(&home, "CDD5NYYMD1MVK3KK").hub_confirmed, Some(true));
    let second = hub.next_report().await;
    // A -> B -> A: the returning value matches an older confirmed digest, but it is newer
    // content, so it must be written with a newer stamp rather than suppressed.
    write_progress(&path, a);
    assert_eq!(sync(&home, "CDD5NYYMD1MVK3KK").hub_confirmed, Some(true));
    let third = hub.next_report().await;

    let titles: Vec<String> = [first, second, third]
        .iter()
        .map(|report| match report {
            Report::Progress { report, .. } => report.progress[0].title.clone(),
            other => panic!("expected Progress, got {other:?}"),
        })
        .collect();
    assert_eq!(
        titles,
        vec!["A", "B", "A"],
        "A, B, then A again are all sent with the current content"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_progress_acknowledgement_replays_the_same_report_without_reconnecting() {
    // The stub observes the first write but answers with a retryable server error, so the
    // Worker keeps its durable intent for an identical replay on a later poll. A retryable
    // failure must not drop the live control socket.
    let mut hub = support::start_with_lost_progress_ack(1).await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;

    // The Harness writes after start, so the fallback poll is the one that relays it.
    write_progress(
        &home
            .worker_tasks_dir()
            .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json"),
        r#"{"progress":[{"index":1,"title":"A","status":"running","estimateMin":1}]}"#,
    );

    let first = loop {
        match tokio::time::timeout(Duration::from_secs(6), hub.next_report()).await {
            Ok(report @ Report::Progress { .. }) => break report,
            Ok(_) => continue,
            Err(_) => panic!("the fallback poll never relayed Progress"),
        }
    };
    // The retryable 5xx leaves the session up; the same durable intent replays byte-identically
    // under the same connection token on a later fallback poll.
    let (retry, saw_reconnect) = wait_for_progress(&mut hub).await;
    assert!(
        !saw_reconnect,
        "a retryable Progress failure must not reconnect the WSS session"
    );
    match (&first, &retry) {
        (
            Report::Progress {
                report: first_report,
                task_id: first_id,
                connection_id: first_connection,
                ..
            },
            Report::Progress {
                report: retry_report,
                task_id: retry_id,
                connection_id: retry_connection,
                ..
            },
        ) => {
            assert_eq!(first_id, retry_id);
            assert_eq!(
                first_connection, retry_connection,
                "the replay stays on the same live session token"
            );
            assert_eq!(
                first_report, retry_report,
                "the replay is byte-identical to the first attempt"
            );
        }
        _ => panic!("both reports must be Progress: {first:?} / {retry:?}"),
    }

    support::stop_worker(worker, shutdown).await;
}

/// Wait for the next Progress report. Returns whether a reconnect handshake was observed, so a
/// test can assert that a retryable failure kept the session up.
async fn wait_for_progress(hub: &mut support::StubHub) -> (Report, bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut saw_reconnect = false;
    while Instant::now() < deadline {
        if let Ok(frame) = tokio::time::timeout(Duration::from_millis(300), hub.next_frame()).await
        {
            if frame["kind"] == "worker.hello" {
                saw_reconnect = true;
                hub.send_frame(support::welcome_frame());
            }
        }
        if let Ok(report) =
            tokio::time::timeout(Duration::from_millis(300), hub.next_report()).await
        {
            if matches!(&report, Report::Progress { .. }) {
                return (report, saw_reconnect);
            }
        }
    }
    panic!("no Progress replay after the lost acknowledgement");
}

/// Replace `task.json` with a directory and return the private bytes it held, so the test can
/// restore it after proving the Worker made no Hub write.
fn block_record(task_json: &Path) -> Vec<u8> {
    // The Worker may rewrite task.json between removing and replacing it. Retry only that
    // harmless race until the directory is in place; a later atomic rename cannot replace it.
    loop {
        let bytes = std::fs::read(task_json).expect("task record");
        match std::fs::remove_file(task_json) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("remove record: {error}"),
        }
        match std::fs::create_dir(task_json) {
            Ok(()) => return bytes,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("block the record path: {error}"),
        }
    }
}

fn restore_record(task_json: &Path, bytes: &[u8]) {
    std::fs::remove_dir(task_json).expect("unblock the record path");
    write_private_file_atomic(task_json, bytes).expect("restore the record");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_persistence_failure_sends_nothing_and_reports_it() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let task_json = home.worker_tasks_dir().join("CDD5NYYMD1MVK3KK/task.json");
    let progress = home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json");

    write_progress(
        &progress,
        r#"{"progress":[{"index":1,"title":"A","status":"running","estimateMin":1}]}"#,
    );
    // A real disk failure: the atomic rename cannot replace a directory at the record path.
    let saved = block_record(&task_json);
    let reply = sync(&home, "CDD5NYYMD1MVK3KK");
    assert!(
        !reply.local_receipt,
        "a failed save is not a receipt: {reply:?}"
    );
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert!(reply.outcome.contains("nothing was sent"), "{reply:?}");
    let quiet = tokio::time::timeout(Duration::from_millis(700), hub.next_report()).await;
    assert!(
        quiet.is_err(),
        "no Progress write may leave the Worker on unpersisted intent: {quiet:?}"
    );
    // Restore the path: the same snapshot now persists and is sent, so the failed attempt
    // was neither half-persisted nor already marked acknowledged.
    restore_record(&task_json, &saved);
    let retry = sync(&home, "CDD5NYYMD1MVK3KK");
    assert!(retry.local_receipt, "{retry:?}");
    assert_eq!(retry.hub_confirmed, Some(true), "{retry:?}");
    assert!(matches!(hub.next_report().await, Report::Progress { .. }));
    let stored = execution::TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("CDD5NYYMD1MVK3KK").unwrap())
        .expect("record");
    assert!(stored.round_progress(1).unwrap().last_observed_ms.is_some());
    assert!(stored.progress_pending().is_none());

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_ack_save_keeps_the_exact_intent_for_an_idempotent_replay() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_progress_gate(Arc::clone(&gate)).await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let task_json = home.worker_tasks_dir().join("CDD5NYYMD1MVK3KK/task.json");
    write_progress(
        &home
            .worker_tasks_dir()
            .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json"),
        r#"{"progress":[{"index":1,"title":"Keep me","status":"running","estimateMin":1}]}"#,
    );

    // The Hub observes the request, then the test blocks the local record before releasing
    // the successful response. The server acknowledgement is real; only its local receipt
    // cannot be persisted.
    let sync_home = home.clone();
    let pending_sync = tokio::task::spawn_blocking(move || sync(&sync_home, "CDD5NYYMD1MVK3KK"));
    let first = hub.next_report().await;
    let saved = block_record(&task_json);
    gate.notify_one();
    let reply = pending_sync.await.expect("join Progress sync");
    assert!(reply.local_receipt, "{reply:?}");
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert!(
        reply.outcome.contains("acknowledgement could not be saved"),
        "{reply:?}"
    );

    // The durable intent remains. A later notification replays the same body under the same
    // stamp, which the Hub treats as an idempotent duplicate rather than new progress.
    restore_record(&task_json, &saved);
    let replay = tokio::task::spawn_blocking({
        let home = home.clone();
        move || sync(&home, "CDD5NYYMD1MVK3KK")
    });
    let second = hub.next_report().await;
    gate.notify_one();
    let reply = replay.await.expect("join Progress replay");
    assert_eq!(reply.hub_confirmed, Some(true), "{reply:?}");
    match (first, second) {
        (
            Report::Progress {
                report: first,
                connection_id: first_connection,
                ..
            },
            Report::Progress {
                report: second,
                connection_id: second_connection,
                ..
            },
        ) => {
            assert_eq!(first, second, "the exact report body is replayed");
            assert_eq!(first_connection, second_connection);
        }
        other => panic!("expected two Progress reports, got {other:?}"),
    }
    let stored = execution::TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("CDD5NYYMD1MVK3KK").unwrap())
        .expect("record");
    assert!(stored.progress_pending().is_none());
    assert!(stored.round_progress(1).unwrap().acked_sha256.is_some());

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_or_invalid_file_defers_without_touching_the_hub() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let path = home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json");

    // Missing: accepted locally, nothing sent.
    let missing = sync(&home, "CDD5NYYMD1MVK3KK");
    assert!(missing.local_receipt);
    assert_eq!(missing.hub_confirmed, Some(false));
    assert!(missing.outcome.contains("no progress file"), "{missing:?}");

    // Partial JSON: invalid, nothing sent, and the file is preserved (never rewritten).
    write_progress(&path, r#"{"progress":[{"index":1"#);
    let invalid = sync(&home, "CDD5NYYMD1MVK3KK");
    assert!(invalid.local_receipt);
    assert_eq!(invalid.hub_confirmed, Some(false));
    assert!(invalid.outcome.contains("not valid"), "{invalid:?}");
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        r#"{"progress":[{"index":1"#,
        "the Worker never rewrites an invalid Progress file"
    );

    let quiet = tokio::time::timeout(Duration::from_millis(700), hub.next_report()).await;
    assert!(quiet.is_err(), "missing/invalid input writes nothing");

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_offline_sync_receipts_locally_and_keeps_the_file_for_the_next_flush() {
    // No reachable Hub: the control socket still serves, and the request is handled without
    // any Hub write. The current file remains the durable source for the next reconcile.
    let (_directory, home) = temp_home();
    seed_task(&home, "CDD5NYYMD1MVK3KK");
    write_progress(
        &home
            .worker_tasks_dir()
            .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json"),
        r#"{"progress":[{"index":1,"title":"Offline","status":"running","estimateMin":1}]}"#,
    );
    write_config(
        &home,
        &support::process_yaml("http://127.0.0.1:1", 1, &["sleep 60"]),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).expect("run");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !home.worker_control_socket().exists() {
        assert!(Instant::now() < deadline, "control socket was never bound");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let reply = sync(&home, "CDD5NYYMD1MVK3KK");
    assert!(reply.local_receipt, "{reply:?}");
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert!(
        reply.outcome.contains("no live Hub connection"),
        "{reply:?}"
    );
    assert!(
        home.worker_tasks_dir()
            .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json")
            .exists(),
        "the Worker never rewrites or removes the Harness-owned file"
    );
    let stored = execution::TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("CDD5NYYMD1MVK3KK").unwrap())
        .expect("record");
    assert!(
        stored.progress_pending().is_some(),
        "a disconnected sync keeps the durable intent for recovery"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_worker_recovers_the_latest_progress_file_after_restart() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    // A Harness that ignores TERM keeps running when the Worker stops, so the crash-like
    // restart leaves Round 1 open and its Progress file attributable to that Round. The short
    // drain budget keeps the TERM-immune group from holding the test for a full ack bound.
    let pid_file = home.worker_dir().join("leader.pid");
    let script = format!(
        "trap '' TERM; echo $$ > {}; while :; do sleep 0.05; done",
        pid_file.display()
    );
    let yaml = format!(
        "hub: {}\nshutdownTimeoutMs: 2000\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", {}]\n",
        hub.url,
        serde_json::to_string(&script).expect("script string")
    );
    write_config(&home, &yaml);
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    worker_sdk::credentials::save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).expect("run");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/task.json")
        .exists()
    {
        assert!(Instant::now() < deadline, "Task was never registered");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    wait_for_begin(&mut hub, "CDD5NYYMD1MVK3KK").await;
    // Hold the Harness group alive across the simulated crash, then reap it when the test ends.
    let leader = poll_pid(&pid_file);
    let _guard = support::KillOnDrop(leader);

    let path = home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json");
    write_progress(
        &path,
        r#"{"progress":[{"index":1,"title":"A","status":"running","estimateMin":1,"startedAtMs":1000}]}"#,
    );
    let original = std::fs::read(&path).expect("read original progress");

    assert_eq!(sync(&home, "CDD5NYYMD1MVK3KK").hub_confirmed, Some(true));
    assert!(matches!(
        hub.next_report().await,
        Report::Progress { ref report, .. }
            if report.progress[0].status == protocol::StepStatus::Running
    ));

    // A draining stop signals the group but records no settlement, so the open Round and its
    // execution identity survive for recovery; the TERM-immune group is still alive.
    support::stop_worker(worker, shutdown).await;
    assert_progress_unavailable(&home);

    // The Harness owns the file and can complete the work while the Worker is down.
    let latest = r#"{"progress":[{"index":1,"title":"A","status":"done","estimateMin":1,"startedAtMs":1000,"endedAtMs":4000},{"index":2,"title":"B","status":"pending","estimateMin":2}]}"#;
    write_progress(&path, latest);
    let latest_bytes = std::fs::read(&path).expect("read latest progress");
    assert_ne!(latest_bytes, original);

    let (worker, shutdown) = restart_worker_with_persisted_task(&mut hub, &home).await;

    // No sync command is sent while offline, and no manual reconnect call is made here:
    // periodic polling must discover and flush the complete newer snapshot.
    let report = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let report = hub.next_report().await;
            if let Report::Progress { .. } = report {
                return report;
            }
        }
    })
    .await
    .expect("restarted Worker flushed Progress");
    let Report::Progress { report, .. } = report else {
        unreachable!("the helper only returns Progress")
    };
    assert_eq!(report.progress.len(), 2);
    assert_eq!(report.progress[0].status, protocol::StepStatus::Done);
    assert_eq!(
        report.progress[0].ended_at_ms,
        Some(4_000),
        "the latest Harness actual end is recovered"
    );
    assert_eq!(report.progress[1].title, "B");
    assert_eq!(report.progress[1].status, protocol::StepStatus::Pending);
    assert_eq!(
        std::fs::read(&path).expect("read progress after recovery"),
        latest_bytes,
        "Worker recovery must leave the Harness-owned file byte-identical"
    );
    support::stop_worker(worker, shutdown).await;
}

/// Poll for the leader PID written by a process fixture.
fn poll_pid(path: &Path) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(pid) = text.trim().parse() {
                return pid;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the process fixture never wrote its PID");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_explicit_empty_plan_is_forwarded_like_any_other_snapshot() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;
    let path = home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json");

    write_progress(
        &path,
        r#"{"progress":[{"index":1,"title":"A","status":"done","estimateMin":1}]}"#,
    );
    assert_eq!(sync(&home, "CDD5NYYMD1MVK3KK").hub_confirmed, Some(true));
    assert!(matches!(hub.next_report().await, Report::Progress { .. }));

    // An explicitly empty plan after a non-empty one is a real change, not a clear.
    write_progress(&path, r#"{"progress":[]}"#);
    assert_eq!(sync(&home, "CDD5NYYMD1MVK3KK").hub_confirmed, Some(true));
    match hub.next_report().await {
        Report::Progress { report, .. } => {
            assert_eq!(
                serde_json::to_value(report).unwrap(),
                serde_json::json!({"progress": []})
            );
        }
        other => panic!("expected an empty Progress plan, got {other:?}"),
    }

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disconnected_live_claim_reports_an_honest_unconfirmed_receipt() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;

    // The claim is live with no Task cancel and no Finish, so there is no concurrent write.
    let path = home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json");
    write_progress(
        &path,
        r#"{"progress":[{"index":1,"title":"Offline","status":"running","estimateMin":1}]}"#,
    );
    let reply = sync(&home, "CDD5NYYMD1MVK3KK");
    assert!(
        reply.local_receipt,
        "the request was handled locally: {reply:?}"
    );
    assert_eq!(
        reply.hub_confirmed,
        Some(true),
        "a live connection confirms the current value"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn retention_across_a_restart_replays_the_pending_snapshot() {
    // Pre-seed a Task whose durable intent was persisted but never acknowledged, exactly as
    // a Worker that crashed between persisting intent and receiving the reply would leave it.
    let (_directory, home) = temp_home();
    seed_task(&home, "CDD5NYYMD1MVK3KK");
    let path = home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json");
    write_progress(
        &path,
        r#"{"progress":[{"index":1,"title":"Persisted","status":"running","estimateMin":1}]}"#,
    );

    // Simulate the previous process: persist the pending intent with a fixed stamp/hash.
    let document = protocol::ProgressFileDocument::parse_bounded(&std::fs::read(&path).unwrap())
        .expect("valid");
    let snapshot = execution::ProgressSnapshot::of(&document).expect("digest");
    let intent = execution::PendingProgress::new(1, 4_000, &snapshot);
    execution::TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .update(&TaskId::new("CDD5NYYMD1MVK3KK").unwrap(), |record| {
            record.round_progress_mut(1).pending = Some(intent.clone());
            record.round_progress_mut(1).last_observed_ms = Some(4_000);
        })
        .expect("write succeeds")
        .expect("record present");

    let mut hub = support::start().await;
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 60"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).expect("run");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;

    let report = loop {
        match tokio::time::timeout(Duration::from_secs(6), hub.next_report()).await {
            Ok(report @ Report::Progress { .. }) => break report,
            Ok(_) => continue,
            Err(_) => panic!("the persisted pending snapshot was never replayed"),
        }
    };
    match report {
        Report::Progress { report, .. } => {
            assert_eq!(report.progress[0].title, "Persisted");
        }
        other => panic!("expected the replayed Progress, got {other:?}"),
    }

    support::stop_worker(worker, shutdown).await;
}

/// An invalid Progress file is deferred, but never silently: the fallback poll records the
/// rejection locally, names the Task, keeps the payload out of the log, and writes no Hub.
#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_file_is_logged_by_the_fallback_poll_without_its_content() {
    use std::sync::{Arc, Mutex};

    use tracing_subscriber::fmt::MakeWriter;

    #[derive(Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Captured {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for Captured {
        type Writer = Captured;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    fn text(captured: &Captured) -> String {
        String::from_utf8_lossy(
            &captured
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
        .into_owned()
    }

    // This test binary installs the one capturing subscriber; no other test here does.
    let captured = Captured::default();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(captured.clone())
            .finish(),
    )
    .expect("install the capturing subscriber for this test binary");

    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let (worker, shutdown) = start_worker(&mut hub, &home, false).await;

    // A torn write: the payload is rejected and its title must never reach the log.
    write_progress(
        &home
            .worker_tasks_dir()
            .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json"),
        r#"{"progress":[{"index":1,"title":"SECRET-SENTINEL"#,
    );

    let deadline = Instant::now() + Duration::from_secs(8);
    while !text(&captured).contains("progress file was rejected") {
        let logged = text(&captured);
        assert!(
            Instant::now() < deadline,
            "the rejected Progress file was never logged: {logged}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let logged = text(&captured);
    assert!(logged.contains("CDD5NYYMD1MVK3KK"), "{logged}");
    assert!(
        !logged.contains("SECRET-SENTINEL"),
        "the Progress content must never be logged: {logged}"
    );

    // Invalid input stays local: nothing is reported to the Hub.
    let quiet = tokio::time::timeout(Duration::from_millis(700), hub.next_report()).await;
    assert!(
        quiet.is_err(),
        "invalid input must not write the Hub: {quiet:?}"
    );

    support::stop_worker(worker, shutdown).await;
}

/// A slow Progress write must not hold cancellation or heartbeat processing.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_keeps_heartbeating_while_a_progress_sync_holds_the_reconcile_lock() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_progress_gate_once(Arc::clone(&gate)).await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 60"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).expect("run");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    // Heartbeat every 100 ms with a 1 s lease: a paused heartbeat would expire the lease.
    let lease = Duration::from_millis(1_000);
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        100,
        u64::try_from(lease.as_millis()).expect("lease ms"),
    ));
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK/task.json")
        .exists()
    {
        assert!(Instant::now() < deadline, "Task was never registered");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // The sync holds the reconcile lock while the stub Hub gates its acknowledgement.
    write_progress(
        &home
            .worker_tasks_dir()
            .join("CDD5NYYMD1MVK3KK/rounds/1/progress.json"),
        r#"{"progress":[{"index":1,"title":"blocked","status":"running","estimateMin":1}]}"#,
    );
    let sync_home = home.clone();
    let pending = tokio::task::spawn_blocking(move || sync(&sync_home, "CDD5NYYMD1MVK3KK"));
    assert!(matches!(hub.next_report().await, Report::Progress { .. }));

    // The answer and heartbeat lease must both progress before releasing the HTTP gate.
    hub.send_frame(hub.cancel_frame("CDD5NYYMD1MVK3KK"));
    hub.await_cancel_sent("CDD5NYYMD1MVK3KK").await;
    // A heartbeat stamped after this instant was produced after the cancel frame left the Hub.
    // It is fresh relative to the cancel, not a frame that was already queued before it.
    let cancel_delivered_ms = protocol::now_ms();
    let held_since = Instant::now();
    let held = Duration::from_millis(1_300);
    // Count only heartbeats stamped *after* delivery. Frames stamped earlier may have been
    // queued by the outer loop; they do not prove the cancel path is alive. Requiring fresh
    // heartbeats to span the full lease proves the cancel path keeps the session alive, not
    // merely that one frame happened to arrive.
    let mut answered = false;
    let mut fresh = 0usize;
    let mut fresh_span_ms = 0i64;
    while held_since.elapsed() < held {
        // Each heartbeat must arrive well within the lease; a stall fails the read.
        let frame = hub.next_frame_within(Duration::from_secs(1)).await;
        if frame["kind"] == "task.cancelled" {
            assert_eq!(frame["payload"]["taskId"], "CDD5NYYMD1MVK3KK");
            answered = true;
            continue;
        }
        assert_eq!(frame["kind"], "worker.heartbeat");
        if let Some(ms) = frame["sentAtMs"]
            .as_i64()
            .filter(|ms| *ms >= cancel_delivered_ms)
        {
            fresh += 1;
            fresh_span_ms = fresh_span_ms.max(ms - cancel_delivered_ms);
        }
    }
    assert!(
        fresh >= 5,
        "the lease must outlive its TTL while the lock is held, saw only {fresh} fresh heartbeats"
    );
    assert!(
        fresh_span_ms >= i64::try_from(lease.as_millis()).expect("lease ms"),
        "fresh heartbeats must keep arriving across the whole {lease:?} lease after the \
         cancel was delivered; last fresh heartbeat was {fresh_span_ms} ms after delivery"
    );

    assert!(
        answered,
        "cancellation did not wait for a slow Progress write"
    );
    gate.notify_one();
    pending.await.expect("join progress sync");
    support::stop_worker(worker, shutdown).await;
}
