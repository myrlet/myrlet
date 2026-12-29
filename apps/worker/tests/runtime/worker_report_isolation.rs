//! Slow Deliverable uploads stay off the Finish/Progress report lane.
#![cfg(unix)]

use crate::support;
use support::Report;

use std::sync::Arc;
use std::time::Duration;

use execution::{LocalTaskRecord, PendingArtifact, TaskStore, WorkerConfig};
use protocol::{
    ensure_private_dir, write_private_file_atomic, ExecutorKind, LifecycleEvent, SlotId, TaskId,
};

const SLOW: &str = "A7P2N9Q4R6S8T1V3";
const FAST: &str = "B8Q3P1M5S7T9V2W4";
const SLOW_PROGRESS: &str = "C7P2N9Q4R6S8T1V3";
const FAST_RESULT: &str = "D8Q3P1M5S7T9V2W4";
const UPLOAD_CONCURRENCY_BOUND: usize = 4;
const UPLOAD_TASKS: [&str; 10] = [
    "1000000000000001",
    "1000000000000002",
    "1000000000000003",
    "1000000000000004",
    "1000000000000005",
    "1000000000000006",
    "1000000000000007",
    "1000000000000008",
    "1000000000000009",
    "100000000000000A",
];

/// A Hub outage that leaves many Tasks owing Artifact uploads must not let the Worker open
/// an unbounded burst of concurrent PUTs when the session returns.
#[tokio::test(flavor = "multi_thread")]
async fn artifact_upload_concurrency_is_globally_bounded() {
    let mut hub = support::start_with_artifact_hold().await;
    let (_directory, home) = support::temp_home();
    let tasks = home.worker_tasks_dir();
    ensure_private_dir(&tasks).expect("tasks dir");
    let store = TaskStore::open(tasks.clone()).expect("store");
    for task_id in UPLOAD_TASKS {
        let dir = tasks.join(task_id);
        ensure_private_dir(&dir).expect("task dir");
        let staging = dir.join("artifacts");
        ensure_private_dir(&staging).expect("artifact staging dir");
        let staged = staging.join("artifact.bin");
        let bytes = task_id.as_bytes();
        write_private_file_atomic(&staged, bytes).expect("staged artifact");
        let mut record = LocalTaskRecord::new(
            TaskId::new(task_id).unwrap(),
            SlotId::new("slot-1"),
            ExecutorKind::Process,
            dir,
        );
        record.group_observed_gone = true;
        record.mark_finish_acked();
        record.deliverable_artifacts.push(PendingArtifact {
            artifact_id: "artifact_bound".into(),
            name: "bound.bin".into(),
            media_type: None,
            size_bytes: bytes.len() as u64,
            sha256: protocol::sha256_hex(bytes),
            source_round_number: None,
            staged_path: staged,
            confirmed: false,
            remove_pending: false,
        });
        store
            .register_if_absent(record)
            .expect("seed pending Artifact");
    }
    drop(store);

    support::write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    worker_sdk::credentials::save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    assert!(
        support::eventually(
            || hub.artifact_attempts() >= UPLOAD_CONCURRENCY_BOUND,
            Duration::from_secs(5),
        )
        .await,
        "the Worker started pending Artifact uploads"
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(
        hub.artifact_attempts(),
        UPLOAD_CONCURRENCY_BOUND,
        "only the bounded number of Artifact uploads may be in flight"
    );
    assert_eq!(
        hub.artifact_peak(),
        UPLOAD_CONCURRENCY_BOUND,
        "peak concurrent Artifact uploads stays at the global bound"
    );

    hub.release_artifact_uploads();
    assert!(
        support::eventually(
            || hub.committed_artifacts().len() == UPLOAD_TASKS.len(),
            Duration::from_secs(15),
        )
        .await,
        "every pending Artifact uploads after release"
    );
    assert!(
        hub.artifact_peak() <= UPLOAD_CONCURRENCY_BOUND,
        "no later upload batch exceeds the global bound"
    );
    let confirmed = support::eventually(
        || {
            UPLOAD_TASKS.iter().all(|task_id| {
                support::stored_record(&home, task_id).is_some_and(|record| {
                    record
                        .deliverable_artifacts
                        .iter()
                        .all(|artifact| artifact.confirmed)
                })
            })
        },
        Duration::from_secs(10),
    )
    .await;
    assert!(confirmed, "every uploaded Artifact is locally confirmed");
    support::stop_worker(worker, shutdown).await;
}

/// One Task's 600 s Artifact upload is held at the Hub while another Task claims, writes
/// Progress, and reports Finish. The second Task must not wait for the first upload.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_artifact_upload_does_not_delay_another_tasks_progress_or_finish() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_artifact_gate(gate.clone()).await;
    let (_directory, home) = support::temp_home();
    let tasks = home.worker_tasks_dir();
    ensure_private_dir(&tasks).expect("tasks dir");

    // Seed the slow Task as already finished except for its pending Artifact upload.
    let slow_id = TaskId::new(SLOW).unwrap();
    let slow_dir = tasks.join(SLOW);
    ensure_private_dir(&slow_dir).expect("slow task dir");
    ensure_private_dir(&slow_dir.join("artifacts")).expect("artifact staging dir");
    let staged = slow_dir.join("artifacts").join("slow.bin");
    let bytes = b"slow artifact bytes";
    write_private_file_atomic(&staged, bytes).expect("staged artifact");
    let mut slow = LocalTaskRecord::new(
        slow_id,
        SlotId::new("slot-1"),
        ExecutorKind::Process,
        slow_dir,
    );
    slow.group_observed_gone = true;
    slow.mark_finish_acked();
    slow.deliverable_artifacts.push(PendingArtifact {
        artifact_id: "artifact_slow".into(),
        name: "slow.bin".into(),
        media_type: None,
        size_bytes: bytes.len() as u64,
        sha256: protocol::sha256_hex(bytes),
        source_round_number: None,
        staged_path: staged,
        confirmed: false,
        remove_pending: false,
    });
    TaskStore::open(tasks.clone())
        .expect("store")
        .register_if_absent(slow)
        .expect("seed slow Task");

    // The second Task writes a valid Round Progress file and exits normally.
    let fast_dir = tasks.join(FAST);
    let progress =
        r#"{"progress":[{"index":1,"title":"fast step","status":"running","estimateMin":1}]}"#;
    let command = format!(
        "umask 077; mkdir -p '{dir}/rounds/1'; printf '%s' '{progress}' > '{dir}/rounds/1/progress.json'; sleep 0.25; exit 0",
        dir = fast_dir.display(),
        progress = progress,
    );
    support::write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[command.as_str()]),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    worker_sdk::credentials::save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    // The slow Artifact upload is now in flight and held at the stub Hub.
    assert!(
        support::eventually(|| hub.artifact_attempts() > 0, Duration::from_secs(5),).await,
        "the Worker started the pending Artifact upload"
    );

    hub.send_frame(support::wakeup_frame(FAST));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut saw_progress = false;
    let mut saw_finish = false;
    while !saw_finish {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "the fast Task did not report Progress/Finish while the slow upload was held"
        );
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(support::Report::Progress { task_id, .. }) if task_id == FAST => {
                saw_progress = true;
            }
            Ok(support::Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            }) if task_id == FAST => {
                saw_finish = true;
            }
            Ok(_) => {}
            Err(_) => panic!("the fast Task waited on the slow Artifact upload"),
        }
    }
    assert!(
        saw_progress,
        "the fast Task reported Progress before Finish while the Artifact upload stayed held"
    );

    // Releasing the held upload lets the original Task confirm its Artifact.
    gate.notify_one();
    let confirmed = support::eventually(
        || {
            support::stored_record(&home, SLOW).is_some_and(|record| {
                record
                    .deliverable_artifacts
                    .iter()
                    .any(|artifact| artifact.confirmed)
            })
        },
        Duration::from_secs(5),
    )
    .await;
    assert!(confirmed, "the held Artifact upload confirms after release");
    support::stop_worker(worker, shutdown).await;
}

/// One Task's held fallback Progress write must not delay another Task's Result or Finish.
#[tokio::test(flavor = "multi_thread")]
async fn held_progress_does_not_delay_another_tasks_result_or_finish() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_progress_gate(Arc::clone(&gate)).await;
    let (_directory, home) = support::temp_home();
    let tasks = home.worker_tasks_dir();
    ensure_private_dir(&tasks).expect("tasks dir");

    // Seed a Task with an open Round and Progress file so the fallback loop posts it.
    let slow_dir = tasks.join(SLOW_PROGRESS);
    ensure_private_dir(&slow_dir).expect("slow task dir");
    ensure_private_dir(&slow_dir.join("rounds")).expect("rounds dir");
    ensure_private_dir(&slow_dir.join("rounds/1")).expect("round dir");
    let progress =
        r#"{"progress":[{"index":1,"title":"held step","status":"running","estimateMin":1}]}"#;
    write_private_file_atomic(
        &slow_dir.join("rounds/1/progress.json"),
        progress.as_bytes(),
    )
    .expect("progress file");
    let mut slow = LocalTaskRecord::new(
        TaskId::new(SLOW_PROGRESS).unwrap(),
        SlotId::new("slot-1"),
        ExecutorKind::Process,
        slow_dir,
    );
    slow.rounds.push(execution::LocalRound::new(1, 1));
    TaskStore::open(tasks.clone())
        .expect("store")
        .register_if_absent(slow)
        .expect("seed slow Task");

    // The second Task writes a Result and exits normally while the Progress gate is held.
    let fast_dir = tasks.join(FAST_RESULT);
    let command = format!(
        "umask 077; printf '%s' 'fast result while progress is held' > '{}/result.md'; exit 0",
        fast_dir.display()
    );
    support::write_config(
        &home,
        &support::process_yaml(&hub.url, 2, &[command.as_str()]),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    worker_sdk::credentials::save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let (worker, shutdown) = support::spawn_configured(&home);
    hub.complete_handshake().await;

    let progress_deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let remaining = progress_deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "the fallback Progress request was never held"
        );
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Progress { task_id, .. }) if task_id == SLOW_PROGRESS => break,
            Ok(_) => {}
            Err(_) => panic!("the fallback Progress request was never held"),
        }
    }

    hub.send_frame(support::wakeup_frame(FAST_RESULT));
    let report_deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut saw_result = false;
    let mut saw_finish = false;
    while !(saw_result && saw_finish) {
        let remaining = report_deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "the fast Task waited on held Progress (result={saw_result}, finish={saw_finish})"
        );
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Result {
                task_id,
                text: Some(text),
                ..
            }) if task_id == FAST_RESULT => {
                assert_eq!(text, "fast result while progress is held");
                saw_result = true;
            }
            Ok(Report::Lifecycle {
                task_id,
                event: LifecycleEvent::Finish,
                ..
            }) if task_id == FAST_RESULT => saw_finish = true,
            Ok(_) => {}
            Err(_) => panic!(
                "the fast Task waited on held Progress (result={saw_result}, finish={saw_finish})"
            ),
        }
    }

    gate.notify_one();
    support::stop_worker(worker, shutdown).await;
}
