//! Manual Task completion and idle Harness continuation: after a settled turn the Worker
//! keeps the same native execution, process, Session, Task directory and Slot, accepts a
//! delayed Append as the next turn, and only closes on an explicit Close or an existing
//! termination condition (`harness-integration.md#interactive-execution`).
//!
//! The fake below is a minimal Claude Code Stream JSON Harness: each `user` message is one
//! turn that answers with a `result`, and stdin EOF ends the process. It therefore exercises
//! the real `HarnessCliAdapter`, native codec, driver, and state machine end to end.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use protocol::{ExecutorKind, LocalCommand, TaskId};
use serde_json::{json, Value};

use crate::support::{self, control_reply, turns_received, write_fake_claude, Report, StubHub};

const TASK: &str = "5Y2FDVP30BKSZ7H8";

fn task_dir(home: &protocol::MyrletHome) -> PathBuf {
    home.worker_tasks_dir().join(TASK)
}

fn control_frame(request_id: &str, operation: &str, message: Option<&str>) -> (Value, String) {
    let mut payload = json!({ "taskId": TASK, "requestId": request_id, "operation": operation });
    if let Some(message) = message {
        payload["message"] = json!(message);
    }
    let frame = support::hub_frame("task.control", payload);
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    (frame, message_id)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_manual_task_idles_then_runs_a_delayed_append_and_closes_on_request() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude(&fake);
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.complete_handshake().await;

    // Hint until the Worker claims; the wakeup is a stateless hint.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK => break,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker claimed the manual Task"),
        }
    }
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(|| turns_received(&dir) >= 1, Duration::from_secs(15)).await,
        "the startup prompt reached the native process"
    );
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK)
                .is_some_and(|r| r.execution_ref.is_some()),
            Duration::from_secs(5)
        )
        .await,
        "successful admission persisted the execution identity"
    );
    let stored = support::stored_record(&running.home, TASK).expect("registered record");
    let pid = stored.execution_ref.map(|reference| reference.to_string());
    let shim_socket = stored.shim_socket.expect("shim socket recorded");
    assert!(shim_socket.ends_with("shim.sock"), "{shim_socket:?}");
    assert!(shim_socket.exists(), "the live execution exposes shim.sock");
    assert!(stored.shim_pid.is_some(), "shim PID recorded in task.json");

    // The settled turn remains live: no Finish, no Slots released, and no directory pruned.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        support::occupied_slots(&running.home),
        vec![protocol::SlotId::new("slot-1")],
        "the Slot stays occupied while the manual execution is idle"
    );
    assert!(
        support::stored_record(&running.home, TASK).is_some_and(|record| record.finish.is_none()),
        "no Finish is reported merely because the first turn settled"
    );

    // A delayed Append starts the next turn in the same native Session.
    wait_rounds_settled(&running.home, 1).await;
    let (frame, _) = control_frame("req_idle", "append", Some("address the review comments"));
    hub.send_frame(frame);
    let reply = control_reply(&mut hub, "req_idle", Duration::from_secs(10)).await;
    assert_eq!(reply["outcome"], "accepted");
    assert!(
        support::eventually(|| turns_received(&dir) >= 2, Duration::from_secs(10)).await,
        "the appended message reached the same native process"
    );
    assert_eq!(
        support::stored_record(&running.home, TASK)
            .and_then(|record| record.execution_ref)
            .map(|reference| reference.to_string()),
        pid,
        "the execution reference is unchanged across turns"
    );

    // Explicit graceful Close drains and closes: the fake exits on stdin EOF and Finish follows.
    let (frame, _) = control_frame("req_close", "close", None);
    hub.send_frame(frame);
    let reply = control_reply(&mut hub, "req_close", Duration::from_secs(10)).await;
    assert_eq!(reply["outcome"], "accepted");
    let finish = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                task_id,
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
    assert!(finish.is_ok(), "the closed execution converges Finish");
    assert!(
        support::eventually(
            || support::occupied_slots(&running.home).is_empty(),
            Duration::from_secs(10),
        )
        .await,
        "the Slot is released only after the close"
    );
    // The native process ran exactly the startup prompt and the one appended message.
    assert_eq!(turns_received(&dir), 2);
    running.stop().await;
}

/// Appending again after Close is accepted is rejected and never reaches the native process.
#[tokio::test(flavor = "multi_thread")]
async fn an_append_after_an_accepted_close_never_reaches_the_harness() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude(&fake);
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.complete_handshake().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK => break,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker claimed the manual Task"),
        }
    }
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(|| turns_received(&dir) >= 1, Duration::from_secs(15)).await,
        "the startup prompt reached the native process"
    );
    let (frame, _) = control_frame("req_close", "close", None);
    hub.send_frame(frame);
    assert_eq!(
        control_reply(&mut hub, "req_close", Duration::from_secs(10)).await["outcome"],
        "accepted"
    );
    let (frame, _) = control_frame("req_late", "append", Some("too late"));
    hub.send_frame(frame);
    let reply = control_reply(&mut hub, "req_late", Duration::from_secs(10)).await;
    // A closed execution refuses the late append whichever way the race resolves: rejected
    // `closing` while it is still draining, or unavailable `noLiveExecution` once it ended.
    let (outcome, reason) = (
        reply["outcome"].as_str().unwrap_or_default(),
        reply["reason"].as_str().unwrap_or_default(),
    );
    assert!(
        matches!(
            (outcome, reason),
            ("rejected", "closing") | ("unavailable", "noLiveExecution")
        ),
        "a closed execution refuses the late append: {reply}"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        turns_received(&dir),
        1,
        "the late append never reached the Harness"
    );
    running.stop().await;
}

/// The 5-second heartbeat reports the live manual execution as idle after settlement and
/// omits it once the execution ended, so unknown is never mistaken for idle.
#[tokio::test(flavor = "multi_thread")]
async fn the_worker_heartbeat_observes_the_idle_manual_execution() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude(&fake);
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        500,
        20_000,
    ));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK => break,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker claimed the manual Task"),
        }
    }
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(|| turns_received(&dir) >= 1, Duration::from_secs(15)).await,
        "the startup prompt reached the native process"
    );

    // The next heartbeat proves fresh usable native control for this Task.
    let observation = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
            if frame["kind"] == "worker.heartbeat" {
                if let Some(ids) = frame["payload"]["liveTaskIds"].as_array() {
                    if ids.iter().any(|id| id.as_str() == Some(TASK)) {
                        return;
                    }
                }
            }
        }
    })
    .await;
    assert!(
        observation.is_ok(),
        "the heartbeat proves the live manual execution"
    );
    running.stop().await;
}

/// A manual execution whose native process stops reading stdin but stays alive must not be
/// reported as usable idle, and must be bounded-cleaned without a Task timeout: the failed
/// write closes the control channel, the close grace elapses, and the group is terminated.
#[tokio::test(flavor = "multi_thread")]
async fn a_native_process_that_stops_reading_is_ended_without_a_timeout() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    // The fake closes its read side before it emits the settle record, so by the time the
    // Worker (and this test) can observe settlement the pipe is already dead. Emitting the
    // record first would leave a window in which an append into the still-open pipe is
    // legitimately delivered, making the dead-pipe assertion racy rather than deterministic.
    std::fs::write(
        &fake,
        "#!/bin/sh\n\
IFS= read -r line || true\n\
exec 0<&-\n\
printf '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false}\\n'\n\
exec sleep 120\n",
    )
    .expect("write fake");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    // Complete the handshake with a short heartbeat interval, so the test can observe the
    // Worker's published settlement without waiting a full default interval.
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        100,
        20_000,
    ));
    claim_until(&mut hub).await;
    // The native execution is registered and has settled to idle once its observation says so.
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK)
                .is_some_and(|record| record.execution_ref.is_some()),
            Duration::from_secs(10),
        )
        .await,
        "the claimed execution started"
    );
    // Wait for the Worker's own observation of settlement, not the raw `result` line: the
    // record can be on disk while the driver still holds the turn active, and an Append in
    // that window is legitimately a held follow-up rather than a dead-pipe write.
    wait_rounds_settled(&running.home, 1).await;

    // Append into the now-dead pipe: the write fails, so the execution must not stay idle.
    let (frame, _) = control_frame("req_dead", "append", Some("this write will fail"));
    hub.send_frame(frame);
    let reply = control_reply(&mut hub, "req_dead", Duration::from_secs(10)).await;
    assert!(
        reply["outcome"] == "uncertain" || reply["outcome"] == "unavailable",
        "a failed write is never reported as accepted: {reply}"
    );

    // No Task timeout is configured; the bounded close path still reaches Finish.
    let finish = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                task_id,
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
    assert!(
        finish.is_ok(),
        "a dead control channel is bounded-cleaned, not held open"
    );
    running.stop().await;
}

/// `myrlet done --close` reconciles the Result first, latches graceful Close, and lets the
/// open Round finish before Settle (closed) and Finish release the Slot. The active turn is
/// never force-killed, and a repeat after Finish is idempotent.
#[tokio::test(flavor = "multi_thread")]
async fn done_close_syncs_result_then_drains_the_open_round_and_finishes() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    std::fs::write(
        &fake,
        "#!/bin/sh\n\
IFS= read -r line\n\
printf '%s\\n' \"$line\" >> stdin.log\n\
printf '{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"working\"}]}}\\n'\n\
while [ ! -f release ]; do sleep 0.02; done\n\
printf '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false}\\n'\n\
while IFS= read -r line; do\n\
  printf '%s\\n' \"$line\" >> stdin.log\n\
done\n\
printf 'exited\\n' > turns.txt\n",
    )
    .expect("write controlled fake claude");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.complete_handshake().await;
    claim_until(&mut hub).await;
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(|| turns_received(&dir) >= 1, Duration::from_secs(15)).await,
        "the startup prompt reached the native process"
    );
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK).is_some_and(|record| {
                record
                    .rounds
                    .iter()
                    .any(|round| round.number == 1 && round.ended_at_ms.is_none())
            }),
            Duration::from_secs(10),
        )
        .await,
        "the native turn opened Round 1 and is still active"
    );
    protocol::write_private_file_atomic(&dir.join("result.md"), b"# Result\n\nDone.\n")
        .expect("write private result");

    let reply = protocol::send(
        &running.home.worker_control_socket(),
        &LocalCommand::Done {
            task_id: TaskId::new(TASK).unwrap(),
            close: true,
        },
    )
    .expect("control socket reachable");
    assert!(reply.local_receipt, "{reply:?}");
    assert_eq!(reply.hub_confirmed, Some(true), "{reply:?}");
    assert_eq!(reply.close_accepted, Some(true), "{reply:?}");
    assert!(reply.local_sha256.is_some(), "{reply:?}");
    assert!(
        reply.outcome.contains("the Hub holds the current result"),
        "the Result reconciliation is reported: {}",
        reply.outcome
    );
    assert!(
        reply.outcome.contains("close accepted"),
        "the close acceptance is reported: {}",
        reply.outcome
    );

    // The active turn is drained, never force-killed: the process stays alive and no Finish
    // happens until the native turn emits its result.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        support::stored_record(&running.home, TASK).is_some_and(|record| record.finish.is_none()),
        "Close must wait for the active turn instead of finishing it early"
    );
    assert_eq!(
        support::occupied_slots(&running.home),
        vec![protocol::SlotId::new("slot-1")],
        "the Slot stays occupied while the turn drains"
    );
    std::fs::write(dir.join("release"), b"release").expect("release the native turn");

    let mut events = Vec::new();
    let finished = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match hub.next_report().await {
                Report::Result { task_id, .. } if task_id == TASK => events.push("result"),
                Report::Lifecycle { task_id, event, .. } if task_id == TASK => match event {
                    protocol::LifecycleEvent::Closing => events.push("closing"),
                    protocol::LifecycleEvent::Settle {
                        round_number,
                        reason,
                    } => {
                        assert_eq!(round_number, 1);
                        assert_eq!(reason, protocol::RoundEndReason::Closed);
                        events.push("settle");
                    }
                    protocol::LifecycleEvent::Finish => {
                        events.push("finish");
                        break;
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    })
    .await;
    assert!(finished.is_ok(), "the closed execution converges Finish");
    let position = |name: &str| {
        events
            .iter()
            .position(|event| *event == name)
            .unwrap_or_else(|| panic!("missing {name} in {events:?}"))
    };
    assert!(
        position("result") < position("closing"),
        "Result is reconciled before Close is triggered: {events:?}"
    );
    assert!(
        position("closing") < position("settle") && position("settle") < position("finish"),
        "Close reports Closing before Settle and Finish: {events:?}"
    );
    assert!(
        support::eventually(
            || support::occupied_slots(&running.home).is_empty(),
            Duration::from_secs(10),
        )
        .await,
        "Finish releases the Slot"
    );
    assert!(
        std::fs::read_to_string(dir.join("turns.txt")).is_ok_and(|text| text.contains("exited")),
        "the native process ended after the draining Round settled"
    );

    // Once terminal, another done --close is an idempotent success.
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK)
                .is_some_and(|record| record.finish_acked()),
            Duration::from_secs(10),
        )
        .await,
        "the Hub acknowledged Finish"
    );
    let repeated = protocol::send(
        &running.home.worker_control_socket(),
        &LocalCommand::Done {
            task_id: TaskId::new(TASK).unwrap(),
            close: true,
        },
    )
    .expect("control socket reachable");
    assert!(repeated.local_receipt, "{repeated:?}");
    assert_eq!(repeated.close_accepted, Some(true), "{repeated:?}");
    assert!(
        repeated.outcome.contains("already satisfied"),
        "a terminal done --close is idempotent: {}",
        repeated.outcome
    );
    running.stop().await;
}

/// Plain `done` still only reconciles the Result: a manual Task stays idle with its claim and
/// Slot attached and no Finish.
#[tokio::test(flavor = "multi_thread")]
async fn plain_done_keeps_a_manual_task_idle_without_closing() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude(&fake);
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.complete_handshake().await;
    claim_until(&mut hub).await;
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(|| turns_received(&dir) >= 1, Duration::from_secs(15)).await,
        "the startup prompt reached the native process"
    );
    wait_rounds_settled(&running.home, 1).await;
    protocol::write_private_file_atomic(&dir.join("result.md"), b"# Result\n\nDone.\n")
        .expect("write private result");

    let done = protocol::send(
        &running.home.worker_control_socket(),
        &LocalCommand::Done {
            task_id: TaskId::new(TASK).unwrap(),
            close: false,
        },
    )
    .expect("control socket reachable");
    assert!(done.local_receipt, "{done:?}");
    assert_eq!(done.hub_confirmed, Some(true), "{done:?}");
    assert_eq!(done.close_accepted, None, "{done:?}");
    assert_eq!(done.outcome, "the Hub holds the current result");

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        support::stored_record(&running.home, TASK).is_some_and(|record| record.finish.is_none()),
        "plain done never closes or finishes the manual Task"
    );
    assert_eq!(
        support::occupied_slots(&running.home),
        vec![protocol::SlotId::new("slot-1")],
        "the claim and Slot stay attached while idle"
    );
    assert!(
        !dir.join("turns.txt").exists(),
        "the live native process remains running"
    );
    running.stop().await;
}

/// Hint until the Worker claims [`TASK`]; a wakeup is a stateless hint.
async fn claim_until(hub: &mut StubHub) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK => return,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker claimed the manual Task"),
        }
    }
}

/// Wait for a heartbeat that publishes [`TASK`] as `idle`.
///
/// This is the Worker's own serialized observation that the turn settled and the execution is
/// available for input, so a test that appends afterwards acts on a settled execution rather
/// than racing the raw stdout record. Frames that are not the awaited heartbeat are skipped.
/// Wait until the Worker has durably observed `rounds` settled Rounds with none open.
///
/// A heartbeat's `liveTaskIds` only proves that a native control channel exists; it is also
/// advertised while a turn is still running. Treating that sample as settlement raced the
/// native pipe closing and could make an Append land before the execution was idle. The local
/// record is written in the same durable checkpoint as the settlement, before the driver
/// acknowledges it, and reading it does not consume Hub report frames needed later.
async fn wait_rounds_settled(home: &protocol::MyrletHome, rounds: usize) {
    assert!(
        support::eventually(
            || support::stored_record(home, TASK).is_some_and(|record| {
                record.rounds.len() >= rounds
                    && record
                        .rounds
                        .iter()
                        .all(|round| round.ended_at_ms.is_some())
                    && record.open_round().is_none()
            }),
            Duration::from_secs(15),
        )
        .await,
        "the Worker observed {rounds} settled Round(s) and no open Round"
    );
}

/// The whole-execution timeout is a single wall-clock limit: an idle manual execution is
/// ended by it exactly like a running turn, with the ordinary Finish and Slot release.
#[tokio::test(flavor = "multi_thread")]
async fn the_execution_timeout_ends_an_idle_manual_execution() {
    let mut hub = support::start_with_manual_timeout(ExecutorKind::Claude, 3).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude(&fake);
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.complete_handshake().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK => break,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker claimed the manual Task"),
        }
    }
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(|| turns_received(&dir) >= 1, Duration::from_secs(15)).await,
        "the startup prompt reached the native process"
    );
    // No turn is started: the timeout still ends the idle execution.
    let finish = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                task_id,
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
    assert!(
        finish.is_ok(),
        "the idle manual execution times out into Finish"
    );
    assert_eq!(
        turns_received(&dir),
        1,
        "no keepalive turn was ever started"
    );
    running.stop().await;
}

/// Cancel remains the immediate termination path for a live manual execution.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_immediately_ends_an_idle_manual_execution() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude(&fake);
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.complete_handshake().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK => break,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker claimed the manual Task"),
        }
    }
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(|| turns_received(&dir) >= 1, Duration::from_secs(15)).await,
        "the startup prompt reached the native process"
    );
    hub.send_frame(hub.cancel_frame(TASK));
    let finish = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match hub.next_report().await {
                Report::Lifecycle {
                    event: protocol::LifecycleEvent::Finish,
                    task_id,
                    ..
                } if task_id == TASK => return,
                Report::Claim { .. } => {}
                _ => {}
            }
        }
    })
    .await;
    assert!(
        finish.is_ok(),
        "a cancelled idle execution converges Finish"
    );
    running.stop().await;
}

/// A restarted Worker whose native control pipe was lost never reports the re-adopted Task as
/// idle: the execution is ended rather than advertised as available for input.
#[tokio::test(flavor = "multi_thread")]
async fn a_re_adopted_manual_task_with_lost_control_is_never_observed_as_idle() {
    use std::os::unix::process::CommandExt;

    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, home) = support::temp_home();
    // A live process group recorded by a prior run whose stdin no longer exists.
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .expect("spawn sleep");
    let pid = child.id();
    let _guard = support::KillOnDrop(pid as i32);
    let identity = execution::ProcessIdentity::capture(pid).expect("identity");
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    {
        let store = execution::TaskStore::open(home.worker_tasks_dir()).unwrap();
        let task_id = protocol::TaskId::new(TASK).unwrap();
        let task_dir = store.task_dir(&task_id).unwrap();
        let mut record = execution::LocalTaskRecord::new(
            task_id,
            protocol::SlotId::new("slot-1"),
            ExecutorKind::Claude,
            task_dir,
        );
        record.execution_ref = Some(protocol::ExecutionRef::new(identity.encode()));
        let definition: protocol::TaskDefinition = serde_json::from_value(serde_json::json!({
            "title": "recovered",
            "prompt": "p",
            "execution": { "completionPolicy": "manual" },
        }))
        .unwrap();
        record.task_definition = Some(definition);
        assert!(store.register_if_absent(record).unwrap());
    }
    let running = support::boot_in(
        directory,
        home,
        &support::claude_yaml(&hub.url, 1, "/bin/false"),
        None,
    );
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        300,
        20_000,
    ));

    // No heartbeat ever advertises this Task as idle while its control is lost.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        if let Ok(frame) = tokio::time::timeout(Duration::from_millis(500), hub.next_frame()).await
        {
            if frame["kind"] == "worker.heartbeat" {
                if let Some(ids) = frame["payload"]["liveTaskIds"].as_array() {
                    assert!(
                        !ids.iter().any(|id| id.as_str() == Some(TASK)),
                        "a lost-control execution must not be observed: {ids:?}"
                    );
                }
            }
        }
    }
    running.stop().await;
}

/// A temporary Hub disconnect is not execution end: the local Harness, Session and Slot stay
/// live, and after reconnect the same execution is idle and accepts a further Append.
#[tokio::test(flavor = "multi_thread")]
async fn a_hub_disconnect_keeps_the_manual_execution_and_observation() {
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude(&fake);
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        300,
        20_000,
    ));
    claim_until(&mut hub).await;
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(|| turns_received(&dir) >= 1, Duration::from_secs(15)).await,
        "the startup prompt reached the native process"
    );
    // The Harness can read stdin before the Worker has persisted its process identity.
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK)
                .is_some_and(|record| record.execution_ref.is_some()),
            Duration::from_secs(10)
        )
        .await
    );
    let first_pid = support::stored_record(&running.home, TASK)
        .and_then(|record| record.execution_ref)
        .map(|reference| reference.to_string());

    // Drop the connection; the Worker must not end local handling or release the Slot.
    hub.disconnect_worker();
    hub.complete_restart_handshake().await;
    // The same live execution is still idle and observed after reconnect.
    let observed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
            if frame["kind"] == "worker.heartbeat" {
                if let Some(ids) = frame["payload"]["liveTaskIds"].as_array() {
                    if ids.iter().any(|id| id.as_str() == Some(TASK)) {
                        return;
                    }
                }
            }
        }
    })
    .await;
    assert!(
        observed.is_ok(),
        "the execution survived the disconnect and still offers usable control"
    );
    assert_eq!(
        support::occupied_slots(&running.home),
        vec![protocol::SlotId::new("slot-1")],
        "the Slot is retained across a temporary disconnect"
    );

    // A further Append after reconnect runs another turn on the same process.
    wait_rounds_settled(&running.home, 1).await;
    let (frame, _) = control_frame("req_after_reconnect", "append", Some("keep going"));
    hub.send_frame(frame);
    let reply = control_reply(&mut hub, "req_after_reconnect", Duration::from_secs(10)).await;
    assert_eq!(reply["outcome"], "accepted", "{reply}");
    assert!(
        support::eventually(|| turns_received(&dir) >= 2, Duration::from_secs(10)).await,
        "the post-reconnect append ran a new turn"
    );
    assert_eq!(
        support::stored_record(&running.home, TASK)
            .and_then(|record| record.execution_ref)
            .map(|reference| reference.to_string()),
        first_pid,
        "the execution reference is unchanged across the reconnect"
    );
    running.stop().await;
}

/// A fake that settles the startup turn, then stays silent on later turns: the next turn
/// never settles, so a whole-execution timeout must still end it.
fn write_fake_claude_silent_after_first(path: &Path) {
    std::fs::write(
        path,
        "#!/bin/sh\n\
printf '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false}\\n'\n\
while IFS= read -r line; do\n\
  printf '%s\\n' \"$line\" >> stdin.log\n\
done\n",
    )
    .expect("write fake");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// The original timeout is a single wall-clock bound: starting another turn after idle does
/// not reset it. An append that opens a non-settling turn is ended by the original deadline.
#[tokio::test(flavor = "multi_thread")]
async fn the_timeout_is_not_reset_by_a_later_turn() {
    let mut hub = support::start_with_manual_timeout(ExecutorKind::Claude, 4).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude_silent_after_first(&fake);
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.complete_handshake().await;
    claim_until(&mut hub).await;
    let dir = task_dir(&running.home);
    // The first (startup) turn settled; the execution is idle and still under the timeout.
    assert!(
        support::eventually(
            || std::fs::read(dir.join("events.jsonl")).is_ok_and(|bytes| bytes
                .windows(b"\"result\"".len())
                .any(|w| w == b"\"result\"")),
            Duration::from_secs(10),
        )
        .await,
        "the first turn settled"
    );
    wait_rounds_settled(&running.home, 1).await;
    // Start a turn that never settles, before the deadline; it must not buy a new deadline.
    let (frame, _) = control_frame("req_run", "append", Some("a long turn"));
    hub.send_frame(frame);
    let reply = control_reply(&mut hub, "req_run", Duration::from_secs(10)).await;
    assert_eq!(reply["outcome"], "accepted", "{reply}");
    let finish = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                task_id,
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
    assert!(
        finish.is_ok(),
        "the non-settling turn is ended by the timeout"
    );
    running.stop().await;
}

/// A graceful drain never extends the hard timeout: a turn that will not settle during the
/// drain is still ended by the original whole-execution deadline.
#[tokio::test(flavor = "multi_thread")]
async fn the_timeout_bounds_a_graceful_drain() {
    let mut hub = support::start_with_manual_timeout(ExecutorKind::Claude, 4).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude_silent_after_first(&fake);
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.complete_handshake().await;
    claim_until(&mut hub).await;
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(
            || std::fs::read(dir.join("events.jsonl")).is_ok_and(|bytes| bytes
                .windows(b"\"result\"".len())
                .any(|w| w == b"\"result\"")),
            Duration::from_secs(10),
        )
        .await,
        "the first turn settled"
    );
    wait_rounds_settled(&running.home, 1).await;
    // Start a non-settling turn, then accept a graceful Close that drains it.
    let (frame, _) = control_frame("req_run", "append", Some("a long turn"));
    hub.send_frame(frame);
    assert_eq!(
        control_reply(&mut hub, "req_run", Duration::from_secs(10)).await["outcome"],
        "accepted"
    );
    let (frame, _) = control_frame("req_close", "close", None);
    hub.send_frame(frame);
    assert_eq!(
        control_reply(&mut hub, "req_close", Duration::from_secs(10)).await["outcome"],
        "accepted"
    );
    let finish = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                task_id,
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
    assert!(finish.is_ok(), "the drain converges Finish at the deadline");
    running.stop().await;
}

/// A manual Harness execution runs several turns in one process; the Worker uploads one
/// ordered Activity timeline across all of them and archives the exact multi-turn stdout.
///
/// This is the deterministic counterpart to the opt-in real-Harness smoke test: it uses the
/// real `HarnessCliAdapter`, native codec, driver and state machine, with a scripted fake.
#[tokio::test(flavor = "multi_thread")]
async fn a_multi_turn_manual_execution_uploads_ordered_activity_and_the_full_archive() {
    use std::io::Read;

    use flate2::read::GzDecoder;
    use protocol::{ActivityData, LifecyclePhase};

    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let (directory, _home) = support::temp_home();
    let fake = directory.path().join("claude");
    // One turn per `user` message: init, the echoed user record, assistant text, and a result.
    // stdin EOF ends the process (the graceful Close).
    std::fs::write(
        &fake,
        "#!/bin/sh\n\
turns=0\n\
while IFS= read -r line; do\n\
  turns=$((turns + 1))\n\
  printf '%s\\n' \"$line\" >> stdin.log\n\
  printf '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"multi-session\"}\\n'\n\
  printf '{\"type\":\"user\",\"isReplay\":true,\"message\":{\"role\":\"user\",\"content\":\"turn %d\"}}\\n' \"$turns\"\n\
  printf '{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"answer %d\"}]}}\\n' \"$turns\"\n\
  printf '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"summary %d\"}\\n' \"$turns\"\n\
done\n",
    )
    .expect("write fake claude");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        100,
        20_000,
    ));
    claim_until(&mut hub).await;
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(|| turns_received(&dir) >= 1, Duration::from_secs(15)).await,
        "the startup prompt reached the native process"
    );
    wait_rounds_settled(&running.home, 1).await;

    // A delayed Append runs the next turn of the same manual execution.
    let (frame, _) = control_frame("req_turn_two", "append", Some("second turn"));
    hub.send_frame(frame);
    assert_eq!(
        control_reply(&mut hub, "req_turn_two", Duration::from_secs(10)).await["outcome"],
        "accepted"
    );
    assert!(
        support::eventually(|| turns_received(&dir) >= 2, Duration::from_secs(10)).await,
        "the appended turn ran"
    );
    wait_rounds_settled(&running.home, 2).await;
    let record = support::stored_record(&running.home, TASK).expect("stored Task record");
    assert_eq!(record.rounds.len(), 2);
    for round in &record.rounds {
        let start = round
            .start_offset
            .expect("each settled Round persisted its observed start offset");
        let end = round
            .end_offset
            .expect("each settled Round persisted its observed end offset");
        assert!(
            end >= start,
            "Round {} offsets: {start}..{end}",
            round.number
        );
    }

    // Close drains and ends the execution, so the final Activity flush and archive follow.
    let (frame, _) = control_frame("req_close", "close", None);
    hub.send_frame(frame);
    assert_eq!(
        control_reply(&mut hub, "req_close", Duration::from_secs(10)).await["outcome"],
        "accepted"
    );

    // Collect Activity until the archive is confirmed.
    let mut items = Vec::new();
    let mut archive = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
    while archive.is_none() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the closed execution converged Activity and the archive"
        );
        match tokio::time::timeout(Duration::from_millis(200), hub.next_report()).await {
            Ok(Report::Activity { items: batch, .. }) => {
                for item in batch {
                    if !items
                        .iter()
                        .any(|stored: &protocol::ActivityItem| stored.seq == item.seq)
                    {
                        items.push(item);
                    }
                }
            }
            Ok(Report::Archive {
                compressed,
                raw_length,
                ..
            }) => archive = Some((compressed, raw_length)),
            _ => {}
        }
    }

    items.sort_by_key(|item: &protocol::ActivityItem| item.seq);
    assert_eq!(
        items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        (0..items.len() as u64).collect::<Vec<_>>(),
        "Activity seq is contiguous from zero"
    );

    // Plain per-LLM-step Turn boundaries are filtered, while the Task-level Session start
    // remains in the timeline.
    assert!(
        items.iter().all(|item| !matches!(
            &item.data,
            ActivityData::Lifecycle(data) if data.scope == protocol::LifecycleScope::Turn
        )),
        "plain Turn start/end markers are filtered from Activity"
    );
    assert_eq!(
        items
            .iter()
            .filter(|item| matches!(
                &item.data,
                ActivityData::Lifecycle(data)
                    if data.scope == protocol::LifecycleScope::Session
                        && data.phase == LifecyclePhase::Start
            ))
            .count(),
        1,
        "the Session start is retained"
    );

    // Assistant text of both turns, in turn order.
    let assistant: Vec<&str> = items
        .iter()
        .filter_map(|item| match &item.data {
            ActivityData::Message(data) if data.role == protocol::MessageRole::Assistant => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        assistant,
        ["answer 1", "answer 2"],
        "each turn's assistant output is uploaded once, in order"
    );
    let assistant_rounds: Vec<Option<u32>> = items
        .iter()
        .filter_map(|item| match &item.data {
            ActivityData::Message(data) if data.role == protocol::MessageRole::Assistant => {
                Some(item.round_number)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        assistant_rounds,
        [Some(1), Some(2)],
        "the two Rounds' Activity stays attributed to its source Round on one Task timeline"
    );

    // The startup prompt is not an Activity item (it is the first replay); the appended
    // message is the only genuine user item, echoed by the second turn.
    let user: Vec<&str> = items
        .iter()
        .filter_map(|item| match &item.data {
            ActivityData::Message(data) if data.role == protocol::MessageRole::User => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        user,
        ["turn 2"],
        "only the appended user message is an item"
    );

    // The archive is the exact multi-turn stdout and nothing else.
    let (compressed, raw_length) = archive.expect("archive");
    let local = std::fs::read(dir.join("events.jsonl")).expect("events.jsonl");
    assert_eq!(raw_length, local.len() as u64);
    let mut archived = Vec::new();
    GzDecoder::new(&compressed[..])
        .read_to_end(&mut archived)
        .expect("gzip stream");
    assert_eq!(
        archived, local,
        "the uploaded archive is the exact multi-turn stdout"
    );
    assert_eq!(
        String::from_utf8_lossy(&archived)
            .matches("\"type\":\"result\"")
            .count(),
        2,
        "both turns' terminal records are in the archived stream"
    );
    running.stop().await;
}
