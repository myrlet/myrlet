//! Raw Harness stdout archive delivery from the Worker.
//!
//! The archive is the exact `events.jsonl` byte stream, compressed losslessly and uploaded
//! after handling ends. It includes unknown event types, malformed lines, and a final line
//! without a newline, and the local directory may be pruned only after Hub confirmation.
#![cfg(unix)]

use crate::support;

use std::io::Read;
use std::time::Duration;

use execution::{LocalTaskRecord, TaskStore};
use flate2::read::GzDecoder;
use protocol::ensure_private_dir;
use protocol::MyrletHome;
use protocol::{SlotId, TaskId};

const RAW: &[u8] = concat!(
    "{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"m1\",\"session_id\":\"s1\"}\n",
    "{\"type\":\"unknown\",\"nested\":{\"a\":1}}\n",
    "this is not json\n",
    "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]},\"parent_tool_use_id\":null}\n",
    "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\"",
)
.as_bytes();

const FIRST_TASK: &str = "0SEMD2FFR0CXJFQF";
const SECOND_TASK: &str = "1111111111111111";

fn seed_task(home: &MyrletHome, task_id: &str, raw: &[u8]) -> TaskId {
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    let dir = home.worker_tasks_dir().join(task_id);
    ensure_private_dir(&dir).expect("task dir");
    protocol::write_private_file_atomic(&dir.join("events.jsonl"), raw).expect("events");
    let task_id = TaskId::new(task_id).unwrap();
    let mut record = LocalTaskRecord::new(
        task_id.clone(),
        SlotId::new("slot-1"),
        protocol::ExecutorKind::Claude,
        dir,
    );
    record.started_at_ms = Some(1);
    record.mark_finish_pending_at(2);
    record.group_observed_gone = true;
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");
    task_id
}

fn seed(home: &MyrletHome) -> TaskId {
    seed_task(home, FIRST_TASK, RAW)
}

fn decompress(compressed: &[u8]) -> Vec<u8> {
    let mut raw = Vec::new();
    GzDecoder::new(compressed)
        .read_to_end(&mut raw)
        .expect("gzip stream");
    raw
}

/// The Worker uploads the exact stdout bytes once and records Hub confirmation.
#[tokio::test(flavor = "multi_thread")]
async fn the_worker_uploads_the_exact_stdout_archive_and_confirms_it() {
    let mut hub = support::start_with_claude_executor().await;
    let (_directory, home) = support::temp_home();
    let task_id = seed(&home);
    support::write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    let mut archive = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while archive.is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the Worker never uploaded the archive"
        );
        if let Ok(support::Report::Archive {
            task_id: reported,
            compressed,
            raw_length,
            raw_sha256,
        }) = tokio::time::timeout(Duration::from_millis(200), hub.next_report()).await
        {
            if reported == "0SEMD2FFR0CXJFQF" {
                archive = Some((compressed, raw_length, raw_sha256));
            }
        }
    }
    let (compressed, raw_length, raw_sha256) = archive.expect("archive");
    assert_eq!(raw_length, RAW.len() as u64);
    assert_eq!(raw_sha256, protocol::sha256_hex(RAW));
    assert_eq!(
        decompress(&compressed),
        RAW,
        "the download reproduces the exact stdout bytes"
    );

    let confirmed = support::eventually(
        || {
            support::stored_record(&home, task_id.as_str())
                .is_some_and(|record| record.archive_confirmed)
        },
        Duration::from_secs(10),
    )
    .await;
    assert!(
        confirmed,
        "the Worker persists Hub confirmation and may now prune after retention"
    );

    support::stop_worker(worker, shutdown).await;
}

/// One stalled upload holds only its own concurrency slot; another Task confirms meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_archive_put_does_not_block_another_task() {
    let mut hub = support::start_with_archive_gate(FIRST_TASK).await;
    let (_directory, home) = support::temp_home();
    seed_task(&home, FIRST_TASK, RAW);
    let second = seed_task(&home, SECOND_TASK, b"second task stdout\n");
    support::write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    let overlapped = support::eventually(
        || {
            hub.archive_attempts() >= 2
                && support::stored_record(&home, second.as_str())
                    .is_some_and(|record| record.archive_confirmed)
        },
        Duration::from_secs(10),
    )
    .await;
    assert!(
        overlapped,
        "the second Task confirms while the first Task's archive PUT is still held"
    );
    assert!(
        !support::stored_record(&home, FIRST_TASK)
            .expect("first record")
            .archive_confirmed,
        "the held Task remains unconfirmed until its PUT is released"
    );

    // The runtime must also abandon the stalled in-flight upload cleanly on shutdown.
    support::stop_worker(worker, shutdown).await;
}

/// Retryable archive failures retry after 3 s, 6 s, 12 s, and 24 s under paused time.
#[tokio::test(start_paused = true)]
async fn retryable_archive_failures_back_off_exponentially() {
    let mut hub = support::start_with_archive_failure().await;
    let (_directory, home) = support::temp_home();
    seed(&home);
    support::write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    let mut attempts = Vec::new();
    while attempts.len() < 5 {
        let (_, at) = hub.next_archive_attempt().await;
        attempts.push(at);
    }
    let gaps = attempts
        .windows(2)
        .map(|pair| pair[1].duration_since(pair[0]))
        .collect::<Vec<_>>();
    assert_eq!(
        gaps,
        vec![
            Duration::from_secs(3),
            Duration::from_secs(6),
            Duration::from_secs(12),
            Duration::from_secs(24),
        ],
        "each retryable 503 doubles that Task's retry delay"
    );
    support::stop_worker(worker, shutdown).await;
}

/// A chunk receipt that says the Hub already confirmed an archive is not enough: the Worker
/// must finalize against its current local stdout and leave it unconfirmed when they differ.
#[tokio::test(flavor = "multi_thread")]
async fn a_confirmed_hub_archive_cannot_confirm_different_local_stdout() {
    let mut hub = support::start_with_confirmed_archive(b"a different stdout stream").await;
    let (_directory, home) = support::temp_home();
    let task_id = seed(&home);
    support::write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut finalized = None;
    while finalized.is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the Worker never finalized the archive against its local stdout"
        );
        if let Ok(support::Report::Archive {
            task_id: reported,
            raw_length,
            raw_sha256,
            ..
        }) = tokio::time::timeout(Duration::from_millis(200), hub.next_report()).await
        {
            if reported == task_id.as_str() {
                finalized = Some((raw_length, raw_sha256));
            }
        }
    }
    let (raw_length, raw_sha256) = finalized.expect("finalize facts");
    assert_eq!(raw_length, RAW.len() as u64);
    assert_eq!(raw_sha256, protocol::sha256_hex(RAW));

    // The Hub rejects the mismatch. The Worker retries but must never persist confirmation
    // or delete the local stdout that still differs from the confirmed archive.
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(
        hub.archive_attempts(),
        1,
        "a permanent conflict is not recompressed"
    );
    assert!(
        !support::stored_record(&home, task_id.as_str())
            .expect("record")
            .archive_confirmed,
        "a differing local stdout must not be confirmed against the Hub archive"
    );
    assert!(
        home.worker_tasks_dir()
            .join(task_id.as_str())
            .join("events.jsonl")
            .exists(),
        "the differing local stdout is retained"
    );
    support::stop_worker(worker, shutdown).await;
}

/// An interrupted upload is retried by a fresh Worker process with no durable suppression:
/// the local stdout is retained until the Hub confirms it.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_restart_resumes_an_interrupted_archive_upload() {
    let mut hub = support::start_with_archive_failure().await;
    let (_directory, home) = support::temp_home();
    let task_id = seed(&home);
    support::write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    // The first process attempts delivery, the Hub refuses it, and nothing is confirmed.
    assert!(
        support::eventually(|| hub.archive_attempts() > 0, Duration::from_secs(10)).await,
        "the Worker attempted the archive upload"
    );
    assert!(
        !support::stored_record(&home, task_id.as_str())
            .expect("record")
            .archive_confirmed,
        "a rejected archive is not confirmed"
    );
    assert!(
        home.worker_tasks_dir()
            .join(task_id.as_str())
            .join("events.jsonl")
            .exists(),
        "the local stdout is retained after a rejected upload"
    );
    support::stop_worker(worker, shutdown).await;

    // A fresh process starts from offset zero, converges, and confirms the archive.
    hub.set_archive_fails(false);
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_restart_handshake().await;

    let confirmed = support::eventually(
        || {
            support::stored_record(&home, task_id.as_str())
                .is_some_and(|record| record.archive_confirmed)
        },
        Duration::from_secs(15),
    )
    .await;
    assert!(
        confirmed,
        "a restarted Worker confirms the archive once delivery succeeds"
    );
    support::stop_worker(worker, shutdown).await;
}

/// A start failure proves no Harness ran, so no archive upload is attempted.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_submission_uploads_no_archive() {
    let mut hub = support::start_with_claude_executor().await;
    let (_directory, home) = support::temp_home();
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    let dir = home.worker_tasks_dir().join("YHXH7PY1R6EWWC18");
    ensure_private_dir(&dir).expect("task dir");
    let task_id = TaskId::new("YHXH7PY1R6EWWC18").unwrap();
    let mut record = LocalTaskRecord::new(
        task_id.clone(),
        SlotId::new("slot-1"),
        protocol::ExecutorKind::Claude,
        dir,
    );
    record.submit_error = Some("spawn failed".to_owned());
    record.mark_finish_pending_at(2);
    record.group_observed_gone = true;
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed record");
    support::write_config(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    let mut saw_finish = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !saw_finish {
        assert!(
            tokio::time::Instant::now() < deadline,
            "Finish never arrived"
        );
        if let Ok(report) =
            tokio::time::timeout(Duration::from_millis(200), hub.next_report()).await
        {
            match report {
                support::Report::Lifecycle {
                    event: protocol::LifecycleEvent::Finish,
                    ..
                } => saw_finish = true,
                support::Report::Archive { .. } => {
                    panic!("a Task whose Harness never started must upload no archive")
                }
                _ => {}
            }
        }
    }
    support::stop_worker(worker, shutdown).await;
}
