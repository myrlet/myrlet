//! Live append control on the Worker: `task.control` is answered off the session loop with
//! `replyTo`, control never delays `task.cancel`, and a re-adopted interactive execution is
//! ended on restart.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use protocol::{ControlAnswer, ControlOperation, ControlOutcome, ControlReason, ExecutorKind};
use serde_json::{json, Value};

use crate::support::interactive::{FakeInteractive, Responder};
use crate::support::{self, Report, StubHub};

const TASK: &str = "5Y2FDVP30BKSZ7H8";

fn yaml(hub: &StubHub) -> String {
    format!(
        "hub: {}\nshutdownTimeoutMs: 2000\nslots: 1\nexecutors:\n  - kind: claude\n    path: /bin/sh\n",
        hub.url
    )
}

/// Boot a Worker with `adapter` as its `claude` bridge and let it claim [`TASK`].
async fn claimed(adapter: Arc<FakeInteractive>) -> (StubHub, support::Running) {
    let mut hub = support::start_with_claude_executor().await;
    let running = support::boot_with_adapter(&hub, &yaml(&hub), ExecutorKind::Claude, adapter);
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let home = running.home.clone();
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK)
                .is_some_and(|record| record.execution_ref.is_some()),
            Duration::from_secs(10),
        )
        .await,
        "the claimed execution started"
    );
    (hub, running)
}

/// One `task.control` append frame and its `messageId`.
fn control_frame(request_id: &str, message: &str) -> (Value, String) {
    let frame = support::hub_frame(
        "task.control",
        json!({
            "taskId": TASK,
            "requestId": request_id,
            "operation": "append",
            "message": message,
        }),
    );
    let message_id = frame["messageId"].as_str().unwrap().to_owned();
    (frame, message_id)
}

/// The next Worker frame of `kind`, skipping heartbeats and anything else.
async fn frame_of(hub: &mut StubHub, kind: &str, limit: Duration) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        let frame = tokio::time::timeout(left, hub.next_frame_within(Duration::from_secs(3600)))
            .await
            .ok()?;
        if frame["kind"] == kind {
            return Some(frame);
        }
    }
}

fn responder(
    answer: impl Fn(ControlOperation) -> (Duration, ControlAnswer) + Send + Sync + 'static,
) -> Responder {
    Box::new(move |request| answer(request.operation))
}

#[tokio::test(flavor = "multi_thread")]
async fn append_round_trips_and_a_duplicate_request_is_forwarded_unchanged() {
    let adapter = FakeInteractive::new(
        30,
        responder(|_| {
            (
                Duration::ZERO,
                ControlAnswer {
                    round_number: Some(1),
                    starts_round: false,
                    outcome: ControlOutcome::Accepted,
                    reason: None,
                },
            )
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;

    let (frame, message_id) = control_frame("req_append", "also the changelog");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .expect("the Worker answers the control request");
    assert_eq!(reply["replyTo"], message_id);
    assert_eq!(reply["payload"]["taskId"], TASK);
    assert_eq!(reply["payload"]["requestId"], "req_append");
    assert_eq!(reply["payload"]["operation"], "append");
    assert_eq!(reply["payload"]["outcome"], "accepted");
    assert!(reply["payload"]["reason"].is_null());
    assert!(
        reply["payload"].get("state").is_none(),
        "append has no live-status state"
    );

    // A repeated request is forwarded unchanged: request-ID dedupe is the adapter's job.
    let (frame, message_id) = control_frame("req_append", "also the changelog");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(reply["replyTo"], message_id);
    let forwarded = adapter.controls();
    assert_eq!(forwarded.len(), 2);
    assert_eq!(forwarded[0], forwarded[1]);
    assert_eq!(forwarded[0].operation, ControlOperation::Append);

    // A Task the Worker does not hold has no live execution.
    hub.send_frame(support::hub_frame(
        "task.control",
        json!({
            "taskId": "GRRCC7P34AM59F7W",
            "requestId": "req_x",
            "operation": "append",
            "message": "hello",
        }),
    ));
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(reply["payload"]["outcome"], "unavailable");
    assert_eq!(reply["payload"]["reason"], "noLiveExecution");
    assert_eq!(adapter.cancels(), 0);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_append_never_delays_cancellation() {
    let adapter = FakeInteractive::new(
        30,
        responder(|_| {
            (
                Duration::from_secs(6),
                ControlAnswer::bare(
                    ControlOutcome::Uncertain,
                    ControlReason::NativeDeliveryUnknown,
                ),
            )
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;
    let (frame, message_id) = control_frame("req_slow", "take your time");
    hub.send_frame(frame);
    // Let the control reach the adapter, then cancel while it is still waiting.
    assert!(support::eventually(|| adapter.controls().len() == 1, Duration::from_secs(5)).await);
    let started = std::time::Instant::now();
    hub.send_frame(hub.cancel_frame(TASK));
    let cancelled = frame_of(&mut hub, "task.cancelled", Duration::from_secs(5))
        .await
        .expect("cancellation is answered while the control is pending");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(cancelled["payload"]["taskId"], TASK);
    assert_eq!(adapter.cancels(), 1, "the first cancel runs once");
    // A duplicate task.cancel replays the recorded answer and never cancels twice.
    hub.send_frame(hub.cancel_frame(TASK));
    let duplicate = frame_of(&mut hub, "task.cancelled", Duration::from_secs(5))
        .await
        .expect("the duplicate cancel is answered from the immutable recorded answer");
    assert_eq!(duplicate["payload"], cancelled["payload"]);
    assert_eq!(adapter.cancels(), 1, "no duplicate cancel side effect");
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(10))
        .await
        .expect("the slow control still answers");
    assert_eq!(reply["replyTo"], message_id);
    assert_eq!(reply["payload"]["reason"], "nativeDeliveryUnknown");
    running.stop().await;
}

async fn failed_cancel_save() -> (StubHub, support::Running, Arc<FakeInteractive>, Value) {
    use std::os::unix::fs::PermissionsExt;

    let adapter = FakeInteractive::new(30, responder(|_| unreachable!()));
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;
    let dir = running.home.worker_tasks_dir().join(TASK);
    let limit = Duration::from_secs(5);

    // An unsafe directory rejects the write.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    hub.send_frame(hub.cancel_frame(TASK));
    let first = frame_of(&mut hub, "task.cancelled", limit).await.unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(support::stored_record(&running.home, TASK)
        .unwrap()
        .cancel
        .is_none());

    (hub, running, adapter, first)
}

#[tokio::test(flavor = "multi_thread")]
async fn replay_after_a_failed_cancel_save_reuses_the_first_answer() {
    let (mut hub, running, adapter, first) = failed_cancel_save().await;
    let limit = Duration::from_secs(5);
    // Drop the first reply without an ACK and replay with a different reason.
    hub.send_frame(support::hub_frame(
        "task.cancel",
        json!({"taskId": TASK, "reason": "different replay reason"}),
    ));
    let replay = frame_of(&mut hub, "task.cancelled", limit).await.unwrap();
    assert_eq!(adapter.cancels(), 1);
    assert_eq!(first["payload"], replay["payload"]);
    let retry = frame_of(&mut hub, "task.cancelled", limit).await.unwrap();
    assert_eq!(retry["payload"], first["payload"]);
    hub.send_frame(support::cancelled_ack(TASK, true));
    wait_for_cancel_ack(&running).await;
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ack_can_persist_the_unsaved_answer_without_replay() {
    let (hub, running, adapter, _) = failed_cancel_save().await;
    hub.send_frame(support::cancelled_ack(TASK, false));
    wait_for_cancel_ack(&running).await;
    assert_eq!(adapter.cancels(), 1);
    running.stop().await;
}

async fn wait_for_cancel_ack(running: &support::Running) {
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK)
                .and_then(|record| record.cancel)
                .is_some_and(
                    |answer| answer.acked && answer.reason.as_deref() == Some("test cancel")
                ),
            Duration::from_secs(5)
        )
        .await
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn recovery_ends_a_readopted_interactive_execution() {
    use std::os::unix::process::CommandExt;

    let mut hub = support::start().await;
    let (directory, home) = support::temp_home();
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .expect("spawn sleep");
    let pid = child.id();
    let _guard = support::KillOnDrop(pid as i32);
    let identity = execution::ProcessIdentity::capture(pid).expect("identity");
    // Reap the child once it is killed, so the group is observed gone.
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
        assert!(store.register_if_absent(record).unwrap());
    }
    let running = support::boot_in(directory, home, &yaml(&hub), None);
    hub.complete_handshake().await;
    assert!(
        support::eventually(
            || !support::process_alive(pid as i32),
            Duration::from_secs(10)
        )
        .await,
        "the re-adopted interactive execution is ended"
    );
    let finish = tokio::time::timeout(Duration::from_secs(15), async {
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
    assert!(finish.is_ok(), "the ended execution converges Finish");
    let record = support::stored_record(&running.home, TASK).unwrap();
    assert!(
        record.cancel.is_none(),
        "recovery records no Hub cancel answer"
    );

    let (frame, _) = control_frame("req_after", "too late");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(reply["payload"]["outcome"], "unavailable");
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_submit_never_stops_heartbeats_append_or_cancellation() {
    let adapter = FakeInteractive::slow(
        30,
        Duration::from_secs(4),
        responder(|_| {
            (
                Duration::ZERO,
                ControlAnswer::bare(ControlOutcome::Rejected, ControlReason::NoActiveTurn),
            )
        }),
    );
    let mut hub = support::start_with_claude_executor().await;
    let running = support::boot_with_adapter(
        &hub,
        &yaml(&hub),
        ExecutorKind::Claude,
        Arc::clone(&adapter) as Arc<dyn execution::ExecutorAdapter>,
    );
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        300,
        20_000,
    ));
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let started = std::time::Instant::now();

    // While the submit is still running, the session keeps its lease and answers frames.
    let heartbeat = frame_of(&mut hub, "worker.heartbeat", Duration::from_secs(2)).await;
    assert!(heartbeat.is_some(), "heartbeats continue during the submit");
    let (frame, message_id) = control_frame("req_during", "early");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(2))
        .await
        .expect("control is answered during the submit");
    assert_eq!(reply["replyTo"], message_id);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "before the submit ended"
    );

    // A cancellation waits for the launch, so it cancels the real execution.
    hub.send_frame(hub.cancel_frame(TASK));
    let cancelled = frame_of(&mut hub, "task.cancelled", Duration::from_secs(15))
        .await
        .expect("the cancellation is answered once the execution exists");
    assert_eq!(cancelled["payload"]["state"], "confirmed");
    assert_eq!(adapter.cancels(), 1);
    running.stop().await;
}
