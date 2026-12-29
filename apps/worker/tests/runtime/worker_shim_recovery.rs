//! A Worker shutdown preserves a live per-Task shim and its Harness; the next Worker process
//! reconnects `shim.sock`, restores live control, and resumes observation.
#![cfg(unix)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::support::{self, control_reply, turns_received, write_fake_claude, Report};
use execution::{Probe, ProcessIdentity, WorkerConfig};
use protocol::ExecutorKind;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::watch;
use worker_sdk::credentials::save_credentials;

const TASK: &str = "5Y2FDVP30BKSZ7H8";

fn config_for(hub_url: &str, program: &str) -> String {
    format!("hub: {hub_url}\nshutdownTimeoutMs: 5000\nslots: 1\nexecutors:\n  - kind: claude\n    path: {program}\n")
}

async fn start_worker(
    home: &protocol::MyrletHome,
    yaml: &str,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    watch::Sender<bool>,
) {
    support::write_config(home, yaml);
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    support::spawn_configured(home)
}

/// Drive wakeups until the Worker claims `TASK`.
async fn claim_task(hub: &mut support::StubHub) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK => break,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker did not claim the Task"),
        }
    }
}

async fn claim_and_wait_idle(hub: &mut support::StubHub, home: &protocol::MyrletHome) {
    claim_task(hub).await;
    let dir = home.worker_tasks_dir().join(TASK);
    assert!(
        support::eventually(
            || support::stored_record(home, TASK).is_some_and(|record| {
                record.execution_ref.is_some()
                    && record.shim_socket.is_some()
                    && !record.rounds.is_empty()
                    && record.rounds.iter().all(|r| r.ended_at_ms.is_some())
            }),
            Duration::from_secs(15),
        )
        .await,
        "the startup turn settled to a usable manual idle"
    );
    assert!(turns_received(&dir) >= 1);
}

fn task_control(request_id: &str, operation: &str, message: Option<&str>) -> serde_json::Value {
    let mut payload = serde_json::json!({
        "taskId": TASK,
        "requestId": request_id,
        "operation": operation,
    });
    if let Some(message) = message {
        payload["message"] = serde_json::json!(message);
    }
    support::hub_frame("task.control", payload)
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_shutdown_preserves_idle_shim_and_new_worker_reconnects_control() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude(&fake);
    let yaml = config_for(&hub.url, &fake.display().to_string()).replace("slots: 1", "slots: 2");

    // A recovered Process with an acknowledged timeout answer still owns its group.
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = child.id();
    let _guard = support::KillOnDrop(pid as i32);
    let group = ProcessIdentity::capture(pid).unwrap();
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    let process_id = protocol::TaskId::new("0000000000000002").unwrap();
    let answer = execution::CancelReport {
        state: protocol::CancelState::Uncertain,
        reason: Some("timeout".into()),
        acked: true,
    };
    {
        let store = execution::TaskStore::open(home.worker_tasks_dir()).unwrap();
        let mut process = execution::LocalTaskRecord::new(
            process_id.clone(),
            protocol::SlotId::new("slot-2"),
            ExecutorKind::Process,
            store.task_dir(&process_id).unwrap(),
        );
        process.execution_ref = Some(protocol::ExecutionRef::new(group.encode()));
        process.cancel = Some(answer.clone());
        assert!(store.register_if_absent(process).unwrap());
    }

    let (worker, shutdown) = start_worker(&home, &yaml).await;
    hub.complete_handshake().await;
    claim_and_wait_idle(&mut hub, &home).await;
    let record = support::stored_record(&home, TASK).expect("record");
    let execution_ref = record.execution_ref.as_ref().expect("execution ref");
    let identity = ProcessIdentity::parse(execution_ref.as_str()).expect("pg identity");
    let shim_socket = record.shim_socket.clone().expect("shim socket");
    assert!(shim_socket.exists());
    let dir = home.worker_tasks_dir().join(TASK);

    assert_eq!(execution::probe_identity(&group), Probe::Alive);
    let append = task_control("retry", "append", Some("before restart"));
    hub.send_frame(append.clone());
    let first = control_reply(&mut hub, "retry", Duration::from_secs(10)).await;
    assert_eq!(first["outcome"], "accepted", "{first}");
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK).is_some_and(|record| {
                record.rounds.len() == 2 && record.open_round().is_none()
            }),
            Duration::from_secs(15),
        )
        .await
    );
    assert_eq!(turns_received(&dir), 2);

    // Worker shutdown leaves the Harness and shim alive, with no fabricated Finish.
    shutdown.send(true).expect("shutdown");
    let result = tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("worker stops promptly")
        .expect("worker task");
    assert!(result.is_ok(), "clean shutdown: {result:?}");
    assert_eq!(
        execution::probe_identity(&identity),
        Probe::Alive,
        "the idle Harness survives Worker shutdown"
    );
    assert!(
        support::process_alive(record.shim_pid.expect("shim pid") as i32),
        "the shim survives Worker shutdown"
    );
    let status = tokio::time::timeout(Duration::from_secs(5), async {
        let mut stream = tokio::net::UnixStream::connect(&shim_socket).await.unwrap();
        stream.write_all(b"{\"op\":\"status\"}\n").await.unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).await.unwrap();
        serde_json::from_str::<serde_json::Value>(&line).unwrap()
    })
    .await
    .expect("shim still serves the adopted group after shutdown");
    assert_eq!(status["status"]["alive"], true);
    assert_eq!(status["status"]["pgid"], identity.pgid);
    assert_eq!(status["status"]["executionRef"], execution_ref.as_str());
    assert!(!hub.saw_finish(), "shutdown fabricates no Finish");

    assert!(!support::process_alive(pid as i32));
    let process = support::stored_record(&home, process_id.as_str()).unwrap();
    assert_eq!(process.cancel, Some(answer));

    // A new Worker on the same home reconnects the live shim.
    let (worker, shutdown) = start_worker(&home, &yaml).await;
    hub.complete_restart_handshake().await;
    let live = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
            if frame["kind"] == "worker.heartbeat"
                && frame["payload"]["liveTaskIds"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(TASK)))
            {
                return;
            }
        }
    })
    .await;
    assert!(
        live.is_ok(),
        "the recovered heartbeat restores liveTaskIds / ControlAvailable"
    );

    // Model a lost reply. Retry while idle, when a second write would start another turn.
    hub.send_frame(append);
    let retry = control_reply(&mut hub, "retry", Duration::from_secs(10)).await;
    assert_eq!(retry, first);
    hub.send_frame(task_control("retry", "append", Some("changed")));
    let reused = control_reply(&mut hub, "retry", Duration::from_secs(10)).await;
    assert_eq!(reused["outcome"], "rejected");
    assert_eq!(reused["reason"], "requestIdReused");

    // A fresh ID still opens exactly one new Round on the same process.
    hub.send_frame(task_control(
        "req_resume_append",
        "append",
        Some("resume after restart"),
    ));
    let reply = control_reply(&mut hub, "req_resume_append", Duration::from_secs(10)).await;
    assert_eq!(reply["outcome"], "accepted", "{reply}");
    assert!(
        support::eventually(|| turns_received(&dir) >= 3, Duration::from_secs(10)).await,
        "the appended message reached the surviving Harness"
    );
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK).is_some_and(|record| {
                record.rounds.len() >= 3
                    && record
                        .rounds
                        .iter()
                        .all(|round| round.ended_at_ms.is_some())
            }),
            Duration::from_secs(15),
        )
        .await,
        "the third Round settled after reconnect"
    );

    assert_eq!(turns_received(&dir), 3);

    // Close drains through the surviving native stdin and converges Finish.
    hub.send_frame(task_control("req_resume_close", "close", None));
    let reply = control_reply(&mut hub, "req_resume_close", Duration::from_secs(10)).await;
    assert_eq!(reply["outcome"], "accepted", "{reply}");
    let finish = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            } = hub.next_report().await
            {
                if task_id == TASK {
                    return;
                }
            }
        }
    })
    .await;
    assert!(finish.is_ok(), "the recovered execution closes to Finish");

    shutdown.send(true).expect("shutdown");
    let restarted = tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("restarted worker stops")
        .expect("worker task");
    assert!(restarted.is_ok(), "clean restarted shutdown: {restarted:?}");
}

const RUNNING_HARNESS: &str = r#"#!/bin/sh
umask 077
IFS= read -r line
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"before restart"}]}}\n'
while [ ! -f release ]; do sleep 0.02; done
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"after restart"}]}}\n'
printf '# Working result\n\nproduced during disconnect\n' > result.md
mkdir -p rounds/1
printf '{"progress":[{"index":1,"title":"caught up","status":"done","estimateMin":1}]}\n' > rounds/1/progress.json
printf '{"type":"result","subtype":"success","is_error":false,"result":"round one result"}\n'
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*)
      printf '{"type":"assistant","message":{"content":[{"type":"text","text":"second turn"}]}}\n'
      printf '{"type":"result","subtype":"success","is_error":false,"result":"round two result"}\n'
      ;;
  esac
done
"#;

#[tokio::test(flavor = "multi_thread")]
async fn closing_survives_restart_before_and_after_its_ack() {
    use protocol::{LifecycleEvent, RoundEndReason, TaskId};
    use std::os::unix::fs::PermissionsExt;

    for acked in [false, true] {
        let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
        let (directory, home) = support::temp_home();
        let fake = directory.path().join("claude");
        std::fs::write(&fake, RUNNING_HARNESS).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let yaml = config_for(&hub.url, &fake.display().to_string());
        let (worker, shutdown) = start_worker(&home, &yaml).await;
        hub.complete_handshake().await;
        hub.send_frame(support::wakeup_frame(TASK));
        assert!(matches!(hub.next_report().await, Report::Claim { .. }));
        let timeout = Duration::from_secs(15);
        let drained = || {
            support::stored_record(&home, TASK)
                .is_some_and(|r| r.open_round().is_some() && r.lifecycle.head().is_none())
        };
        assert!(support::eventually(drained, timeout).await);
        if acked {
            hub.send_frame(task_control("req_drain", "close", None));
            let reply = control_reply(&mut hub, "req_drain", timeout).await;
            assert_eq!(reply["outcome"], "accepted");
            assert!(support::eventually(drained, timeout).await);
        }
        support::stop_worker(worker, shutdown).await;
        if !acked {
            // Seed the exact crash boundary after checkpoint but before network delivery.
            let store = execution::TaskStore::open(home.worker_tasks_dir()).unwrap();
            store
                .update(&TaskId::new(TASK).unwrap(), |r| {
                    r.lifecycle
                        .enqueue(LifecycleEvent::Closing, protocol::now_ms());
                })
                .unwrap()
                .unwrap();
        }

        let dir = home.worker_tasks_dir().join(TASK);
        let (worker, shutdown) = start_worker(&home, &yaml).await;
        hub.complete_restart_handshake().await;
        std::fs::write(dir.join("release"), b"go").unwrap();
        let events = tokio::time::timeout(timeout, async {
            let mut events = Vec::new();
            loop {
                if let Report::Lifecycle { event, seq, .. } = hub.next_report().await {
                    let finished = matches!(event, LifecycleEvent::Finish);
                    events.push((seq, event));
                    if finished {
                        return events;
                    }
                }
            }
        })
        .await
        .expect("Closing drains the live shim to Finish");
        assert!(
            matches!(
                events.as_slice(),
                [
                    (1, LifecycleEvent::Begin { .. }),
                    (2, LifecycleEvent::Closing),
                    (
                        3,
                        LifecycleEvent::Settle {
                            round_number: 1,
                            reason: RoundEndReason::Closed
                        }
                    ),
                    (4, LifecycleEvent::Finish)
                ]
            ),
            "{events:?}"
        );
        assert!(
            support::eventually(
                || support::stored_record(&home, TASK)
                    .is_some_and(|r| r.finish_acked() && !r.occupies_slot()),
                timeout,
            )
            .await
        );
        support::stop_worker(worker, shutdown).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn new_worker_catches_up_disconnect_window_and_restores_live_control() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, home) = support::temp_home();
    let fake = directory.path().join("claude");
    std::fs::write(&fake, RUNNING_HARNESS).expect("write script");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let yaml = config_for(&hub.url, &fake.display().to_string());

    let (worker, shutdown) = start_worker(&home, &yaml).await;
    hub.complete_handshake().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK => break,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker did not claim the Task"),
        }
    }
    let dir = home.worker_tasks_dir().join(TASK);
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK).is_some_and(|record| {
                record.execution_ref.is_some()
                    && record
                        .rounds
                        .iter()
                        .any(|round| round.number == 1 && round.ended_at_ms.is_none())
            }) && std::fs::read_to_string(dir.join("events.jsonl"))
                .is_ok_and(|events| events.contains("before restart")),
            Duration::from_secs(15),
        )
        .await,
        "Round 1 is open and the Harness emitted its first output"
    );
    let record = support::stored_record(&home, TASK).expect("record");
    let identity = ProcessIdentity::parse(record.execution_ref.as_ref().expect("ref").as_str())
        .expect("pg identity");
    let shim_socket = record.shim_socket.clone().expect("shim socket");

    shutdown.send(true).expect("shutdown");
    let stopped = tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("worker stops")
        .expect("worker task");
    assert!(stopped.is_ok(), "clean shutdown: {stopped:?}");
    assert_eq!(execution::probe_identity(&identity), Probe::Alive);
    assert!(shim_socket.exists());

    // The Harness keeps running and produces the completion while no Worker is alive.
    std::fs::write(dir.join("release"), b"go").expect("release harness");
    assert!(
        support::eventually(
            || std::fs::read_to_string(dir.join("events.jsonl"))
                .is_ok_and(|events| events.contains("after restart")
                    && events.contains("round one result")),
            Duration::from_secs(10),
        )
        .await,
        "the preserved Harness wrote its completion during the disconnect"
    );

    let (worker, shutdown) = start_worker(&home, &yaml).await;
    hub.complete_restart_handshake().await;

    let mut saw_activity = false;
    let mut saw_progress = false;
    let mut saw_result = false;
    let mut saw_settle = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    while !(saw_activity && saw_progress && saw_result && saw_settle) {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "catch-up stalled: activity={saw_activity} progress={saw_progress} result={saw_result} settle={saw_settle}"
        );
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Activity { items, .. }) => {
                if items.iter().any(|item| match &item.data {
                    protocol::ActivityData::Message(data) => data.text.contains("after restart"),
                    _ => false,
                }) {
                    saw_activity = true;
                }
            }
            Ok(Report::Progress { report, .. }) => {
                if report.progress.iter().any(|step| step.title == "caught up") {
                    saw_progress = true;
                }
            }
            Ok(Report::Result { text, .. }) => {
                if text.is_some_and(|text| text.contains("produced during disconnect")) {
                    saw_result = true;
                }
            }
            Ok(Report::Lifecycle { task_id, event, .. }) => {
                if task_id == TASK
                    && matches!(
                        event,
                        protocol::LifecycleEvent::Settle {
                            round_number: 1,
                            ..
                        }
                    )
                {
                    saw_settle = true;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let live = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
            if frame["kind"] == "worker.heartbeat"
                && frame["payload"]["liveTaskIds"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(TASK)))
            {
                return;
            }
        }
    })
    .await;
    assert!(live.is_ok(), "the recovered heartbeat restores liveTaskIds");

    // Live append still reaches the surviving native process and opens Round 2.
    hub.send_frame(task_control(
        "req_after_catchup_append",
        "append",
        Some("continue"),
    ));
    let reply = control_reply(
        &mut hub,
        "req_after_catchup_append",
        Duration::from_secs(10),
    )
    .await;
    assert_eq!(reply["outcome"], "accepted", "{reply}");
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK).is_some_and(|record| {
                record.rounds.len() >= 2
                    && record
                        .rounds
                        .iter()
                        .all(|round| round.ended_at_ms.is_some())
            }),
            Duration::from_secs(15),
        )
        .await,
        "Round 2 settled through the reconnected shim"
    );
    hub.send_frame(task_control("req_after_catchup_close", "close", None));
    let reply = control_reply(&mut hub, "req_after_catchup_close", Duration::from_secs(10)).await;
    assert_eq!(reply["outcome"], "accepted", "{reply}");
    let finish = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Report::Lifecycle {
                task_id,
                event: protocol::LifecycleEvent::Finish,
                ..
            } = hub.next_report().await
            {
                if task_id == TASK {
                    return;
                }
            }
        }
    })
    .await;
    assert!(finish.is_ok(), "the recovered Task converges Finish");

    shutdown.send(true).expect("shutdown");
    let restarted = tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("restarted worker stops")
        .expect("worker task");
    assert!(restarted.is_ok(), "clean restarted shutdown: {restarted:?}");
}

const EXITING_HARNESS: &str = r#"#!/bin/sh
umask 077
IFS= read -r line
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"before exit"}]}}\n'
while [ ! -f release ]; do sleep 0.02; done
printf '{"type":"assistant","message":{"content":[{"type":"text","text":"normal completion"}]}}\n'
printf '{"type":"result","subtype":"success","is_error":false,"result":"normal final"}\n'
"#;

// On one thread recovery registers the replay driver before the slot probe's
// first tick can finalize the already-gone group as Terminated.
#[tokio::test]
async fn exited_shim_converges_from_remaining_native_events_without_fabricating_terminated() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, home) = support::temp_home();
    let fake = directory.path().join("claude");
    std::fs::write(&fake, EXITING_HARNESS).expect("write script");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let yaml = config_for(&hub.url, &fake.display().to_string());

    let (worker, shutdown) = start_worker(&home, &yaml).await;
    hub.complete_handshake().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK => break,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker did not claim the Task"),
        }
    }
    let dir = home.worker_tasks_dir().join(TASK);
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK).is_some_and(|record| {
                record.execution_ref.is_some()
                    && record
                        .rounds
                        .iter()
                        .any(|round| round.number == 1 && round.ended_at_ms.is_none())
            }) && std::fs::read_to_string(dir.join("events.jsonl"))
                .is_ok_and(|events| events.contains("before exit")),
            Duration::from_secs(15),
        )
        .await,
        "Round 1 is open"
    );
    let record = support::stored_record(&home, TASK).expect("record");
    let identity = ProcessIdentity::parse(record.execution_ref.as_ref().unwrap().as_str()).unwrap();
    let shim_socket = record.shim_socket.clone().unwrap();

    support::stop_worker(worker, shutdown).await;
    std::fs::write(dir.join("release"), b"go").expect("release harness");
    assert!(
        support::eventually(
            || execution::probe_identity(&identity) == Probe::Gone && !shim_socket.exists(),
            Duration::from_secs(10),
        )
        .await,
        "the Harness group and shim exited while the Worker was down"
    );
    let events = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
    assert!(events.ends_with("\n"));
    let result: serde_json::Value = serde_json::from_str(events.lines().last().unwrap()).unwrap();
    assert_eq!(result["type"], "result");
    assert_eq!(result["result"], "normal final");

    let (worker, shutdown) = start_worker(&home, &yaml).await;
    hub.complete_restart_handshake().await;
    let mut settle_reason = None;
    let mut finished = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while !finished {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "exited shim did not converge");
        if let Ok(Report::Lifecycle { task_id, event, .. }) =
            tokio::time::timeout(remaining, hub.next_report()).await
        {
            if task_id == TASK {
                match event {
                    protocol::LifecycleEvent::Settle {
                        round_number: 1,
                        reason,
                    } => settle_reason = Some(reason),
                    protocol::LifecycleEvent::Finish => finished = true,
                    _ => {}
                }
            }
        }
    }
    assert_eq!(
        settle_reason,
        Some(protocol::RoundEndReason::Idle),
        "the normal native result settles the Round as idle before Finish"
    );

    shutdown.send(true).expect("shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("worker stops")
        .expect("worker task");
}

#[tokio::test(flavor = "multi_thread")]
async fn explicit_cancel_after_recovery_still_terminates_through_shim_socket() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, home) = support::temp_home();
    let fake = directory.path().join("claude");
    std::fs::write(&fake, RUNNING_HARNESS).expect("write script");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let yaml = config_for(&hub.url, &fake.display().to_string());

    let (worker, shutdown) = start_worker(&home, &yaml).await;
    hub.complete_handshake().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK => break,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker did not claim the Task"),
        }
    }
    let dir = home.worker_tasks_dir().join(TASK);
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK).is_some_and(|record| {
                record.execution_ref.is_some()
                    && record
                        .rounds
                        .iter()
                        .any(|round| round.number == 1 && round.ended_at_ms.is_none())
            }) && std::fs::read_to_string(dir.join("events.jsonl"))
                .is_ok_and(|events| events.contains("before restart")),
            Duration::from_secs(15),
        )
        .await
    );
    let record = support::stored_record(&home, TASK).unwrap();
    let identity = ProcessIdentity::parse(record.execution_ref.as_ref().unwrap().as_str()).unwrap();
    let shim_socket = record.shim_socket.clone().unwrap();
    let pgid = identity.pgid;

    shutdown.send(true).expect("shutdown");
    let stopped = tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("worker stops")
        .expect("worker task");
    assert!(stopped.is_ok());
    assert!(support::process_alive(pgid), "Harness survives shutdown");
    assert!(shim_socket.exists());

    let (worker, shutdown) = start_worker(&home, &yaml).await;
    hub.complete_restart_handshake().await;
    let live = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
            if frame["kind"] == "worker.heartbeat"
                && frame["payload"]["liveTaskIds"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(TASK)))
            {
                return;
            }
        }
    })
    .await;
    assert!(live.is_ok(), "the recovered control channel is live");

    // Explicit Hub cancel still goes through shim.sock cancel and terminates the group.
    hub.send_frame(hub.cancel_frame(TASK));
    let cancelled = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
            if frame["kind"] == "task.cancelled" && frame["payload"]["taskId"] == TASK {
                return frame["payload"].clone();
            }
        }
    })
    .await;
    let cancelled = cancelled.expect("the recovered Worker answers the explicit cancel");
    assert_eq!(cancelled["state"], "confirmed", "{cancelled}");
    assert!(
        support::eventually(
            || !support::process_alive(pgid) && !shim_socket.exists(),
            Duration::from_secs(10),
        )
        .await,
        "the Harness group is gone after the explicit cancel"
    );

    shutdown.send(true).expect("shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("worker stops")
        .expect("worker task");
}

#[tokio::test(flavor = "multi_thread")]
async fn auto_settlement_rearms_close_grace_and_releases_the_slot_after_restart() {
    use std::io::Write;
    let mut hub = support::start_with_claude_executor().await;
    let (directory, home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude(&fake);
    // Keep the process alive well past the close grace after the script observes EOF.
    writeln!(
        std::fs::OpenOptions::new()
            .append(true)
            .open(&fake)
            .unwrap(),
        "exec sleep 45"
    )
    .unwrap();
    let yaml = config_for(&hub.url, &fake.display().to_string());
    let (worker, shutdown) = start_worker(&home, &yaml).await;
    hub.complete_handshake().await;
    claim_and_wait_idle(&mut hub, &home).await;
    let dir = home.worker_tasks_dir().join(TASK);
    assert!(
        support::eventually(
            || dir.join("turns.txt").exists()
                && support::stored_record(&home, TASK)
                    .is_some_and(|r| r.lifecycle.head().is_none()),
            Duration::from_secs(5)
        )
        .await
    );
    support::stop_worker(worker, shutdown).await;
    let record = support::stored_record(&home, TASK).unwrap();
    let identity = ProcessIdentity::parse(record.execution_ref.as_ref().unwrap().as_str()).unwrap();
    assert!(record.occupies_slot() && support::process_alive(identity.pgid));
    let (worker, shutdown) = start_worker(&home, &yaml).await;
    hub.complete_restart_handshake().await;
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK)
                .is_some_and(|r| r.finish_acked() && !r.occupies_slot()),
            Duration::from_secs(22)
        )
        .await
    );
    assert!(!support::process_alive(identity.pgid));
    assert_eq!(turns_received(&dir), 1);
    support::stop_worker(worker, shutdown).await;
}

#[derive(Clone, Copy)]
enum ShimMismatch {
    ExecutionRef,
    Pgid,
}

/// A detached Harness process group with no live shim. Its TERM trap records the signal and
/// waits for `allow-exit`, so the test can observe the proven-group termination before the
/// group disappears.
const DETACHED_HARNESS: &str = r#"#!/bin/sh
umask 077
trap 'echo term > term.marker; while [ ! -f allow-exit ]; do sleep 0.05; done; exit 0' TERM
while :; do sleep 0.05; done
"#;

/// Bind a fake `shim.sock` that answers `status` with `reported` and records every received
/// operation, so a test can prove the Worker never used it for control or cancellation.
fn spawn_fake_shim(
    socket: &std::path::Path,
    reported: serde_json::Value,
) -> (Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::UnixListener::bind(socket).expect("bind fake shim.sock");
    let operations = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&operations);
    let server = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let recorded = Arc::clone(&recorded);
            let status = reported.clone();
            tokio::spawn(async move {
                let (read, mut write) = stream.into_split();
                let mut line = String::new();
                if BufReader::new(read).read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let Ok(request) = serde_json::from_str::<serde_json::Value>(&line) else {
                    return;
                };
                let operation = request["op"].as_str().unwrap_or("unknown").to_owned();
                recorded.lock().unwrap().push(operation.clone());
                let reply = if operation == "status" {
                    serde_json::json!({ "ok": true, "status": status })
                } else {
                    serde_json::json!({ "ok": true })
                };
                let mut encoded = reply.to_string();
                encoded.push('\n');
                let _ = write.write_all(encoded.as_bytes()).await;
            });
        }
    });
    (operations, server)
}

/// Recovery rejects a preserved shim whose reported `executionRef` or `pgid` does not match
/// the recorded execution. It restores no live control from that socket, ends the proven
/// group through the proven-identity path, settles the open Round as terminated, and
/// converges Finish without fabricating a cancellation answer.
#[tokio::test(flavor = "multi_thread")]
async fn mismatched_preserved_shim_is_not_reattached_and_converges_through_recovery() {
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;

    for mismatch in [ShimMismatch::ExecutionRef, ShimMismatch::Pgid] {
        let mut hub = support::start().await;
        let (directory, home) = support::temp_home();
        let fake = directory.path().join("claude");
        std::fs::write(&fake, "#!/bin/sh\nexit 0\n").expect("write config program");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let yaml = config_for(&hub.url, &fake.display().to_string());

        let store = execution::TaskStore::open(home.worker_tasks_dir()).expect("store");
        let task_id = protocol::TaskId::new(TASK).expect("task id");
        let task_dir = store.task_dir(&task_id).expect("task dir");
        let mut harness = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(DETACHED_HARNESS)
            .current_dir(&task_dir)
            .process_group(0)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn detached harness");
        let harness_pid = harness.id();
        let _guard = support::KillOnDrop(harness_pid as i32);
        let identity = ProcessIdentity::capture(harness_pid).expect("capture group identity");
        std::thread::spawn(move || {
            let _ = harness.wait();
        });

        let shim_socket = task_dir.join("shim.sock");
        let reported = match mismatch {
            ShimMismatch::ExecutionRef => json!({
                "alive": true,
                "pgid": identity.pgid,
                "executionRef": format!(
                    "pg:{}:{}:{}",
                    identity.boot_id,
                    identity.pgid + 1,
                    identity.leader_start
                ),
            }),
            ShimMismatch::Pgid => json!({
                "alive": true,
                "pgid": identity.pgid + 1,
                "executionRef": identity.encode(),
            }),
        };
        let (operations, fake_shim) = spawn_fake_shim(&shim_socket, reported);

        let mut record = execution::LocalTaskRecord::new(
            task_id,
            protocol::SlotId::new("slot-1"),
            ExecutorKind::Claude,
            task_dir.clone(),
        );
        record.execution_ref = Some(protocol::ExecutionRef::new(identity.encode()));
        record.shim_socket = Some(shim_socket.clone());
        record.shim_pid = Some(std::process::id());
        record.rounds.push(execution::LocalRound::new(1, 1));
        assert!(store.register_if_absent(record).expect("seed record"));

        let (worker, shutdown) = start_worker(&home, &yaml).await;
        hub.complete_restart_handshake().await;

        // Recovery probed the preserved socket, saw a mismatched identity, and refused to
        // restore live control from it.
        hub.send_frame(task_control(
            "req_mismatch",
            "append",
            Some("must not reach the mismatched shim"),
        ));
        let reply = control_reply(&mut hub, "req_mismatch", Duration::from_secs(10)).await;
        assert_eq!(reply["outcome"], "unavailable", "{reply}");
        assert_eq!(reply["reason"], "controlChannelLost", "{reply}");
        assert_eq!(
            operations.lock().unwrap().as_slice(),
            ["status"],
            "the mismatched shim receives only the recovery status probe"
        );

        // The interactive execution cannot regain its lost native pipe, so recovery ends
        // the proven group through the proven-identity path.
        assert!(
            support::eventually(
                || task_dir.join("term.marker").exists(),
                Duration::from_secs(10)
            )
            .await,
            "the proven process group was signalled to end the unrecoverable execution"
        );
        assert_eq!(
            execution::probe_identity(&identity),
            Probe::Alive,
            "the TERM trap holds the proven group until released"
        );
        std::fs::write(task_dir.join("allow-exit"), b"go").expect("release harness trap");
        assert!(
            support::eventually(
                || execution::probe_identity(&identity) == Probe::Gone,
                Duration::from_secs(10)
            )
            .await,
            "the proven group disappeared after the trap released"
        );

        // The Slot probe settles the open Round as terminated and converges Finish.
        let mut saw_settle = false;
        let mut saw_finish = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !saw_finish {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "recovery did not converge Finish");
            match tokio::time::timeout(remaining, hub.next_report()).await {
                Ok(Report::Lifecycle {
                    task_id,
                    event:
                        protocol::LifecycleEvent::Settle {
                            round_number: 1,
                            reason,
                        },
                    ..
                }) if task_id == TASK => {
                    assert_eq!(reason, protocol::RoundEndReason::Terminated);
                    saw_settle = true;
                }
                Ok(Report::Lifecycle {
                    task_id,
                    event: protocol::LifecycleEvent::Finish,
                    ..
                }) if task_id == TASK => saw_finish = true,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert!(
            saw_settle,
            "the unrecoverable open Round settled as terminated"
        );
        assert!(saw_finish, "the recovered Task converged Finish");
        assert!(
            support::stored_record(&home, TASK).is_some_and(|record| record.cancel.is_none()),
            "recovery records no cancellation answer the Hub never requested"
        );
        assert!(
            !hub.saw_cancelled(),
            "recovery sends no unsolicited task.cancelled"
        );
        assert!(
            support::eventually(
                || support::occupied_slots(&home).is_empty(),
                Duration::from_secs(5)
            )
            .await,
            "the recovered Slot is released after Finish"
        );
        assert_eq!(
            operations.lock().unwrap().as_slice(),
            ["status"],
            "the mismatched shim never receives control or cancellation traffic"
        );

        fake_shim.abort();
        support::stop_worker(worker, shutdown).await;
    }
}
