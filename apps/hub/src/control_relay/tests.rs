//! Relay bookkeeping without a socket: busy rules, reply matching, stale discard, and the
//! connection-ended split between "never written" and "maybe delivered".

use super::*;

const WORKER: &str = "wkr_000000000000";

fn relay(timeout_ms: u64) -> Arc<ControlRelay> {
    Arc::new(ControlRelay::new(Duration::from_millis(timeout_ms)))
}

fn request(task: &str, request_id: &str, operation: ControlOperation) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new(task),
        request_id: request_id.to_owned(),
        operation,
        message: None,
        delivery: None,
    }
}

fn reply(request: &TaskControlPayload, outcome: ControlOutcome) -> TaskControlReply {
    TaskControlReply::answering(
        request,
        ControlAnswer {
            outcome,
            delivery: None,
            reason: None,
            state: None,
        },
    )
}

#[tokio::test]
async fn a_matching_reply_on_the_same_connection_answers_the_waiter() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER);
    let pause = request("task_1", "req_1", ControlOperation::Pause);
    let (guard, waiter) = relay.begin(&worker, "conn_a", &pause, "msg_1").unwrap();
    assert!(guard.claim_write());
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_1",
        reply(&pause, ControlOutcome::Accepted)
    ));
    assert_eq!(waiter.wait().await.outcome, ControlOutcome::Accepted);
    assert_eq!(
        relay.pending_for(&worker),
        0,
        "the entry is removed on completion"
    );
}

#[tokio::test]
async fn a_reply_that_does_not_match_is_ignored() {
    let relay = relay(100);
    let worker = WorkerId::new(WORKER);
    let pause = request("task_1", "req_1", ControlOperation::Pause);
    let (_guard, waiter) = relay.begin(&worker, "conn_a", &pause, "msg_1").unwrap();
    let mut other_id = reply(&pause, ControlOutcome::Accepted);
    other_id.request_id = "req_2".into();
    let mut other_operation = reply(&pause, ControlOutcome::Accepted);
    other_operation.operation = ControlOperation::Resume;
    let accepted = reply(&pause, ControlOutcome::Accepted);
    assert!(!relay.deliver(&worker, "conn_a", "msg_other", accepted.clone()));
    assert!(!relay.deliver(&worker, "conn_b", "msg_1", accepted));
    assert!(!relay.deliver(&worker, "conn_a", "msg_1", other_id));
    assert!(!relay.deliver(&worker, "conn_a", "msg_1", other_operation));
    let answer = waiter.wait().await;
    assert_eq!(
        (answer.outcome, answer.reason),
        (ControlOutcome::Uncertain, Some(ControlReason::ReplyTimeout))
    );
    assert_eq!(relay.pending_for(&worker), 0);
}

#[tokio::test]
async fn one_request_per_task_and_a_bounded_number_per_worker() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER);
    let first = request("task_1", "req_1", ControlOperation::Pause);
    let _held = relay.begin(&worker, "conn_a", &first, "msg_1").unwrap();
    let same = relay
        .begin(&worker, "conn_a", &first, "msg_2")
        .err()
        .unwrap();
    assert_eq!(
        (same.outcome, same.reason),
        (
            ControlOutcome::Uncertain,
            Some(ControlReason::RequestInFlight)
        )
    );
    let other = request("task_1", "req_9", ControlOperation::Resume);
    let busy = relay
        .begin(&worker, "conn_a", &other, "msg_3")
        .err()
        .unwrap();
    assert_eq!(
        (busy.outcome, busy.reason),
        (ControlOutcome::Rejected, Some(ControlReason::ControlBusy))
    );
    let mut held = Vec::new();
    for index in 1..MAX_PENDING_CONTROLS_PER_WORKER {
        let task = format!("task_extra_{index}");
        let payload = request(&task, "req_x", ControlOperation::Status);
        held.push(
            relay
                .begin(&worker, "conn_a", &payload, &format!("msg_x{index}"))
                .unwrap(),
        );
    }
    let over = request("task_over", "req_x", ControlOperation::Status);
    let full = relay
        .begin(&worker, "conn_a", &over, "msg_over")
        .err()
        .unwrap();
    assert_eq!(full.reason, Some(ControlReason::ControlBusy));
    drop(held);
    assert_eq!(
        relay.pending_for(&worker),
        1,
        "dropped waiters remove their entries"
    );
}

#[tokio::test]
async fn a_status_read_never_makes_a_mutating_request_busy() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER);
    let status = request("task_1", "req_s", ControlOperation::Status);
    let (status_guard, status_waiter) = relay.begin(&worker, "conn_a", &status, "msg_s").unwrap();
    let pause = request("task_1", "req_p", ControlOperation::Pause);
    let (pause_guard, pause_waiter) = relay
        .begin(&worker, "conn_a", &pause, "msg_p")
        .expect("a polled status read leaves room for the Pause");
    assert!(status_guard.claim_write() && pause_guard.claim_write());
    // A second status read of the same Task still waits its turn.
    let again = request("task_1", "req_s2", ControlOperation::Status);
    let busy = relay
        .begin(&worker, "conn_a", &again, "msg_s2")
        .err()
        .unwrap();
    assert_eq!(busy.reason, Some(ControlReason::ControlBusy));
    // Each reply reaches its own waiter.
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_p",
        reply(&pause, ControlOutcome::Accepted)
    ));
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_s",
        reply(&status, ControlOutcome::Accepted)
    ));
    assert_eq!(pause_waiter.wait().await.outcome, ControlOutcome::Accepted);
    assert_eq!(status_waiter.wait().await.outcome, ControlOutcome::Accepted);
    assert_eq!(relay.pending_for(&worker), 0);
}

#[tokio::test]
async fn a_frame_whose_entry_timed_out_is_never_written() {
    let relay = relay(20);
    let worker = WorkerId::new(WORKER);
    let pause = request("task_1", "req_1", ControlOperation::Pause);
    let (guard, waiter) = relay.begin(&worker, "conn_a", &pause, "msg_1").unwrap();
    assert_eq!(
        waiter.wait().await.reason,
        Some(ControlReason::ReplyTimeout)
    );
    assert!(
        !guard.claim_write(),
        "the stale frame is discarded at the socket"
    );
}

#[tokio::test]
async fn a_frame_from_an_abandoned_request_is_never_written() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER);
    let pause = request("task_1", "req_1", ControlOperation::Pause);
    let (guard, waiter) = relay.begin(&worker, "conn_a", &pause, "msg_1").unwrap();
    drop(waiter);
    assert!(!guard.claim_write());
}

#[tokio::test]
async fn an_ended_connection_splits_unwritten_from_written_requests() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER);
    let unwritten = request("task_1", "req_1", ControlOperation::Pause);
    let written = request("task_2", "req_2", ControlOperation::Pause);
    let elsewhere = request("task_3", "req_3", ControlOperation::Pause);
    let (_g1, w1) = relay.begin(&worker, "conn_a", &unwritten, "msg_1").unwrap();
    let (g2, w2) = relay.begin(&worker, "conn_a", &written, "msg_2").unwrap();
    let (_g3, _w3) = relay.begin(&worker, "conn_b", &elsewhere, "msg_3").unwrap();
    assert!(g2.claim_write());
    relay.connection_ended(&worker, "conn_a");
    let first = w1.wait().await;
    assert_eq!(
        (first.outcome, first.reason),
        (
            ControlOutcome::Unavailable,
            Some(ControlReason::WorkerOffline)
        )
    );
    let second = w2.wait().await;
    assert_eq!(
        (second.outcome, second.reason),
        (
            ControlOutcome::Uncertain,
            Some(ControlReason::ConnectionChanged)
        )
    );
    assert_eq!(
        relay.pending_for(&worker),
        1,
        "another connection's entry is untouched"
    );
}
