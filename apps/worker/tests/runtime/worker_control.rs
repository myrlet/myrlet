//! Live control on the Worker: `task.control` is answered off the session loop with
//! `replyTo`, a wait deadline is persisted before the answer leaves, the runtime-owned expiry
//! ends the execution without recording a Hub cancel answer, control never delays
//! `task.cancel`, and a re-adopted interactive execution is ended on restart.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use myrlet_protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ExecutionCondition, ExecutorKind,
};
use serde_json::{json, Value};

use crate::support::interactive::{accepted, state, FakeInteractive, Responder};
use crate::support::{self, Report, StubHub};

const TASK: &str = "task_control";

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

/// One `task.control` frame and its `messageId`.
fn control_frame(request_id: &str, operation: &str) -> (Value, String) {
    let frame = support::hub_frame(
        "task.control",
        json!({ "taskId": TASK, "requestId": request_id, "operation": operation }),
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
async fn control_round_trips_and_the_wait_deadline_is_persisted_before_the_reply() {
    let adapter = FakeInteractive::new(
        30,
        responder(|operation| match operation {
            ControlOperation::Pause => (
                Duration::ZERO,
                accepted(state(
                    ExecutionCondition::Paused,
                    Some(myrlet_protocol::now_ms() + 600_000),
                )),
            ),
            _ => (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Running, None)),
            ),
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;

    let (frame, message_id) = control_frame("req_pause", "pause");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .expect("the Worker answers the control request");
    // The deadline is already durable when the reply is observed.
    let stored = support::stored_record(&running.home, TASK).unwrap();
    assert_eq!(reply["replyTo"], message_id);
    assert_eq!(reply["payload"]["taskId"], TASK);
    assert_eq!(reply["payload"]["requestId"], "req_pause");
    assert_eq!(reply["payload"]["operation"], "pause");
    assert_eq!(reply["payload"]["outcome"], "accepted");
    let deadline = reply["payload"]["state"]["waitDeadlineMs"]
        .as_i64()
        .unwrap();
    assert_eq!(stored.interactive_wait_deadline_ms, Some(deadline));

    // A repeated request is forwarded unchanged: dedupe is the adapter's job.
    let (frame, message_id) = control_frame("req_pause", "pause");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(reply["replyTo"], message_id);
    let forwarded = adapter.controls();
    assert_eq!(forwarded.len(), 2);
    assert_eq!(forwarded[0], forwarded[1]);
    assert_eq!(
        support::stored_record(&running.home, TASK)
            .unwrap()
            .interactive_wait_deadline_ms,
        Some(deadline),
        "a duplicate observation never extends the wait"
    );

    // An accepted Resume clears the deadline; a status read changes nothing.
    let (frame, _) = control_frame("req_resume", "resume");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(reply["payload"]["outcome"], "accepted");
    assert_eq!(
        support::stored_record(&running.home, TASK)
            .unwrap()
            .interactive_wait_deadline_ms,
        None
    );

    // A Task the Worker does not hold has no live execution.
    hub.send_frame(support::hub_frame(
        "task.control",
        json!({ "taskId": "task_unknown", "requestId": "req_x", "operation": "status" }),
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
async fn an_expired_wait_ends_the_execution_without_a_hub_cancel_answer() {
    // One Pause, one deadline: every answer reports the same wait, so expiry sees it expired
    // instead of inventing a new later Pause.
    let at = myrlet_protocol::now_ms() + 700;
    let adapter = FakeInteractive::new(
        30,
        responder(move |_| {
            (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Paused, Some(at))),
            )
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;
    let (frame, _) = control_frame("req_pause", "pause");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(reply["payload"]["outcome"], "accepted");

    let finish = tokio::time::timeout(Duration::from_secs(15), async {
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
        "expiry ends handling, which converges Finish"
    );
    assert_eq!(
        adapter.cancels(),
        1,
        "expiry stops the execution through cancel"
    );
    let record = support::stored_record(&running.home, TASK).unwrap();
    assert!(
        record.cancel.is_none(),
        "local expiry records no Hub cancel answer"
    );
    assert_eq!(record.interactive_wait_deadline_ms, None);
    assert!(
        !hub.saw_cancelled(),
        "no task.cancelled is reported for expiry"
    );
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_control_never_delays_cancellation() {
    let adapter = FakeInteractive::new(
        30,
        responder(|_| {
            (
                Duration::from_secs(6),
                ControlAnswer::bare(
                    ControlOutcome::Uncertain,
                    myrlet_protocol::ControlReason::InterruptUnconfirmed,
                ),
            )
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;
    let (frame, message_id) = control_frame("req_pause", "pause");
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
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(10))
        .await
        .expect("the slow control still answers");
    assert_eq!(reply["replyTo"], message_id);
    assert_eq!(reply["payload"]["reason"], "interruptUnconfirmed");
    running.stop().await;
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
    let identity = myrlet_worker::ProcessIdentity::capture(pid).expect("identity");
    // Reap the child once it is killed, so the group is observed gone.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    {
        let store = myrlet_worker::TaskStore::open(home.worker_tasks_dir()).unwrap();
        let task_id = myrlet_protocol::TaskId::new(TASK);
        let task_dir = store.task_dir(&task_id).unwrap();
        let mut record = myrlet_worker::LocalTaskRecord::new(
            task_id,
            myrlet_protocol::SlotId::new("slot-1"),
            ExecutorKind::Claude,
            task_dir,
        );
        record.execution_ref = Some(myrlet_protocol::ExecutionRef::new(identity.encode()));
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
            if let Report::Finish { task_id, .. } = hub.next_report().await {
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

    let (frame, _) = control_frame("req_status", "status");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(reply["payload"]["outcome"], "unavailable");
    running.stop().await;
}

/// A responder whose Pause deadline is fixed at its first use, like one native Pause.
fn once_deadline(after_ms: i64) -> impl Fn() -> i64 + Clone + Send + Sync + 'static {
    let deadline = Arc::new(std::sync::OnceLock::new());
    move || *deadline.get_or_init(|| myrlet_protocol::now_ms() + after_ms)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_continuation_observed_after_the_pause_clears_the_wait_instead_of_expiring() {
    let deadline = once_deadline(700);
    let adapter = FakeInteractive::new(
        30,
        responder(move |operation| match operation {
            ControlOperation::Pause => (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Paused, Some(deadline()))),
            ),
            // The machine later saw the native turn run again (a late Resume landed).
            _ => (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Running, None)),
            ),
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;
    let (frame, _) = control_frame("req_pause", "pause");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(reply["payload"]["outcome"], "accepted");
    let home = running.home.clone();
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK)
                .is_some_and(|record| record.interactive_wait_deadline_ms.is_none()),
            Duration::from_secs(5),
        )
        .await,
        "expiry re-reads the live state and clears the stale deadline"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(adapter.cancels(), 0, "a running execution is never expired");
    assert!(adapter
        .controls()
        .iter()
        .any(|request| request.operation == ControlOperation::Status));
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_without_live_state_is_followed_by_a_status_read_that_bounds_the_wait() {
    let deadline = once_deadline(1_500);
    let reported = deadline.clone();
    let adapter = FakeInteractive::new(
        30,
        responder(move |operation| match operation {
            ControlOperation::Pause => (
                Duration::ZERO,
                ControlAnswer::bare(
                    ControlOutcome::Uncertain,
                    myrlet_protocol::ControlReason::NativeDeliveryUnknown,
                ),
            ),
            _ => (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Pausing, Some(reported()))),
            ),
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;
    let (frame, _) = control_frame("req_pause", "pause");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(reply["payload"]["outcome"], "uncertain");
    let home = running.home.clone();
    let expected = deadline();
    assert!(
        support::eventually(
            || support::stored_record(&home, TASK)
                .is_some_and(|record| record.interactive_wait_deadline_ms == Some(expected)),
            Duration::from_secs(5),
        )
        .await,
        "the machine's wait is persisted from a status read"
    );
    assert!(
        support::eventually(|| adapter.cancels() == 1, Duration::from_secs(10)).await,
        "and armed: the wait expires"
    );
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_submit_never_stops_heartbeats_control_or_cancellation() {
    let adapter = FakeInteractive::slow(
        30,
        Duration::from_secs(4),
        responder(|_| {
            (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Running, None)),
            )
        }),
    );
    let mut hub = support::start_with_claude_executor().await;
    let running = support::boot_with_adapter(
        &hub,
        &yaml(&hub),
        ExecutorKind::Claude,
        Arc::clone(&adapter) as Arc<dyn myrlet_worker::ExecutorAdapter>,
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
    let (frame, message_id) = control_frame("req_status", "status");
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

/// The Task's local directory, where `task.json` is written atomically.
fn task_dir(running: &support::Running) -> std::path::PathBuf {
    running.home.worker_tasks_dir().join(TASK)
}

/// Make the Task directory unwritable (a failing Store write) or writable again.
fn set_writable(running: &support::Running, writable: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if writable { 0o700 } else { 0o500 };
    std::fs::set_permissions(task_dir(running), std::fs::Permissions::from_mode(mode))
        .expect("chmod the Task directory");
}

/// A Pause whose deadline cannot be persisted still gets an in-memory expiry, and expiry
/// works while the Store is unavailable; the record then converges once writes succeed.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_survives_a_failed_deadline_write_and_still_expires() {
    let at = myrlet_protocol::now_ms() + 2_500;
    let adapter = FakeInteractive::new(
        30,
        responder(move |operation| match operation {
            ControlOperation::Pause | ControlOperation::Status => (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Paused, Some(at))),
            ),
            _ => (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Running, None)),
            ),
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;
    set_writable(&running, false);

    let (frame, _) = control_frame("req_pause", "pause");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .expect("the Worker answers even when the deadline cannot be stored");
    assert_eq!(
        reply["payload"]["outcome"], "uncertain",
        "an unpersisted wait is never exposed as accepted: {reply}"
    );
    assert_eq!(reply["payload"]["reason"], "nativeDeliveryUnknown");
    assert_eq!(
        support::stored_record(&running.home, TASK)
            .expect("record")
            .interactive_wait_deadline_ms,
        None,
        "the failed write changed nothing durable"
    );

    // The fallback timer still ends the execution while the Store stays unavailable.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while adapter.cancels() == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the in-memory expiry must end a wait whose deadline could not be persisted"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    set_writable(&running, true);
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK)
                .is_some_and(|record| record.group_observed_gone || record.finish_acked()),
            Duration::from_secs(15),
        )
        .await,
        "the ended execution converges once the Store is writable again"
    );
}

/// A failed deadline clear does not block the continuation or leave a stale kill: the next
/// expiry re-reads the live state, observes the running execution and clears the deadline.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_deadline_clear_never_blocks_the_next_control() {
    let at = myrlet_protocol::now_ms() + 60_000;
    let resumed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = Arc::clone(&resumed);
    let adapter = FakeInteractive::new(
        30,
        responder(move |operation| match operation {
            ControlOperation::Pause => (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Paused, Some(at))),
            ),
            ControlOperation::Resume => {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                (
                    Duration::ZERO,
                    accepted(state(ExecutionCondition::Running, None)),
                )
            }
            _ => (
                Duration::ZERO,
                accepted(state(
                    if flag.load(std::sync::atomic::Ordering::SeqCst) {
                        ExecutionCondition::Running
                    } else {
                        ExecutionCondition::Paused
                    },
                    None,
                )),
            ),
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;

    let (frame, _) = control_frame("req_pause", "pause");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .expect("pause answered");
    assert_eq!(reply["payload"]["outcome"], "accepted");

    // The clear fails; the request still proceeds on the machine's live answer.
    set_writable(&running, false);
    let (frame, message_id) = control_frame("req_resume", "resume");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .expect("resume answered");
    assert_eq!(reply["replyTo"], message_id);
    assert_eq!(reply["payload"]["outcome"], "uncertain");
    assert_eq!(reply["payload"]["reason"], "nativeDeliveryUnknown");
    set_writable(&running, true);

    // The failed clear left the bound in place; the next answer persists the continuation
    // once the Store is writable again, and the execution is never killed.
    let (frame, _) = control_frame("req_status", "status");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .expect("status answered");
    assert_eq!(reply["payload"]["outcome"], "accepted");
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK)
                .is_some_and(|record| record.interactive_wait_deadline_ms.is_none()),
            Duration::from_secs(10),
        )
        .await,
        "the stale deadline is cleared once the Store accepts writes again"
    );
    assert_eq!(adapter.cancels(), 0, "a running execution is not killed");
}

/// A shorter deadline reported later is persisted only when the Store accepts it; a failed
/// update answers `uncertain` and leaves the previous deadline intact.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_deadline_update_keeps_the_previous_bound_and_recovers() {
    let first = myrlet_protocol::now_ms() + 60_000;
    let second = myrlet_protocol::now_ms() + 30_000;
    let adapter = FakeInteractive::new(
        30,
        responder(move |operation| match operation {
            ControlOperation::Pause => (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Paused, Some(first))),
            ),
            _ => (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Paused, Some(second))),
            ),
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;

    let (frame, _) = control_frame("req_pause", "pause");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .expect("pause answered");
    assert_eq!(reply["payload"]["outcome"], "accepted");
    assert_eq!(
        support::stored_record(&running.home, TASK)
            .expect("record")
            .interactive_wait_deadline_ms,
        Some(first)
    );

    set_writable(&running, false);
    let (frame, _) = control_frame("req_status", "status");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .expect("status answered");
    assert_eq!(reply["payload"]["outcome"], "uncertain");
    assert_eq!(
        support::stored_record(&running.home, TASK)
            .expect("record")
            .interactive_wait_deadline_ms,
        Some(first),
        "a failed update never widens or loses the previous bound"
    );

    set_writable(&running, true);
    let (frame, _) = control_frame("req_status_2", "status");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .expect("status answered");
    assert_eq!(reply["payload"]["outcome"], "accepted");
    assert_eq!(
        support::stored_record(&running.home, TASK)
            .expect("record")
            .interactive_wait_deadline_ms,
        Some(second),
        "the next answer persists the shorter bound"
    );
}

/// An unreadable live state at the deadline is never treated as a continuation: the
/// execution is ended at the bound (fail closed) rather than clearing the wait.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_state_at_the_deadline_still_ends_the_wait() {
    let at = myrlet_protocol::now_ms() + 1_500;
    let adapter = FakeInteractive::new(
        30,
        responder(move |operation| match operation {
            ControlOperation::Pause => (
                Duration::ZERO,
                accepted(state(ExecutionCondition::Paused, Some(at))),
            ),
            // The control channel answers without a live state: unknown, not "running".
            _ => (
                Duration::ZERO,
                ControlAnswer {
                    outcome: ControlOutcome::Uncertain,
                    delivery: None,
                    reason: None,
                    state: None,
                },
            ),
        }),
    );
    let (mut hub, running) = claimed(Arc::clone(&adapter)).await;

    let (frame, _) = control_frame("req_pause", "pause");
    hub.send_frame(frame);
    let reply = frame_of(&mut hub, "task.control_result", Duration::from_secs(5))
        .await
        .expect("pause answered");
    assert_eq!(reply["payload"]["outcome"], "accepted");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while adapter.cancels() == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "an unreadable state must fail closed and end the execution"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        support::eventually(
            || support::stored_record(&running.home, TASK)
                .is_some_and(|record| record.interactive_wait_deadline_ms.is_none()),
            Duration::from_secs(10),
        )
        .await,
        "the deadline is cleared after the execution is ended"
    );
}
