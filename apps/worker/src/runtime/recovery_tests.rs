use std::fs;
use std::time::Duration;

use execution::{LocalRound, LocalTaskRecord, Probe, ProcessIdentity};
use protocol::{
    ensure_private_dir, ExecutionRef, ExecutorKind, LifecycleEvent, MyrletHome, RoundEndReason,
    SlotId, TaskId, WorkerId,
};
use tokio::time::{sleep, timeout};

use crate::runtime::{WorkerConfig, WorkerCredentials, WorkerRuntime, REPORT_POLL};

enum Fault {
    Read,
    SettleSave,
}

#[tokio::test]
async fn unresolved_managed_watcher_hands_the_slot_back_to_the_probe() {
    let directory = tempfile::tempdir().unwrap();
    let home = MyrletHome::resolve(Some(directory.path())).unwrap();
    ensure_private_dir(&home.worker_dir()).unwrap();
    protocol::write_private_file_atomic(
        &home.worker_config(),
        b"hub: http://127.0.0.1:1\nslots: 1\nexecutors:\n  - kind: process\n",
    )
    .unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let credentials = WorkerCredentials {
        worker_id: WorkerId::new("0000000000000000").unwrap(),
        credential: "test-worker-credential".to_owned(),
    };
    let runtime = WorkerRuntime::new(home.clone(), config, credentials).unwrap();
    let core = runtime.core;
    let id = TaskId::new("0000000000000001").unwrap();
    let dir = home.worker_tasks_dir().join(id.as_str());
    ensure_private_dir(&dir).unwrap();

    let mut child = tokio::process::Command::new("sleep")
        .arg("30")
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let identity = ProcessIdentity::capture(child.id().unwrap()).unwrap();
    let execution_ref = ExecutionRef::new(identity.encode());
    let mut record = LocalTaskRecord::new(
        id.clone(),
        SlotId::new("slot-1"),
        ExecutorKind::Process,
        dir,
    );
    record.execution_ref = Some(execution_ref.clone());
    core.store.register_if_absent(record).unwrap();
    core.registry.entry(&id).set_runner_managed();

    let exit_handler = tokio::spawn(core.clone().run_exit_handler());
    let probe = tokio::spawn(core.clone().run_slot_probe());
    core.on_exit
        .send(execution::HandlingEnded {
            reason: RoundEndReason::Terminated,
            exit_success: None,
            task_id: id.clone(),
            execution_ref,
            group_gone: false,
        })
        .await
        .unwrap();

    timeout(Duration::from_secs(2), async {
        while core.registry.entry(&id).runner_managed() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the unresolved watcher releases managed ownership");
    assert_eq!(execution::probe_identity(&identity), Probe::Alive);
    let pending = core.store.get(&id).unwrap();
    assert!(!pending.group_observed_gone);
    assert!(!pending.finish_pending());
    assert!(core.store.pending_group_probe(&id).is_some());

    child.kill().await.unwrap();
    let finished = timeout(Duration::from_secs(3), async {
        loop {
            let record = core.store.get(&id).unwrap();
            if record.group_observed_gone && record.finish_pending() {
                break record;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the Slot probe reconciles the group after it disappears");
    assert!(finished.lifecycle_is_finishing());

    probe.abort();
    exit_handler.abort();
}

#[tokio::test]
async fn dead_shim_retries_unreadable_native_records() {
    recover_after(Fault::Read).await;
}

#[tokio::test]
async fn dead_shim_retries_failed_settle_save() {
    recover_after(Fault::SettleSave).await;
}

async fn recover_after(fault: Fault) {
    let directory = tempfile::tempdir().unwrap();
    let home = MyrletHome::resolve(Some(directory.path())).unwrap();
    ensure_private_dir(&home.worker_dir()).unwrap();
    protocol::write_private_file_atomic(
        &home.worker_config(),
        b"hub: http://127.0.0.1:1\nslots: 2\nexecutors:\n  - kind: claude\n    path: /bin/sh\n",
    )
    .unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let credentials = WorkerCredentials {
        worker_id: WorkerId::new("0000000000000000").unwrap(),
        credential: "test-worker-credential".to_owned(),
    };
    let id = TaskId::new("0000000000000001").unwrap();
    let dir = home.worker_tasks_dir().join(id.as_str());
    let runtime = WorkerRuntime::new(home, config, credentials).unwrap();
    let core = runtime.core;
    ensure_private_dir(&dir).unwrap();
    let mut record = LocalTaskRecord::new(
        id.clone(),
        SlotId::new("slot-1"),
        ExecutorKind::Claude,
        dir.clone(),
    );
    record.execution_ref = Some(ExecutionRef::new("pg:previous-boot:123:1"));
    record.shim_pid = Some(1);
    record.shim_socket = Some(dir.join("shim.sock"));
    record.rounds.push(LocalRound {
        start_offset: Some(0),
        ..LocalRound::new(1, 1)
    });
    let events = record.events_path();
    let native =
        br#"{"type":"assistant","message":{"content":[{"type":"text","text":"native answer"}]}}
{"type":"result","subtype":"success","is_error":false,"result":"native answer"}
"#;
    fs::write(&events, native).unwrap();
    core.store.register_if_absent(record).unwrap();

    // Keep the open Round in the store. Only its Settle needs a write during replay.
    let blocked = match fault {
        Fault::Read => events,
        Fault::SettleSave => dir.join("task.json"),
    };
    let saved = dir.join("saved");
    fs::rename(&blocked, &saved).unwrap();
    match fault {
        Fault::Read => std::os::unix::fs::symlink(&dir, &blocked).unwrap(),
        Fault::SettleSave => fs::create_dir(&blocked).unwrap(),
    }
    timeout(Duration::from_secs(3), core.clone().recover())
        .await
        .unwrap();
    let probe = tokio::spawn(core.clone().run_slot_probe());
    sleep(REPORT_POLL * 2).await;
    let pending = core.store.get(&id).unwrap();
    assert!(pending.open_round().is_some());
    assert!(!pending.group_observed_gone);
    assert!(!pending.finish_pending());
    assert!(pending.lifecycle.head().is_none());
    assert!(core.registry.entry(&id).runner_managed());

    if matches!(fault, Fault::SettleSave) {
        fs::remove_dir(&blocked).unwrap();
    }
    fs::rename(saved, blocked).unwrap();
    let mut record = timeout(Duration::from_secs(8), async {
        loop {
            let record = core.store.get(&id).unwrap();
            if record.lifecycle_is_finishing() {
                break record;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    probe.abort();
    assert_eq!(
        record.rounds[0].result_text.as_deref(),
        Some("native answer")
    );
    assert_eq!(record.rounds[0].end_offset, Some(native.len() as u64));
    assert_eq!(
        record.lifecycle.acknowledge(1),
        Some(LifecycleEvent::Settle {
            round_number: 1,
            reason: RoundEndReason::Idle,
        })
    );
    assert_eq!(
        record.lifecycle.acknowledge(2),
        Some(LifecycleEvent::Finish)
    );
    assert!(record.lifecycle.head().is_none());
}
