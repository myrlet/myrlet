//! Hard-kill recovery for uploads accepted by the Hub before the Worker could persist their
//! local outcome: an Activity prefix with no checkpoint and an Artifact PUT with no receipt.
#![cfg(unix)]

use crate::support;

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use execution::{LocalTaskRecord, PendingArtifact, TaskStore, WorkerConfig};
use protocol::{
    ensure_private_dir, write_private_file_atomic, ActivityData, ExecutorKind, LifecycleEvent,
    MyrletHome, RunEndOutcome, SlotId, TaskId,
};
use support::{ArtifactUpload, Report, StubHub};

const ACTIVITY_TASK: &str = "H4K7M2N9P3Q8R5S6";
const ARTIFACT_TASK: &str = "J5M8N3P6Q2R9S7T4";
const ARTIFACT_ID: &str = "art_crash_recovery";
const ARTIFACT_NAME: &str = "report.bin";
const ARTIFACT_BYTES: &[u8] = b"artifact bytes committed before the lost response\n";
const OBSERVED_START_MS: i64 = 1_700_000_000_123;
const OBSERVED_END_MS: i64 = 1_700_000_060_456;

struct WorkerProcess {
    child: Child,
    stderr: std::path::PathBuf,
}

impl WorkerProcess {
    fn spawn(root: &Path, stderr: &Path) -> Self {
        let log = std::fs::File::create(stderr).expect("create worker stderr log");
        let child = Command::new(env!("CARGO_BIN_EXE_worker"))
            .env("MYRLET_HOME", root)
            .env_remove("MYRLET_WORKER_EXECUTION_BOUNDARY")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("spawn worker");
        Self {
            child,
            stderr: stderr.to_path_buf(),
        }
    }

    fn crash(&mut self) {
        let pid = self.child.id() as i32;
        // SAFETY: kill takes a PID and signal and dereferences nothing.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        let status = self.child.wait().expect("reap crashed worker");
        assert!(!status.success(), "the Worker was killed abruptly");
    }

    fn stop(&mut self) {
        let pid = self.child.id() as i32;
        // SAFETY: kill takes a PID and signal and dereferences nothing.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().expect("poll worker") {
                assert!(
                    status.success(),
                    "the restarted Worker exited uncleanly: {}",
                    self.stderr()
                );
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("the Worker did not stop: {}", self.stderr());
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(&self.stderr).unwrap_or_default()
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn write_runtime_files(home: &MyrletHome, yaml: &str) {
    support::write_config(home, yaml);
    let config = WorkerConfig::load(&home.worker_config()).expect("worker config");
    worker_sdk::credentials::save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("worker credentials");
}

fn seed_pending_activity_task(home: &MyrletHome) -> std::path::PathBuf {
    let task_dir = home.worker_tasks_dir().join(ACTIVITY_TASK);
    let events_path = task_dir.join("events.jsonl");
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    ensure_private_dir(&task_dir).expect("task dir");
    let events = concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"one"}]},"parent_tool_use_id":null}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"two"}]},"parent_tool_use_id":null}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"three"}]},"parent_tool_use_id":null}"#,
        "\n",
        r#"{"type":"result","subtype":"success","is_error":false,"session_id":"session-a"}"#,
        "\n",
    );
    protocol::write_private_file_atomic(&events_path, events.as_bytes()).expect("events");
    let mut record = LocalTaskRecord::new(
        TaskId::new(ACTIVITY_TASK).unwrap(),
        SlotId::new("slot-1"),
        ExecutorKind::Claude,
        task_dir,
    );
    record.execution_ref = None;
    record.started_at_ms = Some(OBSERVED_START_MS);
    record.mark_finish_pending_at(OBSERVED_END_MS);
    record.group_observed_gone = true;
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed activity task");
    events_path
}

fn seed_pending_artifact_task(home: &MyrletHome) -> std::path::PathBuf {
    let task_dir = home.worker_tasks_dir().join(ARTIFACT_TASK);
    let artifacts_dir = task_dir.join("artifacts");
    let staged_path = artifacts_dir.join(ARTIFACT_ID);
    ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    ensure_private_dir(&task_dir).expect("task dir");
    ensure_private_dir(&artifacts_dir).expect("artifacts dir");
    write_private_file_atomic(&staged_path, ARTIFACT_BYTES).expect("stage artifact");
    let mut record = LocalTaskRecord::new(
        TaskId::new(ARTIFACT_TASK).unwrap(),
        SlotId::new("slot-1"),
        ExecutorKind::Process,
        task_dir,
    );
    record.group_observed_gone = true;
    record.mark_finish_acked();
    record.deliverable_artifacts.push(PendingArtifact {
        artifact_id: ARTIFACT_ID.into(),
        name: ARTIFACT_NAME.into(),
        media_type: None,
        size_bytes: ARTIFACT_BYTES.len() as u64,
        sha256: protocol::sha256_hex(ARTIFACT_BYTES),
        source_round_number: None,
        staged_path: staged_path.clone(),
        confirmed: false,
        remove_pending: false,
    });
    TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed artifact task");
    staged_path
}

async fn next_accepted_activity(
    hub: &mut StubHub,
) -> (Vec<protocol::ActivityItem>, Option<protocol::RunRecord>) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Report::Activity {
                accepted: true,
                items,
                run,
                ..
            } = hub.next_report().await
            {
                break (items, run);
            }
        }
    })
    .await
    .expect("the Worker uploaded Activity")
}

#[tokio::test(flavor = "multi_thread")]
async fn activity_accepted_before_a_crash_replays_without_duplicate_drift() {
    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_activity_gate(gate.clone()).await;
    let (directory, home) = support::temp_home();
    let events_path = seed_pending_activity_task(&home);
    write_runtime_files(&home, &support::claude_yaml(&hub.url, 1, "/bin/true"));

    let mut first =
        WorkerProcess::spawn(directory.path(), &directory.path().join("worker-1.stderr"));
    hub.complete_handshake().await;
    let (first_items, first_run) = next_accepted_activity(&mut hub).await;
    assert_eq!(
        first_items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        vec![0, 1, 2],
        "the full prefix was accepted before the crash"
    );
    assert_eq!(hub.activity_commits().len(), 1);
    assert!(hub.activity_commits()[0].changed);
    assert!(!events_path.with_file_name("activity.json").exists());

    first.crash();
    let activity_path = events_path.with_file_name("activity.json");
    assert!(
        !activity_path.exists(),
        "the killed Worker never persisted a checkpoint for the accepted prefix"
    );
    gate.notify_one();

    let mut restarted =
        WorkerProcess::spawn(directory.path(), &directory.path().join("worker-2.stderr"));
    hub.complete_restart_handshake().await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut replay = None;
    let mut finished = false;
    while tokio::time::Instant::now() < deadline && (replay.is_none() || !finished) {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Activity {
                accepted: true,
                items,
                run,
                ..
            }) => {
                assert!(replay.is_none(), "the replay was uploaded once");
                replay = Some((items, run));
            }
            Ok(Report::Lifecycle {
                task_id,
                event: LifecycleEvent::Finish,
                ..
            }) if task_id == ACTIVITY_TASK => finished = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(finished, "the restarted Worker converged Finish");
    let (replay_items, replay_run) = replay.expect("the restarted Worker replayed Activity");
    assert_eq!(replay_items, first_items);
    assert_eq!(replay_run, first_run);
    assert!(
        support::eventually(
            || {
                let finished = support::stored_record(&home, ACTIVITY_TASK)
                    .is_some_and(|record| record.finish_acked());
                finished && activity_path.exists()
            },
            Duration::from_secs(5),
        )
        .await,
        "the restarted Worker persisted the replayed checkpoint and Finish acknowledgement"
    );
    restarted.stop();

    let commits = hub.activity_commits();
    assert_eq!(
        commits,
        vec![
            support::ActivityCommit {
                task_id: ACTIVITY_TASK.into(),
                stored: 3,
                changed: true,
            },
            support::ActivityCommit {
                task_id: ACTIVITY_TASK.into(),
                stored: 3,
                changed: false,
            },
        ],
        "the exact replay was acknowledged without a second store change"
    );
    let committed = hub.committed_activity(ACTIVITY_TASK);
    assert_eq!(
        committed.iter().map(|item| item.seq).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    let texts: Vec<&str> = committed
        .iter()
        .filter_map(|item| match &item.data {
            ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["one", "two", "three"]);

    let run = first_run.expect("the run record was present");
    assert_eq!(run.session_id.as_deref(), Some("session-a"));
    assert_eq!(run.started_at_ms, Some(OBSERVED_START_MS));
    assert_eq!(run.ended_at_ms, Some(OBSERVED_END_MS));
    assert_eq!(run.end_outcome, Some(RunEndOutcome::Completed));

    let checkpoint = execution::load_activity_checkpoint(&activity_path)
        .expect("the replay persisted an Activity checkpoint");
    assert_eq!(
        checkpoint.offset,
        std::fs::metadata(&events_path)
            .expect("events metadata")
            .len()
    );
    assert_eq!(checkpoint.next_seq, 3);
    assert!(checkpoint.pending.is_empty());
    assert_eq!(checkpoint.facts.session_id.as_deref(), Some("session-a"));
    assert_eq!(checkpoint.facts.end_outcome, Some(RunEndOutcome::Completed));
}

#[tokio::test(flavor = "multi_thread")]
async fn artifact_commit_lost_reply_replays_idempotently_after_a_crash() {
    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_artifact_gate(gate.clone()).await;
    let (directory, home) = support::temp_home();
    let staged_path = seed_pending_artifact_task(&home);
    write_runtime_files(&home, &support::process_yaml(&hub.url, 1, &["sleep 60"]));

    let mut first =
        WorkerProcess::spawn(directory.path(), &directory.path().join("worker-1.stderr"));
    hub.complete_handshake().await;
    assert!(
        support::eventually(
            || hub.artifact_uploads().len() == 1,
            Duration::from_secs(10),
        )
        .await,
        "the Worker uploaded the pending Artifact"
    );
    let first_upload = hub.artifact_uploads().pop().expect("first upload");
    assert_eq!(hub.committed_artifacts(), vec![first_upload.clone()]);
    assert!(staged_path.exists());
    assert!(
        support::stored_record(&home, ARTIFACT_TASK).is_some_and(|record| {
            record.deliverable_artifacts.len() == 1 && !record.deliverable_artifacts[0].confirmed
        })
    );

    first.crash();
    assert!(
        staged_path.exists(),
        "the staged bytes survived the crash before confirmation"
    );
    assert!(
        support::stored_record(&home, ARTIFACT_TASK).is_some_and(|record| {
            record.deliverable_artifacts.len() == 1 && !record.deliverable_artifacts[0].confirmed
        })
    );
    gate.notify_one();

    let mut restarted =
        WorkerProcess::spawn(directory.path(), &directory.path().join("worker-2.stderr"));
    hub.complete_restart_handshake().await;
    assert!(
        support::eventually(
            || {
                let confirmed =
                    support::stored_record(&home, ARTIFACT_TASK).is_some_and(|record| {
                        record.deliverable_artifacts.len() == 1
                            && record.deliverable_artifacts[0].confirmed
                            && !record.deliverable_artifacts[0].remove_pending
                    });
                confirmed && !staged_path.exists() && hub.artifact_uploads().len() == 2
            },
            Duration::from_secs(15),
        )
        .await,
        "the restarted Worker confirmed the Artifact and released its staged copy"
    );
    restarted.stop();

    let uploads: Vec<ArtifactUpload> = hub.artifact_uploads();
    assert_eq!(uploads.len(), 2);
    assert_eq!(uploads[0], first_upload);
    assert_eq!(
        uploads[1], first_upload,
        "the restart reused the Artifact ID, metadata, and bytes"
    );
    assert_eq!(first_upload.artifact_id, ARTIFACT_ID);
    assert_eq!(first_upload.metadata.name, ARTIFACT_NAME);
    assert_eq!(
        first_upload.metadata.size_bytes,
        ARTIFACT_BYTES.len() as u64
    );
    assert_eq!(
        first_upload.metadata.sha256,
        protocol::sha256_hex(ARTIFACT_BYTES)
    );
    assert_eq!(first_upload.bytes, ARTIFACT_BYTES);
    assert_eq!(hub.committed_artifacts(), vec![first_upload]);

    let record = support::stored_record(&home, ARTIFACT_TASK).expect("stored Task");
    assert_eq!(record.deliverable_artifacts.len(), 1);
    assert_eq!(record.deliverable_artifacts[0].artifact_id, ARTIFACT_ID);
    assert!(record.deliverable_artifacts[0].confirmed);
    assert!(!staged_path.exists());
}
