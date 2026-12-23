//! Slow Deliverable uploads stay off the Finish/Progress report lane.
#![cfg(unix)]

use crate::support;

use std::sync::Arc;
use std::time::Duration;

use execution::{LocalTaskRecord, PendingArtifact, TaskStore, WorkerConfig};
use protocol::{ensure_private_dir, write_private_file_atomic, ExecutorKind, SlotId, TaskId};
use tokio::sync::watch;
use worker::runtime::WorkerRuntime;

const SLOW: &str = "A7P2N9Q4R6S8T1V3";
const FAST: &str = "B8Q3P1M5S7T9V2W4";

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
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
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
