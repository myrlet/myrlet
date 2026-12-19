//! Non-destructive `worker.yaml` hot reload through the real `SIGHUP` path.
//!
//! Each test runs one Worker runtime in its own multi-thread Tokio test and serializes on a
//! static lock because the signal is process-wide.

#![cfg(unix)]

use std::path::Path;
use std::time::Duration;

use protocol::{ExecutorInventory, ExecutorKind, MyrletHome, WorkerInventory};
use serde_json::Value;

use crate::support::{self, Report, StubHub};

static RELOAD_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const TASK_ONE: &str = "E9G7K3M1P5Q8R2T4";
const TASK_TWO: &str = "F3H6J9K2N5P8Q1S4";
const TASK_THREE: &str = "G4J7M2P9Q1R5T8V3";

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

fn turns_received(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("stdin.log"))
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains("\"type\":\"user\""))
        .count()
}

fn expected_inventory(
    slots: u16,
    capabilities: &[&str],
    executor: ExecutorKind,
    models: &[&str],
) -> Value {
    serde_json::to_value(WorkerInventory {
        slots,
        capabilities: capabilities.iter().map(|name| (*name).to_owned()).collect(),
        executors: vec![ExecutorInventory {
            kind: executor,
            name: None,
            models: models.iter().map(|model| (*model).to_owned()).collect(),
        }],
        os_family: execution::config::detect_os_family(),
    })
    .expect("inventory JSON")
}

async fn send_sighup() {
    // SAFETY: raise sends a signal to the current process; it touches no memory.
    unsafe {
        libc::raise(libc::SIGHUP);
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
}

/// Read frames until the Worker sends a heartbeat carrying exactly `expected` inventory.
/// A reconnect (`worker.hello`) is a test failure: the refresh must use the existing session.
async fn await_inventory(hub: &mut StubHub, expected: Value) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!left.is_zero(), "no inventory heartbeat for {expected}");
        let frame = hub.next_frame_within(left).await;
        match frame["kind"].as_str() {
            Some("worker.hello") => {
                panic!("the Worker reconnected instead of refreshing inventory: {frame}")
            }
            Some("worker.heartbeat") => {
                if let Some(inventory) = frame["payload"].get("inventory") {
                    if !inventory.is_null() {
                        if inventory == &expected {
                            return inventory.clone();
                        }
                        panic!("unexpected reloaded inventory: {inventory}, expected {expected}");
                    }
                }
            }
            _ => {}
        }
    }
}

/// Assert that no heartbeat carries an inventory refresh for `window` and that the Worker
/// stays on the existing session.
async fn assert_no_inventory_refresh(hub: &mut StubHub, window: Duration) {
    let result = tokio::time::timeout(window, async {
        loop {
            let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
            match frame["kind"].as_str() {
                Some("worker.hello") => {
                    panic!("rejected reload caused a reconnect: {frame}")
                }
                Some("worker.heartbeat") => {
                    assert!(
                        frame["payload"].get("inventory").is_none(),
                        "rejected reload published inventory: {frame}"
                    );
                }
                _ => {}
            }
        }
    })
    .await;
    assert!(
        result.is_err(),
        "a rejected reload must not publish an inventory refresh"
    );
}

async fn assert_no_new_claim(hub: &mut StubHub, window: Duration) {
    let result = tokio::time::timeout(window, async {
        loop {
            if let Report::Claim { task_id, .. } = hub.next_report().await {
                panic!("unexpected claim for {task_id}");
            }
        }
    })
    .await;
    assert!(result.is_err(), "no new claim was expected");
}

async fn await_claim(hub: &mut StubHub, task_id: &str) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!left.is_zero(), "no claim for {task_id}");
        match tokio::time::timeout(left, hub.next_report()).await {
            Ok(Report::Claim {
                task_id: claimed,
                slot_id,
                ..
            }) if claimed == task_id => return slot_id,
            Ok(_) => {}
            Err(_) => panic!("no claim for {task_id}"),
        }
    }
}

async fn wait_rounds_settled(home: &MyrletHome, task_id: &str, rounds: usize) {
    assert!(
        support::eventually(
            || support::stored_record(home, task_id).is_some_and(|record| {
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

fn control_frame(task_id: &str, request_id: &str, operation: &str, message: Option<&str>) -> Value {
    let mut payload = serde_json::json!({
        "taskId": task_id,
        "requestId": request_id,
        "operation": operation,
    });
    if let Some(message) = message {
        payload["message"] = serde_json::json!(message);
    }
    support::hub_frame("task.control", payload)
}

async fn control_reply(hub: &mut StubHub, request_id: &str, limit: Duration) -> Value {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(!left.is_zero(), "no control reply for {request_id}");
        let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
        if frame["kind"] == "task.control_result" && frame["payload"]["requestId"] == request_id {
            return frame["payload"].clone();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sighup_reloads_inventory_and_preserves_a_live_idle_manual_task() {
    let _serial = RELOAD_TEST_LOCK.lock().await;
    let mut hub = support::start_with_manual_executor(ExecutorKind::Claude).await;
    let fixture = tempfile::tempdir().expect("fixture dir");
    let fake = fixture.path().join("claude");
    write_fake_claude(&fake);
    let initial = format!(
        "hub: {}\nshutdownTimeoutMs: 1000\nslots: 1\ncapabilities: [old-cap]\n\
         executors:\n  - kind: claude\n    path: {}\n    models: [old-model]\n",
        hub.url,
        fake.display()
    );
    let running = support::boot(&hub, &initial);

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(
        hello["payload"]["inventory"],
        expected_inventory(1, &["old-cap"], ExecutorKind::Claude, &["old-model"])
    );
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        200,
        20_000,
    ));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        hub.send_frame(support::wakeup_frame(TASK_ONE));
        match tokio::time::timeout(Duration::from_millis(250), hub.next_report()).await {
            Ok(Report::Claim { task_id, .. }) if task_id == TASK_ONE => break,
            Ok(_) | Err(_) if tokio::time::Instant::now() < deadline => {}
            _ => panic!("the Worker claimed the manual Task"),
        }
    }
    let dir = running.home.worker_tasks_dir().join(TASK_ONE);
    assert!(
        support::eventually(|| turns_received(&dir) >= 1, Duration::from_secs(15)).await,
        "the startup prompt reached the native process"
    );
    wait_rounds_settled(&running.home, TASK_ONE, 1).await;
    let pid = support::stored_record(&running.home, TASK_ONE)
        .and_then(|record| record.execution_ref)
        .map(|reference| reference.to_string());
    assert_eq!(
        support::occupied_slots(&running.home),
        vec![protocol::SlotId::new("slot-1")]
    );
    assert!(
        support::stored_record(&running.home, TASK_ONE)
            .is_some_and(|record| record.finish.is_none()),
        "the manual Task is live idle before the reload"
    );

    let updated = format!(
        "hub: {}\nshutdownTimeoutMs: 1000\nslots: 2\ncapabilities: [new-cap]\n\
         executors:\n  - kind: claude\n    path: {}\n    models: [old-model, new-model]\n",
        hub.url,
        fake.display()
    );
    support::write_config(&running.home, &updated);
    send_sighup().await;
    let inventory = await_inventory(
        &mut hub,
        expected_inventory(
            2,
            &["new-cap"],
            ExecutorKind::Claude,
            &["old-model", "new-model"],
        ),
    )
    .await;
    assert_eq!(inventory["slots"], 2);

    // The live idle manual execution, its Slot, its adapter/session, and its Task record are
    // untouched by the reload.
    assert_eq!(
        support::occupied_slots(&running.home),
        vec![protocol::SlotId::new("slot-1")],
        "the live manual Task keeps its Slot"
    );
    let record = support::stored_record(&running.home, TASK_ONE).expect("task record");
    assert!(
        record.finish.is_none(),
        "the reload never terminates the Task"
    );
    assert_eq!(
        record.execution_ref.map(|reference| reference.to_string()),
        pid,
        "the native execution reference is unchanged"
    );

    hub.send_frame(control_frame(
        TASK_ONE,
        "req_after_reload",
        "append",
        Some("continue after reload"),
    ));
    let reply = control_reply(&mut hub, "req_after_reload", Duration::from_secs(10)).await;
    assert_eq!(reply["outcome"], "accepted");
    assert!(
        support::eventually(|| turns_received(&dir) >= 2, Duration::from_secs(10)).await,
        "the reloaded Worker still controls the same native Session"
    );
    assert!(
        support::stored_record(&running.home, TASK_ONE)
            .is_some_and(|record| record.finish.is_none()),
        "the appended turn runs in the live Task after reload"
    );

    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sighup_rejects_invalid_config_and_hub_changes_atomically() {
    let _serial = RELOAD_TEST_LOCK.lock().await;
    let mut hub = support::start().await;
    let process_executor =
        "executors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", \"sleep 30\"]\n";
    let initial = format!(
        "hub: {}\nshutdownTimeoutMs: 1000\nslots: 1\ncapabilities: [old-cap]\n{}",
        hub.url, process_executor
    );
    let running = support::boot(&hub, &initial);

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(
        hello["payload"]["inventory"],
        expected_inventory(1, &["old-cap"], ExecutorKind::Process, &[])
    );
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        200,
        20_000,
    ));

    hub.send_frame(support::wakeup_frame(TASK_ONE));
    assert_eq!(await_claim(&mut hub, TASK_ONE).await, "slot-1");
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK_ONE)
                .is_some_and(|record| record.execution_ref.is_some()),
            Duration::from_secs(5)
        )
        .await,
        "the running Task has an execution identity"
    );

    // 1. Malformed YAML is rejected; the previous config stays active.
    support::write_config(&running.home, "hub: [unterminated\n");
    send_sighup().await;
    assert_no_inventory_refresh(&mut hub, Duration::from_millis(600)).await;

    // 2. A syntactically valid file that fails the shared validation path is also rejected.
    let invalid_config = format!(
        "hub: {}\nshutdownTimeoutMs: 1000\nslots: 257\ncapabilities: [leaked]\n{}",
        hub.url, process_executor
    );
    support::write_config(&running.home, &invalid_config);
    send_sighup().await;
    assert_no_inventory_refresh(&mut hub, Duration::from_millis(600)).await;

    // 3. A valid file changing the non-reloadable hub URL is rejected atomically, even
    //    though it also changes otherwise-reloadable capabilities.
    let changed_hub = format!(
        "hub: http://127.0.0.1:1\nshutdownTimeoutMs: 1000\nslots: 1\ncapabilities: [leaked-by-hub]\n{}",
        process_executor
    );
    support::write_config(&running.home, &changed_hub);
    send_sighup().await;
    assert_no_inventory_refresh(&mut hub, Duration::from_millis(600)).await;

    // The retained configuration is still slots=1 (so the occupied Slot admits no second
    // Task) and the running Task was never terminated.
    hub.send_frame(support::wakeup_frame(TASK_TWO));
    assert_no_new_claim(&mut hub, Duration::from_millis(600)).await;
    assert_eq!(
        support::occupied_slots(&running.home),
        vec![protocol::SlotId::new("slot-1")]
    );
    assert!(
        support::stored_record(&running.home, TASK_ONE)
            .is_some_and(|record| record.finish.is_none()),
        "rejected reloads leave the live Task running"
    );

    // A subsequent valid reload against the original Hub still applies, proving the failed
    // reloads left the old configuration and connection intact.
    let valid = format!(
        "hub: {}\nshutdownTimeoutMs: 1000\nslots: 1\ncapabilities: [new-cap]\n{}",
        hub.url, process_executor
    );
    support::write_config(&running.home, &valid);
    send_sighup().await;
    await_inventory(
        &mut hub,
        expected_inventory(1, &["new-cap"], ExecutorKind::Process, &[]),
    )
    .await;

    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn slots_scale_up_claims_immediately_and_scale_down_drains_without_overclaiming() {
    let _serial = RELOAD_TEST_LOCK.lock().await;
    let mut hub = support::start().await;
    let hub_url = hub.url.clone();
    let yaml = |slots: u16| {
        format!(
            "hub: {hub_url}\nshutdownTimeoutMs: 1000\nslots: {slots}\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", \"sleep 4\"]\n"
        )
    };
    let running = support::boot(&hub, &yaml(1));

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(hello["payload"]["inventory"]["slots"], 1);
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        200,
        20_000,
    ));

    hub.send_frame(support::wakeup_frame(TASK_ONE));
    assert_eq!(await_claim(&mut hub, TASK_ONE).await, "slot-1");
    assert!(
        support::eventually(
            || support::occupied_slots(&running.home).len() == 1,
            Duration::from_secs(5)
        )
        .await
    );

    // Scale up: the new Slot is claimable immediately after the inventory refresh.
    support::write_config(&running.home, &yaml(2));
    send_sighup().await;
    await_inventory(
        &mut hub,
        expected_inventory(2, &[], ExecutorKind::Process, &[]),
    )
    .await;
    hub.send_frame(support::wakeup_frame(TASK_TWO));
    assert_eq!(await_claim(&mut hub, TASK_TWO).await, "slot-2");
    assert!(
        support::eventually(
            || support::occupied_slots(&running.home).len() == 2,
            Duration::from_secs(5)
        )
        .await
    );

    // Scale down below the active count: no new claim is accepted, and both Tasks continue
    // naturally (no cancel, no Finish, both Slots stay occupied until their processes end).
    support::write_config(&running.home, &yaml(1));
    send_sighup().await;
    await_inventory(
        &mut hub,
        expected_inventory(1, &[], ExecutorKind::Process, &[]),
    )
    .await;
    assert!(
        support::stored_record(&running.home, TASK_ONE)
            .is_some_and(|record| record.finish.is_none())
            && support::stored_record(&running.home, TASK_TWO)
                .is_some_and(|record| record.finish.is_none()),
        "scale-down does not terminate existing Tasks"
    );
    assert_eq!(support::occupied_slots(&running.home).len(), 2);

    hub.send_frame(support::wakeup_frame(TASK_THREE));
    assert_no_new_claim(&mut hub, Duration::from_millis(700)).await;
    assert!(
        support::stored_record(&running.home, TASK_THREE).is_none(),
        "no over-limit Task is registered during scale-down"
    );

    // Natural drain: once both existing Tasks end, the Worker claims again within the new
    // Slot count.
    assert!(
        support::eventually(
            || support::occupied_slots(&running.home).is_empty(),
            Duration::from_secs(15)
        )
        .await,
        "the two existing Tasks drain naturally"
    );
    hub.send_frame(support::wakeup_frame(TASK_THREE));
    assert_eq!(await_claim(&mut hub, TASK_THREE).await, "slot-1");

    running.stop().await;
}
