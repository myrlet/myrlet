//! Relay bookkeeping without a socket: per-Task serialization, bounded waiters, reply
//! matching, stale discard, connection-ended semantics, and the Interrupt barrier.

use super::*;
use tokio::sync::mpsc;

const WORKER: &str = "0000000000000000";

fn relay(timeout_ms: u64) -> Arc<ControlRelay> {
    Arc::new(ControlRelay::new(Duration::from_millis(timeout_ms)))
}

fn test_task_id(label: &str) -> TaskId {
    let mut value: u64 = 14_695_981_039_346_656_037;
    for byte in label.bytes() {
        value ^= u64::from(byte);
        value = value.wrapping_mul(1_099_511_628_211);
    }
    let alphabet = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut raw = String::with_capacity(16);
    for _ in 0..16 {
        raw.push(char::from(alphabet[(value & 0x1f) as usize]));
        value >>= 5;
    }
    TaskId::new(raw).unwrap()
}

fn request(task: &str, request_id: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: test_task_id(task),
        request_id: request_id.to_owned(),
        operation: ControlOperation::Append,
        message: Some("more".into()),
        after_round: None,
    }
}

fn interrupt(task: &str, request_id: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: test_task_id(task),
        request_id: request_id.to_owned(),
        operation: ControlOperation::Interrupt,
        message: None,
        after_round: None,
    }
}

fn reply(request: &TaskControlPayload, outcome: ControlOutcome) -> TaskControlReply {
    TaskControlReply::answering(
        request,
        ControlAnswer {
            outcome,
            reason: None,
            round_number: None,
            starts_round: false,
        },
    )
}

fn submit(
    relay: &Arc<ControlRelay>,
    worker: &WorkerId,
    conn: &str,
    tx: &mpsc::Sender<Outbound>,
    payload: &TaskControlPayload,
    message_id: &str,
) -> Result<ControlWaiter, ControlAnswer> {
    relay.submit(
        worker,
        conn,
        tx.clone(),
        payload,
        message_id,
        format!("frame_{message_id}"),
    )
}

/// Take the next queued frame and mark it written.
fn next_written(rx: &mut mpsc::Receiver<Outbound>) -> String {
    let outbound = rx.try_recv().expect("a frame was queued");
    assert!(outbound.writable(), "the active frame is written");
    outbound.frame
}

#[tokio::test]
async fn a_matching_reply_on_the_same_connection_answers_the_waiter() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let append = request("task_1", "req_1");
    let waiter = submit(&relay, &worker, "conn_a", &tx, &append, "msg_1").unwrap();
    next_written(&mut rx);
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_1",
        reply(&append, ControlOutcome::Accepted)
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
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let append = request("task_1", "req_1");
    let waiter = submit(&relay, &worker, "conn_a", &tx, &append, "msg_1").unwrap();
    next_written(&mut rx);
    let mut other_id = reply(&append, ControlOutcome::Accepted);
    other_id.request_id = "req_2".into();
    let accepted = reply(&append, ControlOutcome::Accepted);
    assert!(!relay.deliver(&worker, "conn_a", "msg_other", accepted.clone()));
    assert!(!relay.deliver(&worker, "conn_b", "msg_1", accepted));
    assert!(!relay.deliver(&worker, "conn_a", "msg_1", other_id));
    let answer = waiter.wait().await;
    assert_eq!(
        (answer.outcome, answer.reason),
        (ControlOutcome::Uncertain, Some(ControlReason::ReplyTimeout))
    );
    assert_eq!(relay.pending_for(&worker), 0);
}

#[tokio::test]
async fn concurrent_appends_wait_and_relay_individually_in_order() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let first = request("task_1", "req_1");
    let second = request("task_1", "req_2");
    let third = request("task_1", "req_3");
    let w1 = submit(&relay, &worker, "conn_a", &tx, &first, "msg_1").unwrap();
    let w2 = submit(&relay, &worker, "conn_a", &tx, &second, "msg_2").unwrap();
    let w3 = submit(&relay, &worker, "conn_a", &tx, &third, "msg_3").unwrap();
    assert_eq!(relay.pending_for(&worker), 3);
    // Only the first frame is queued; later requests wait without a frame.
    assert_eq!(next_written(&mut rx), "frame_msg_1");
    assert!(rx.try_recv().is_err());
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_1",
        reply(&first, ControlOutcome::Accepted)
    ));
    assert_eq!(w1.wait().await.outcome, ControlOutcome::Accepted);
    // The second is promoted only after the first settles.
    assert_eq!(next_written(&mut rx), "frame_msg_2");
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_2",
        reply(&second, ControlOutcome::Accepted)
    ));
    assert_eq!(w2.wait().await.outcome, ControlOutcome::Accepted);
    assert_eq!(next_written(&mut rx), "frame_msg_3");
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_3",
        reply(&third, ControlOutcome::Accepted)
    ));
    assert_eq!(w3.wait().await.outcome, ControlOutcome::Accepted);
    assert_eq!(relay.pending_for(&worker), 0);
}

#[tokio::test]
async fn a_duplicate_request_id_in_flight_is_uncertain_and_waiters_are_bounded() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(16);
    let first = request("task_1", "req_1");
    let _w1 = submit(&relay, &worker, "conn_a", &tx, &first, "msg_1").unwrap();
    next_written(&mut rx);
    let same = submit(&relay, &worker, "conn_a", &tx, &first, "msg_dup").unwrap_err();
    assert_eq!(
        (same.outcome, same.reason),
        (
            ControlOutcome::Uncertain,
            Some(ControlReason::RequestInFlight)
        )
    );
    let mut waiters = Vec::new();
    for index in 0..MAX_TASK_CONTROL_WAITERS {
        let payload = request("task_1", &format!("req_w{index}"));
        waiters.push(
            submit(
                &relay,
                &worker,
                "conn_a",
                &tx,
                &payload,
                &format!("msg_w{index}"),
            )
            .unwrap(),
        );
    }
    let over = request("task_1", "req_over");
    let busy = submit(&relay, &worker, "conn_a", &tx, &over, "msg_over").unwrap_err();
    assert_eq!(
        (busy.outcome, busy.reason),
        (ControlOutcome::Rejected, Some(ControlReason::ControlBusy))
    );
    // The per-Worker aggregate bound still counts active and waiting entries.
    let mut other_waiters = Vec::new();
    let occupied = 1 + MAX_TASK_CONTROL_WAITERS;
    for index in occupied..MAX_PENDING_CONTROLS_PER_WORKER {
        let payload = request(&format!("task_extra_{index}"), "req_x");
        other_waiters.push(
            submit(
                &relay,
                &worker,
                "conn_a",
                &tx,
                &payload,
                &format!("msg_x{index}"),
            )
            .unwrap(),
        );
    }
    let over_worker = request("task_too_many", "req_y");
    let full = submit(&relay, &worker, "conn_a", &tx, &over_worker, "msg_y").unwrap_err();
    assert_eq!(full.reason, Some(ControlReason::ControlBusy));
    drop(waiters);
    drop(other_waiters);
    assert_eq!(
        relay.pending_for(&worker),
        1,
        "dropped waiters remove their entries"
    );
}

#[tokio::test]
async fn a_timed_out_active_frame_is_never_written_and_promotes_the_next() {
    let relay = relay(20);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let first = request("task_1", "req_1");
    let second = request("task_1", "req_2");
    let w1 = submit(&relay, &worker, "conn_a", &tx, &first, "msg_1").unwrap();
    let w2 = submit(&relay, &worker, "conn_a", &tx, &second, "msg_2").unwrap();
    let outbound = rx.try_recv().unwrap();
    let answer = w1.wait().await;
    assert_eq!(
        (answer.outcome, answer.reason),
        (
            ControlOutcome::Unavailable,
            Some(ControlReason::WorkerOffline)
        ),
        "a timeout before the frame was written proves non-delivery"
    );
    assert!(
        !outbound.writable(),
        "the stale frame is discarded at the socket"
    );
    let outbound = rx.try_recv().expect("the waiter is promoted");
    assert!(outbound.writable());
    assert_eq!(outbound.frame, "frame_msg_2");
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_2",
        reply(&second, ControlOutcome::Accepted)
    ));
    assert_eq!(w2.wait().await.outcome, ControlOutcome::Accepted);
}

#[tokio::test]
async fn an_abandoned_written_active_request_does_not_promote_a_waiter() {
    // Dropping an active request whose frame was written leaves the Worker holding it;
    // a queued waiter must be rejected without a frame instead of creating a second
    // outstanding request for the same Task.
    let drop_relay = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let first = request("task_1", "req_1");
    let second = request("task_1", "req_2");
    let w1 = submit(&drop_relay, &worker, "conn_a", &tx, &first, "msg_1").unwrap();
    let w2 = submit(&drop_relay, &worker, "conn_a", &tx, &second, "msg_2").unwrap();
    next_written(&mut rx);
    drop(w1);
    let rejected = w2.wait().await;
    assert_eq!(
        (rejected.outcome, rejected.reason),
        (ControlOutcome::Rejected, Some(ControlReason::ControlBusy))
    );
    assert!(
        rx.try_recv().is_err(),
        "the waiter must not receive a second outstanding frame"
    );
    assert_eq!(drop_relay.pending_for(&worker), 0);

    // The same holds when the active waiter times out after its frame was written.
    let timed_relay = relay(30);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let third = request("task_3", "req_3");
    let fourth = request("task_3", "req_4");
    let w3 = submit(&timed_relay, &worker, "conn_a", &tx, &third, "msg_3").unwrap();
    let w4 = submit(&timed_relay, &worker, "conn_a", &tx, &fourth, "msg_4").unwrap();
    next_written(&mut rx);
    let answer = w3.wait().await;
    assert_eq!(
        (answer.outcome, answer.reason),
        (ControlOutcome::Uncertain, Some(ControlReason::ReplyTimeout)),
        "a timeout after the frame was written stays uncertain"
    );
    let rejected = w4.wait().await;
    assert_eq!(
        (rejected.outcome, rejected.reason),
        (ControlOutcome::Rejected, Some(ControlReason::ControlBusy))
    );
    assert!(
        rx.try_recv().is_err(),
        "a timed-out written request must not promote the next waiter"
    );
    assert_eq!(timed_relay.pending_for(&worker), 0);
}

#[tokio::test]
async fn abandoning_a_written_active_request_fails_a_queued_interrupts_barrier() {
    for drop_active in [true, false] {
        let timeout = if drop_active { 5_000 } else { 30 };
        let relay = relay(timeout);
        let worker = WorkerId::new(WORKER).unwrap();
        let (tx, mut rx) = mpsc::channel(8);
        let active = request("task_1", "req_active");
        let paused = interrupt("task_1", "req_pause");
        let barrier_append = request("task_1", "req_after_pause");
        let active_waiter = submit(&relay, &worker, "conn_a", &tx, &active, "msg_active").unwrap();
        next_written(&mut rx);
        let pause_waiter = submit(&relay, &worker, "conn_a", &tx, &paused, "msg_pause").unwrap();
        let append_waiter = submit(
            &relay,
            &worker,
            "conn_a",
            &tx,
            &barrier_append,
            "msg_append",
        )
        .unwrap();
        if drop_active {
            drop(active_waiter);
        } else {
            assert_eq!(
                active_waiter.wait().await.reason,
                Some(ControlReason::ReplyTimeout)
            );
        }
        let pause = pause_waiter.wait().await;
        assert_eq!(
            (pause.outcome, pause.reason),
            (ControlOutcome::Rejected, Some(ControlReason::ControlBusy))
        );
        let blocked = append_waiter.wait().await;
        assert_eq!(
            (blocked.outcome, blocked.reason),
            (
                ControlOutcome::Rejected,
                Some(ControlReason::InterruptFailed)
            ),
            "an Append behind the unconfirmed queued Interrupt must fail its barrier"
        );
        assert!(
            rx.try_recv().is_err(),
            "neither the queued Interrupt nor its barrier Append may get a frame"
        );
        assert_eq!(relay.pending_for(&worker), 0);
    }
}

#[tokio::test]
async fn a_cancelled_waiter_is_removed_and_never_delivered_later() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let first = request("task_1", "req_1");
    let second = request("task_1", "req_2");
    let w1 = submit(&relay, &worker, "conn_a", &tx, &first, "msg_1").unwrap();
    let w2 = submit(&relay, &worker, "conn_a", &tx, &second, "msg_2").unwrap();
    next_written(&mut rx);
    drop(w2);
    assert_eq!(relay.pending_for(&worker), 1);
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_1",
        reply(&first, ControlOutcome::Accepted)
    ));
    assert_eq!(w1.wait().await.outcome, ControlOutcome::Accepted);
    assert!(
        rx.try_recv().is_err(),
        "a cancelled waiter never gets a frame"
    );
    assert_eq!(relay.pending_for(&worker), 0);
}

#[tokio::test]
async fn an_ended_connection_splits_unwritten_from_written_requests() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx_a, mut rx_a) = mpsc::channel(8);
    let (tx_b, mut rx_b) = mpsc::channel(8);
    let unwritten = request("task_1", "req_1");
    let written = request("task_2", "req_2");
    let waiting = request("task_1", "req_4");
    let elsewhere = request("task_3", "req_3");
    let w1 = submit(&relay, &worker, "conn_a", &tx_a, &unwritten, "msg_1").unwrap();
    let w2 = submit(&relay, &worker, "conn_a", &tx_a, &written, "msg_2").unwrap();
    let w3 = submit(&relay, &worker, "conn_a", &tx_a, &elsewhere, "msg_3").unwrap();
    let w4 = submit(&relay, &worker, "conn_a", &tx_a, &waiting, "msg_4").unwrap();
    // task_2's frame is written; task_1's and task_3's are not; task_4 waits behind task_1.
    let out1 = rx_a.try_recv().unwrap();
    assert_eq!(out1.frame, "frame_msg_1");
    let out2 = rx_a.try_recv().unwrap();
    assert!(out2.writable());
    let out3 = rx_a.try_recv().unwrap();
    assert_eq!(out3.frame, "frame_msg_3");
    // Task 4 waits behind task 1, so it has no frame queued yet.
    assert!(rx_a.try_recv().is_err());
    // A second worker connection stays untouched.
    let w_other = submit(
        &relay,
        &worker,
        "conn_b",
        &tx_b,
        &request("task_9", "req_9"),
        "msg_9",
    )
    .unwrap();
    assert!(rx_b.try_recv().is_ok());
    relay.connection_ended(&worker, "conn_a");
    assert!(
        !out1.writable(),
        "an unwritten frame is discarded on connection loss"
    );
    assert!(
        !out3.writable(),
        "an unwritten frame is discarded on connection loss"
    );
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
    let waiting_answer = w4.wait().await;
    assert_eq!(
        (waiting_answer.outcome, waiting_answer.reason),
        (
            ControlOutcome::Unavailable,
            Some(ControlReason::WorkerOffline)
        )
    );
    assert_eq!(
        relay.pending_for(&worker),
        1,
        "only the conn_b request remains until settled"
    );
    assert!(relay.deliver(
        &worker,
        "conn_b",
        "msg_9",
        reply(&request("task_9", "req_9"), ControlOutcome::Accepted)
    ));
    let _ = w_other;
    drop(w3);
}

#[tokio::test]
async fn an_interrupt_preempts_unwritten_queued_appends_and_bars_later_ones() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let first = request("task_1", "req_1");
    let queued = request("task_1", "req_2");
    let paused = interrupt("task_1", "req_pause");
    let later = request("task_1", "req_3");
    let w1 = submit(&relay, &worker, "conn_a", &tx, &first, "msg_1").unwrap();
    let w2 = submit(&relay, &worker, "conn_a", &tx, &queued, "msg_2").unwrap();
    next_written(&mut rx);
    // The first frame is written; the second waits without a frame.
    let wp = submit(&relay, &worker, "conn_a", &tx, &paused, "msg_p").unwrap();
    // The unwritten queued Append is preempted immediately.
    let preempted = w2.wait().await;
    assert_eq!(
        (preempted.outcome, preempted.reason),
        (
            ControlOutcome::Rejected,
            Some(ControlReason::SupersededByInterrupt)
        )
    );
    // An Append arriving behind the barrier waits until the interrupt settles.
    let wl = submit(&relay, &worker, "conn_a", &tx, &later, "msg_3").unwrap();
    assert!(
        rx.try_recv().is_err(),
        "the barrier holds the interrupt behind the active frame"
    );
    // Already-written Append keeps its original Accepted semantics.
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_1",
        reply(&first, ControlOutcome::Accepted)
    ));
    assert_eq!(w1.wait().await.outcome, ControlOutcome::Accepted);
    // Now the Interrupt is relayed.
    assert_eq!(next_written(&mut rx), "frame_msg_p");
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_p",
        reply(&paused, ControlOutcome::Accepted)
    ));
    assert_eq!(wp.wait().await.outcome, ControlOutcome::Accepted);
    // Only after confirmation is the later Append relayed.
    assert_eq!(next_written(&mut rx), "frame_msg_3");
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_3",
        reply(&later, ControlOutcome::Accepted)
    ));
    assert_eq!(wl.wait().await.outcome, ControlOutcome::Accepted);
}

#[tokio::test]
async fn an_unconfirmed_interrupt_fails_queued_appends_without_delivery() {
    for outcome in [
        ControlOutcome::Unsupported,
        ControlOutcome::Rejected,
        ControlOutcome::Uncertain,
    ] {
        let relay = relay(5_000);
        let worker = WorkerId::new(WORKER).unwrap();
        let (tx, mut rx) = mpsc::channel(8);
        let active = request("task_1", "req_1");
        let paused = interrupt("task_1", "req_pause");
        let later = request("task_1", "req_3");
        let w1 = submit(&relay, &worker, "conn_a", &tx, &active, "msg_1").unwrap();
        next_written(&mut rx);
        let wp = submit(&relay, &worker, "conn_a", &tx, &paused, "msg_p").unwrap();
        let wl = submit(&relay, &worker, "conn_a", &tx, &later, "msg_3").unwrap();
        assert!(relay.deliver(
            &worker,
            "conn_a",
            "msg_1",
            reply(&active, ControlOutcome::Accepted)
        ));
        assert_eq!(w1.wait().await.outcome, ControlOutcome::Accepted);
        assert_eq!(next_written(&mut rx), "frame_msg_p");
        assert!(relay.deliver(&worker, "conn_a", "msg_p", reply(&paused, outcome)));
        let answer = wp.wait().await;
        assert_eq!(answer.outcome, outcome);
        let dropped = wl.wait().await;
        assert_eq!(
            (dropped.outcome, dropped.reason),
            (
                ControlOutcome::Rejected,
                Some(ControlReason::InterruptFailed)
            )
        );
        assert!(
            rx.try_recv().is_err(),
            "a dropped Append never gets a frame"
        );
    }
}

#[tokio::test]
async fn an_interrupt_preempts_an_active_unwritten_append_frame() {
    let relay = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let append = request("task_1", "req_1");
    let paused = interrupt("task_1", "req_pause");
    let w1 = submit(&relay, &worker, "conn_a", &tx, &append, "msg_1").unwrap();
    let outbound = rx.try_recv().expect("the append frame is queued");
    // Not yet written to the socket when the Interrupt arrives.
    let wp = submit(&relay, &worker, "conn_a", &tx, &paused, "msg_p").unwrap();
    let answer = w1.wait().await;
    assert_eq!(
        (answer.outcome, answer.reason),
        (
            ControlOutcome::Rejected,
            Some(ControlReason::SupersededByInterrupt)
        )
    );
    assert!(!outbound.writable(), "the preempted frame is discarded");
    let frame = rx.try_recv().unwrap();
    assert!(frame.writable());
    assert_eq!(frame.frame, "frame_msg_p");
    assert!(relay.deliver(
        &worker,
        "conn_a",
        "msg_p",
        reply(&paused, ControlOutcome::Accepted)
    ));
    assert_eq!(wp.wait().await.outcome, ControlOutcome::Accepted);
}

#[tokio::test]
async fn an_unwritten_interrupt_timeout_is_unavailable_and_fails_its_barrier() {
    let relay = relay(20);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let paused = interrupt("task_1", "req_pause");
    let later = request("task_1", "req_after");
    let wp = submit(&relay, &worker, "conn_a", &tx, &paused, "msg_p").unwrap();
    let outbound = rx.try_recv().expect("the interrupt frame is queued");
    // Never marked written before the timeout.
    let wl = submit(&relay, &worker, "conn_a", &tx, &later, "msg_after").unwrap();
    let timed_out = wp.wait().await;
    assert_eq!(
        (timed_out.outcome, timed_out.reason),
        (
            ControlOutcome::Unavailable,
            Some(ControlReason::WorkerOffline)
        ),
        "an unwritten interrupt that timed out was never delivered"
    );
    assert!(
        !outbound.writable(),
        "the preempted stale frame is discarded"
    );
    let failed = wl.wait().await;
    assert_eq!(
        (failed.outcome, failed.reason),
        (
            ControlOutcome::Rejected,
            Some(ControlReason::InterruptFailed)
        ),
        "the unconfirmed interrupt still fails its barrier"
    );
    assert!(rx.try_recv().is_err(), "a barrier Append is never queued");
    assert_eq!(relay.pending_for(&worker), 0);
}

#[tokio::test]
async fn an_abandoned_or_timed_out_interrupt_fails_barrier_appends() {
    // Timeout of the active Interrupt's reply: Appends waiting behind it must fail
    // interruptFailed and never receive a frame.
    let r = relay(30);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let paused = interrupt("task_1", "req_pause");
    let later = request("task_1", "req_after");
    let wp = submit(&r, &worker, "conn_a", &tx, &paused, "msg_p").unwrap();
    next_written(&mut rx);
    let wl = submit(&r, &worker, "conn_a", &tx, &later, "msg_after").unwrap();
    let timed_out = wp.wait().await;
    assert_eq!(timed_out.outcome, ControlOutcome::Uncertain);
    assert_eq!(timed_out.reason, Some(ControlReason::ReplyTimeout));
    let failed = wl.wait().await;
    assert_eq!(
        (failed.outcome, failed.reason),
        (
            ControlOutcome::Rejected,
            Some(ControlReason::InterruptFailed)
        )
    );
    assert!(rx.try_recv().is_err(), "a barrier Append is never queued");

    // A cancelled (dropped) waiting Interrupt fails its barrier Appends even while the
    // request ahead of it is still active.
    let r = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let active = request("task_1", "req_active");
    let paused = interrupt("task_1", "req_pause");
    let later = request("task_1", "req_after");
    let w1 = submit(&r, &worker, "conn_a", &tx, &active, "msg_1").unwrap();
    next_written(&mut rx);
    let wp = submit(&r, &worker, "conn_a", &tx, &paused, "msg_p").unwrap();
    let wl = submit(&r, &worker, "conn_a", &tx, &later, "msg_after").unwrap();
    drop(wp);
    let failed = wl.wait().await;
    assert_eq!(
        (failed.outcome, failed.reason),
        (
            ControlOutcome::Rejected,
            Some(ControlReason::InterruptFailed)
        )
    );
    assert!(r.deliver(
        &worker,
        "conn_a",
        "msg_1",
        reply(&active, ControlOutcome::Accepted)
    ));
    assert_eq!(w1.wait().await.outcome, ControlOutcome::Accepted);
    assert!(rx.try_recv().is_err());
    assert_eq!(r.pending_for(&worker), 0);
}

#[tokio::test]
async fn a_connection_end_or_cancelled_active_interrupt_fails_barrier_appends() {
    // Connection loss while an Interrupt is active or waiting fails its barrier Appends.
    let r = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let active = request("task_1", "req_active");
    let paused = interrupt("task_1", "req_pause");
    let later = request("task_1", "req_after");
    let w1 = submit(&r, &worker, "conn_a", &tx, &active, "msg_1").unwrap();
    next_written(&mut rx);
    let wp = submit(&r, &worker, "conn_a", &tx, &paused, "msg_p").unwrap();
    let wl = submit(&r, &worker, "conn_a", &tx, &later, "msg_after").unwrap();
    r.connection_ended(&worker, "conn_a");
    let first = w1.wait().await;
    assert_eq!(
        (first.outcome, first.reason),
        (
            ControlOutcome::Uncertain,
            Some(ControlReason::ConnectionChanged)
        )
    );
    let second = wp.wait().await;
    assert_eq!(
        (second.outcome, second.reason),
        (
            ControlOutcome::Unavailable,
            Some(ControlReason::WorkerOffline)
        )
    );
    let failed = wl.wait().await;
    // Entries on the ended connection settle unavailable without ever being queued.
    assert_eq!(
        (failed.outcome, failed.reason),
        (
            ControlOutcome::Unavailable,
            Some(ControlReason::WorkerOffline)
        )
    );
    assert!(rx.try_recv().is_err());

    // Dropping a written active Interrupt (HTTP client cancelled) also fails its barrier.
    let r = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    let paused = interrupt("task_2", "req_pause");
    let later = request("task_2", "req_after");
    let wp = submit(&r, &worker, "conn_a", &tx, &paused, "msg_p").unwrap();
    next_written(&mut rx);
    let wl = submit(&r, &worker, "conn_a", &tx, &later, "msg_after").unwrap();
    drop(wp);
    let failed = wl.wait().await;
    assert_eq!(
        (failed.outcome, failed.reason),
        (
            ControlOutcome::Rejected,
            Some(ControlReason::InterruptFailed)
        )
    );
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn a_refused_interrupt_never_preempts_existing_appends() {
    let r = relay(5_000);
    let worker = WorkerId::new(WORKER).unwrap();
    let (tx, mut rx) = mpsc::channel(16);
    let active = interrupt("task_1", "req_active_pause");
    let _wa = submit(&r, &worker, "conn_a", &tx, &active, "msg_a").unwrap();
    next_written(&mut rx);
    let mut waiters = Vec::new();
    for index in 0..MAX_TASK_CONTROL_WAITERS {
        let _ = &waiters;
        // Close waiters occupy the waiting queue without being preempted by an Interrupt.
        let payload = TaskControlPayload {
            task_id: test_task_id("task_1"),
            request_id: format!("req_close_{index}"),
            operation: ControlOperation::Close,
            message: None,
            after_round: None,
        };
        waiters.push(
            submit(
                &r,
                &worker,
                "conn_a",
                &tx,
                &payload,
                &format!("msg_c{index}"),
            )
            .unwrap(),
        );
    }
    let extra = interrupt("task_1", "req_extra_pause");
    let refused = submit(&r, &worker, "conn_a", &tx, &extra, "msg_x").unwrap_err();
    assert_eq!(
        (refused.outcome, refused.reason),
        (ControlOutcome::Rejected, Some(ControlReason::ControlBusy))
    );
    drop(waiters);
}
