//! Result reconciliation intent: the exact body and stamp are persisted before sending, so
//! every crash window (before send, during send, after the Hub commit but before the local
//! acknowledgement, and after the local acknowledgement) converges without local/Hub
//! divergence. A newer local value always supersedes a stale pending intent.
#![cfg(unix)]

use crate::support;

use std::time::{Duration, Instant};

use execution::WorkerConfig;
use execution::{LocalTaskRecord, PendingResult, TaskStore};
use protocol::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use protocol::{result_sha256, SlotId, TaskId};
use support::{eventually, temp_home, write_config, Report};
use tokio::sync::watch;
use worker::runtime::WorkerRuntime;

const STAMP: i64 = 5_000;

fn task_dir(home: &MyrletHome, task_id: &str) -> std::path::PathBuf {
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    let dir = home.worker_tasks_dir().join(task_id);
    ensure_private_dir(&dir).expect("task dir");
    dir
}

/// Write the Harness-owned Result file exactly as a Harness would (`0600`).
fn write_result_file(home: &MyrletHome, task_id: &str, text: &str) {
    let dir = task_dir(home, task_id);
    write_private_file_atomic(&dir.join("result.md"), text.as_bytes()).expect("result file");
}

/// Seed one locally recorded Task with the durable Result state a crashed Worker leaves.
fn seed_task(
    home: &MyrletHome,
    task_id: &str,
    pending: Option<PendingResult>,
    acked: Option<String>,
    last_stamp: Option<i64>,
) {
    let dir = task_dir(home, task_id);
    let mut record = LocalTaskRecord::new(
        TaskId::new(task_id).unwrap(),
        SlotId::new("slot-1"),
        protocol::ExecutorKind::Process,
        dir,
    );
    record.result_pending = pending;
    record.result_acked_sha256 = acked;
    record.last_result_observed_ms = last_stamp;
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");
}

fn stored(home: &MyrletHome, task_id: &str) -> Option<LocalTaskRecord> {
    TaskStore::open(home.worker_tasks_dir())
        .ok()
        .and_then(|store| store.get(&TaskId::new(task_id).unwrap()))
}

/// Start the Worker against `hub` and answer the welcome handshake.
async fn start_worker(
    hub: &mut support::StubHub,
    home: &MyrletHome,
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
    (worker, shutdown)
}

/// Read the next Result report, ignoring unrelated writes.
async fn next_result(hub: &mut support::StubHub) -> Report {
    loop {
        match hub.next_report().await {
            report @ Report::Result { .. } => return report,
            _ => continue,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_intent_persisted_before_send_is_replayed_after_a_crash() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_result_file(&home, "B1HVFTVC1MGC2PSK", "B");
    seed_task(
        &home,
        "B1HVFTVC1MGC2PSK",
        Some(PendingResult::new(STAMP, Some("B".into()))),
        None,
        Some(STAMP),
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;

    let report = next_result(&mut hub).await;
    assert!(
        matches!(
            &report,
            Report::Result { text: Some(text), observed_at_ms, .. }
                if text == "B" && *observed_at_ms == STAMP
        ),
        "the never-sent intent is replayed with its exact stamp and body: {report:?}"
    );
    let sha = result_sha256("B");
    assert!(
        eventually(
            || stored(&home, "B1HVFTVC1MGC2PSK").is_some_and(|record| {
                record.result_acked_sha256.as_deref() == Some(sha.as_str())
                    && record.result_pending.is_none()
            }),
            Duration::from_secs(10)
        )
        .await,
        "a confirmed receipt records the digest and clears the intent"
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_intent_lost_in_transit_is_retried_unchanged() {
    // The Hub never received the first attempt (`kind` says "crash during send"): the same
    // persisted intent must replay under its exact stamp instead of inventing a newer one.
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_result_file(&home, "85V0QMH5RFRNMT23", "B");
    seed_task(
        &home,
        "85V0QMH5RFRNMT23",
        Some(PendingResult::new(STAMP, Some("B".into()))),
        Some(result_sha256("stale")),
        Some(STAMP),
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;

    let report = next_result(&mut hub).await;
    assert!(
        matches!(
            &report,
            Report::Result { text: Some(text), observed_at_ms, .. }
                if text == "B" && *observed_at_ms == STAMP
        ),
        "the exact persisted stamp is reused, never re-stamped: {report:?}"
    );
    let sha = result_sha256("B");
    assert!(
        eventually(
            || stored(&home, "85V0QMH5RFRNMT23").is_some_and(|record| {
                record.result_acked_sha256.as_deref() == Some(sha.as_str())
                    && record.result_pending.is_none()
            }),
            Duration::from_secs(10)
        )
        .await,
        "the retried intent converges"
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hub_committed_but_locally_unacknowledged_result_replays_the_same_intent() {
    // The Hub already holds B under STAMP, while the local record still carries a stale ack.
    let mut hub = support::start_with_result_state("B").await;
    let (_directory, home) = temp_home();
    write_result_file(&home, "959AFYE9J6R6R4MR", "B");
    seed_task(
        &home,
        "959AFYE9J6R6R4MR",
        Some(PendingResult::new(STAMP, Some("B".into()))),
        Some(result_sha256("A")),
        Some(STAMP),
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;

    let report = next_result(&mut hub).await;
    assert!(
        matches!(
            &report,
            Report::Result { text: Some(text), observed_at_ms, duplicate: true, .. }
                if text == "B" && *observed_at_ms == STAMP
        ),
        "the same intent replays and the Hub answers duplicate: {report:?}"
    );
    let sha = result_sha256("B");
    assert!(
        eventually(
            || stored(&home, "959AFYE9J6R6R4MR").is_some_and(|record| {
                record.result_acked_sha256.as_deref() == Some(sha.as_str())
                    && record.result_pending.is_none()
            }),
            Duration::from_secs(10)
        )
        .await,
        "the stale hash converges to the Hub's intended value without divergence"
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_locally_acknowledged_result_sends_nothing_after_restart() {
    let mut hub = support::start_with_result_state("B").await;
    let (_directory, home) = temp_home();
    write_result_file(&home, "DADQ3Y1PJPS5YDBK", "B");
    seed_task(
        &home,
        "DADQ3Y1PJPS5YDBK",
        None,
        Some(result_sha256("B")),
        Some(STAMP),
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;

    let quiet = tokio::time::timeout(Duration::from_millis(1_200), hub.next_report()).await;
    assert!(
        quiet.is_err(),
        "an already acknowledged Result with no pending intent is not rewritten: {quiet:?}"
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clear_intent_replays_and_keeps_the_hub_copy_cleared() {
    let mut hub = support::start_with_result_state("A").await;
    let (_directory, home) = temp_home();
    // The Harness-owned file was removed: a completed recovery found no Result.
    seed_task(
        &home,
        "QFHN0H3QZK1BT29X",
        Some(PendingResult::new(STAMP, None)),
        Some(result_sha256("A")),
        Some(STAMP),
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;

    let report = next_result(&mut hub).await;
    assert!(
        matches!(
            &report,
            Report::Result {
                text: None,
                observed_at_ms: STAMP,
                ..
            }
        ),
        "the clear intent replays with `text: null`: {report:?}"
    );
    assert!(
        eventually(
            || stored(&home, "QFHN0H3QZK1BT29X").is_some_and(|record| {
                record.result_acked_sha256.is_none() && record.result_pending.is_none()
            }),
            Duration::from_secs(10)
        )
        .await,
        "the cleared state converges and the intent is gone"
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn newer_local_content_supersedes_a_stale_pending_intent() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    // The previous intent held B, but the Harness has since written C.
    write_result_file(&home, "C7Z53M9WYRYB2GWT", "C");
    seed_task(
        &home,
        "C7Z53M9WYRYB2GWT",
        Some(PendingResult::new(STAMP, Some("B".into()))),
        None,
        Some(STAMP),
    );
    let (worker, shutdown) = start_worker(&mut hub, &home).await;

    let report = next_result(&mut hub).await;
    match &report {
        Report::Result {
            text: Some(text),
            observed_at_ms,
            ..
        } => {
            assert_eq!(
                text, "C",
                "the current local content is sent, not the stale B"
            );
            assert!(
                *observed_at_ms > STAMP,
                "stale content is replaced with a newer observation stamp: {observed_at_ms}"
            );
        }
        other => panic!("expected a Result report, got {other:?}"),
    }
    let sha = result_sha256("C");
    assert!(
        eventually(
            || stored(&home, "C7Z53M9WYRYB2GWT").is_some_and(|record| {
                record.result_acked_sha256.as_deref() == Some(sha.as_str())
                    && record.result_pending.is_none()
            }),
            Duration::from_secs(10)
        )
        .await,
        "the newer content converges"
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn result_sync_names_an_exhausted_observation_stamp() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_result_file(&home, "X77YG011BAXQHVFZ", "A");
    seed_task(&home, "X77YG011BAXQHVFZ", None, None, Some(i64::MAX));
    let (worker, shutdown) = start_worker(&mut hub, &home).await;

    let socket = home.worker_control_socket();
    let deadline = Instant::now() + Duration::from_secs(5);
    let reply = loop {
        let reply = match protocol::send(
            &socket,
            &protocol::LocalCommand::ResultSync {
                task_id: TaskId::new("X77YG011BAXQHVFZ").unwrap(),
            },
        ) {
            Ok(reply) => reply,
            Err(error) => {
                // Under a loaded test run the Worker may not have bound its control socket
                // yet; retry until the deadline instead of failing the whole scenario.
                assert!(
                    Instant::now() < deadline,
                    "the Worker control socket was never reachable: {error}"
                );
                tokio::time::sleep(Duration::from_millis(25)).await;
                continue;
            }
        };
        // The control socket is bound before the welcome handshake completes. The first
        // command may therefore arrive while the Worker is still disconnected; retry that
        // precondition only, then assert the stamp error on the live connection.
        if !reply
            .outcome
            .contains("no live Hub connection; retry later")
        {
            break reply;
        }
        assert!(
            Instant::now() < deadline,
            "the Worker never established a live connection: {reply:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    assert!(reply.local_receipt, "{reply:?}");
    assert_eq!(reply.hub_confirmed, Some(false), "{reply:?}");
    assert!(
        reply
            .outcome
            .contains("Result observation stamp is exhausted"),
        "{reply:?}"
    );
    assert!(
        !reply
            .outcome
            .contains("local Task record could not be saved"),
        "an exhausted stamp is not a local save failure: {reply:?}"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn finish_is_acked_even_when_result_is_unreadable_and_explicit_sync_still_works() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let task_id = "5NW1R63J4639X0YF";
    seed_task(&home, task_id, None, None, None);
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .update(&TaskId::new(task_id).unwrap(), |record| {
            record.mark_finish_pending();
            record.group_observed_gone = true;
        })
        .expect("settled record");
    let result_path = task_dir(&home, task_id).join("result.md");
    std::fs::create_dir(&result_path).expect("temporarily unreadable Result");

    let (worker, shutdown) = start_worker(&mut hub, &home).await;
    // Finish must reach the Hub before the Result file becomes readable.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if matches!(
                hub.next_report().await,
                Report::Lifecycle {
                    event: protocol::LifecycleEvent::Finish,
                    ..
                }
            ) {
                break;
            }
        }
    })
    .await
    .expect("Finish must not wait for Result");
    assert!(
        eventually(
            || stored(&home, task_id).is_some_and(|record| !record.finish_pending()),
            Duration::from_secs(10),
        )
        .await
    );
    std::fs::remove_dir(&result_path).expect("remove unreadable Result");
    write_result_file(&home, task_id, "recovered");
    assert!(
        tokio::time::timeout(Duration::from_millis(1200), next_result(&mut hub))
            .await
            .is_err(),
        "settled directories leave automatic polling"
    );
    let socket = home.worker_control_socket();
    let reply = tokio::task::spawn_blocking(move || {
        protocol::send(
            &socket,
            &protocol::LocalCommand::ResultSync {
                task_id: TaskId::new(task_id).unwrap(),
            },
        )
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(reply.hub_confirmed, Some(true));

    let report = tokio::time::timeout(Duration::from_secs(10), next_result(&mut hub))
        .await
        .expect("explicit Result report");
    assert!(matches!(
        report,
        Report::Result { text: Some(text), .. } if text == "recovered"
    ));
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn finish_waits_for_the_final_result_intent_to_be_saved() {
    use std::os::unix::fs::PermissionsExt;

    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let task_id = "Q2N4Z6W8R0T2V4X6";
    write_result_file(&home, task_id, "final result");
    let dir = task_dir(&home, task_id);
    let mut record = LocalTaskRecord::new(
        TaskId::new(task_id).unwrap(),
        SlotId::new("slot-1"),
        protocol::ExecutorKind::Process,
        dir.clone(),
    );
    record.mark_finish_pending();
    record.group_observed_gone = true;
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");

    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 60"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).expect("run");
    // The store is loaded; now make only local Task-record saves fail. Mode 0500 still
    // allows reading result.md, but creating the atomic temp file is denied.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).expect("chmod");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    hub.complete_handshake().await;

    // Let the report loop make several finalization attempts: Finish must not be ACKed while
    // the final Result intent cannot be durably saved.
    let deadline = Instant::now() + Duration::from_millis(1600);
    while Instant::now() < deadline {
        if let Ok(Report::Lifecycle {
            event: protocol::LifecycleEvent::Finish,
            ..
        }) = tokio::time::timeout(Duration::from_millis(200), hub.next_report()).await
        {
            panic!("Finish must wait for the final Result intent save");
        }
    }
    let before = stored(&home, task_id).expect("record");
    assert!(before.finish_pending());
    assert!(
        !before.finish_acked(),
        "a failed final Result intent save holds the Finish acknowledgment"
    );
    assert!(before.result_pending.is_none());

    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).expect("chmod");

    let mut finish_seen = false;
    let mut result_text = None;
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && !(finish_seen && result_text.is_some()) {
        match tokio::time::timeout(Duration::from_millis(500), hub.next_report()).await {
            Ok(Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            }) => {
                assert!(!finish_seen, "Finish is reported once");
                finish_seen = true;
            }
            Ok(Report::Result { text, .. }) => {
                assert!(
                    finish_seen,
                    "the Result upload follows the saved intent and Finish"
                );
                result_text = text;
            }
            Ok(_) | Err(_) => {}
        }
    }
    assert!(finish_seen, "Finish converges once the local save succeeds");
    assert_eq!(result_text.as_deref(), Some("final result"));
    assert!(
        eventually(
            || stored(&home, task_id).is_some_and(|record| record.settled()),
            Duration::from_secs(10)
        )
        .await,
        "the persisted Result intent uploads and settles the Task"
    );
    support::stop_worker(worker, shutdown).await;
}
