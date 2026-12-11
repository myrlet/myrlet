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

use protocol::ExecutorKind;
use serde_json::{json, Value};

use crate::support::{self, Report, StubHub};

const TASK: &str = "5Y2FDVP30BKSZ7H8";

/// A Claude Code fake that settles one turn per user message and exits on stdin EOF.
fn write_fake_claude(path: &Path) {
    std::fs::write(
        path,
        "#!/bin/sh\n\
turns=0\n\
while IFS= read -r line; do\n\
  printf '%s\\n' \"$line\" >> stdin.log\n\
  turns=$((turns + 1))\n\
  printf '{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"turn %d\"}]}}\\n' \"$turns\"\n\
  printf '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false}\\n'\n\
done\n\
printf 'exited after %d turns\\n' \"$turns\" > turns.txt\n",
    )
    .expect("write fake claude");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

fn task_dir(home: &protocol::MyrletHome) -> PathBuf {
    home.worker_tasks_dir().join(TASK)
}

fn control_frame(request_id: &str, operation: &str, message: Option<&str>) -> (Value, String) {
    let mut payload = json!({ "taskId": TASK, "requestId": request_id, "operation": operation });
    if let Some(message) = message {
        payload["message"] = json!(message);
        payload["delivery"] = json!("followUp");
    }
    let frame = support::hub_frame("task.control", payload);
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    (frame, message_id)
}

/// Read Worker frames until one `task.control_result` whose `requestId` matches.
async fn control_reply(hub: &mut StubHub, request_id: &str, limit: Duration) -> Value {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!left.is_zero(), "no control reply for {request_id}");
        let frame = tokio::time::timeout(left, hub.next_frame_within(Duration::from_secs(3600)))
            .await
            .expect("a frame");
        if frame["kind"] == "task.control_result" && frame["payload"]["requestId"] == request_id {
            return frame["payload"].clone();
        }
    }
}

/// The number of `user` records the native process received so far.
fn turns_received(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("stdin.log"))
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains("\"type\":\"user\""))
        .count()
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
    let pid = support::stored_record(&running.home, TASK)
        .and_then(|record| record.execution_ref)
        .map(|reference| reference.to_string());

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
    let (frame, _) = control_frame("req_idle", "append", Some("address the review comments"));
    hub.send_frame(frame);
    let reply = control_reply(&mut hub, "req_idle", Duration::from_secs(10)).await;
    assert_eq!(reply["outcome"], "accepted");
    assert_eq!(reply["delivery"], "followUp");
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
    assert!(reply.get("delivery").is_none());
    let finish = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Report::Finish { task_id, .. } = hub.next_report().await {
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

    // The next heartbeat carries exactly this Task's current observation.
    let observation = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
            if frame["kind"] == "worker.heartbeat" {
                if let Some(states) = frame["payload"]["executionStates"].as_array() {
                    if let Some(entry) = states.iter().find(|entry| entry["taskId"] == TASK) {
                        return entry.clone();
                    }
                }
            }
        }
    })
    .await;
    assert!(
        observation.is_ok(),
        "the heartbeat observes the live manual execution"
    );
    assert_eq!(observation.unwrap()["state"], "idle");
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
    // Reading the first prompt settles once, then closing the read side keeps the process
    // alive (it never exits) while any further write fails with a broken pipe.
    std::fs::write(
        &fake,
        "#!/bin/sh\n\
IFS= read -r line || true\n\
printf '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false}\\n'\n\
exec 0<&-\n\
exec sleep 120\n",
    )
    .expect("write fake");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let running = support::boot(
        &hub,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    hub.complete_handshake().await;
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
    // Wait for the first turn to settle (one `result` line in the captured stdout).
    let dir = task_dir(&running.home);
    assert!(
        support::eventually(
            || std::fs::read(dir.join("events.jsonl")).is_ok_and(|bytes| bytes
                .windows(b"\"result\"".len())
                .any(|w| w == b"\"result\"")),
            Duration::from_secs(15),
        )
        .await,
        "the first turn settled before the dead-pipe append"
    );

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
            if let Report::Finish { task_id, .. } = hub.next_report().await {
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
            if let Report::Finish { task_id, .. } = hub.next_report().await {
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
                Report::Finish { task_id, .. } if task_id == TASK => return,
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
        let task_id = protocol::TaskId::new(TASK);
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
                if let Some(states) = frame["payload"]["executionStates"].as_array() {
                    assert!(
                        !states.iter().any(|entry| entry["taskId"] == TASK),
                        "a lost-control execution must not be observed: {states:?}"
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
                if let Some(states) = frame["payload"]["executionStates"].as_array() {
                    if let Some(entry) = states.iter().find(|entry| entry["taskId"] == TASK) {
                        return entry["state"].as_str().unwrap_or_default().to_owned();
                    }
                }
            }
        }
    })
    .await;
    assert_eq!(
        observed.as_deref(),
        Ok("idle"),
        "the execution survived the disconnect"
    );
    assert_eq!(
        support::occupied_slots(&running.home),
        vec![protocol::SlotId::new("slot-1")],
        "the Slot is retained across a temporary disconnect"
    );

    // A further Append after reconnect runs another turn on the same process.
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
    // Start a turn that never settles, before the deadline; it must not buy a new deadline.
    let (frame, _) = control_frame("req_run", "append", Some("a long turn"));
    hub.send_frame(frame);
    let reply = control_reply(&mut hub, "req_run", Duration::from_secs(10)).await;
    assert_eq!(reply["outcome"], "accepted", "{reply}");
    let finish = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Report::Finish { task_id, .. } = hub.next_report().await {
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
            if let Report::Finish { task_id, .. } = hub.next_report().await {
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
