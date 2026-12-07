use myrlet_protocol::{
    AppendDelivery, ControlAnswer, ControlOperation, ControlOutcome, ControlReason,
    ExecutionCondition, TaskControlPayload, TaskId, INTERACTIVE_WAIT_LIMIT_MS,
};

use super::*;
use crate::adapter::harness::HarnessKind;

const NOW: i64 = 1_000_000;

fn request(id: &str, operation: ControlOperation, message: Option<&str>) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("task_1"),
        request_id: id.to_owned(),
        operation,
        message: message.map(str::to_owned),
        delivery: None,
    }
}

fn append(id: &str, message: &str, delivery: AppendDelivery) -> TaskControlPayload {
    TaskControlPayload {
        delivery: Some(delivery),
        ..request(id, ControlOperation::Append, Some(message))
    }
}

/// Evaluate `$actions` (which borrows the machine) and then deliver them.
macro_rules! drive {
    ($machine:ident, $actions:expr $(,)?) => {{
        let actions = $actions;
        deliver(&mut $machine, actions)
    }};
}

/// Simulate every native write succeeding; returns all actions, writes included.
fn deliver(machine: &mut Machine, actions: Vec<Action>) -> Vec<Action> {
    let mut all = Vec::new();
    let mut queue: VecDeque<Action> = actions.into();
    while let Some(action) = queue.pop_front() {
        if let Action::Native { op, .. } = &action {
            queue.extend(machine.written(*op, Written::Ok, NOW));
        }
        all.push(action);
    }
    all
}

fn commands(actions: &[Action]) -> Vec<(Op, Command)> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Native { op, command } => Some((*op, command.clone())),
            _ => None,
        })
        .collect()
}

fn reply(actions: &[Action], call: Call) -> ControlAnswer {
    actions
        .iter()
        .find_map(|action| match action {
            Action::Reply {
                call: answered,
                answer,
            } if *answered == call => Some(answer.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no reply for call {call}: {actions:?}"))
}

fn no_reply(actions: &[Action]) -> bool {
    !actions
        .iter()
        .any(|action| matches!(action, Action::Reply { .. }))
}

fn closes(actions: &[Action]) -> bool {
    actions.contains(&Action::CloseStdin)
}

fn ok(op: Op) -> Native {
    Native::Response {
        op,
        result: Ok(NativeReply::default()),
    }
}

/// A started machine whose startup prompt was written (and acknowledged where native).
fn started(kind: HarnessKind) -> Machine {
    let mut machine = Machine::new(kind.profile());
    let actions = drive!(machine, machine_start(&mut machine));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Prompt("startup".into()));
    if kind.profile().acks_prompt {
        assert!(machine.native(ok(op), NOW).is_empty());
    }
    if kind == HarnessKind::Codex {
        machine.native(Native::TurnStarted, NOW);
    }
    machine
}

fn machine_start(machine: &mut Machine) -> Vec<Action> {
    machine.start("startup".into())
}

/// Pause a Pi machine and confirm it; returns the deadline.
fn paused_pi(cleared: Vec<String>) -> Machine {
    let mut machine = started(HarnessKind::Pi);
    let actions = drive!(
        machine,
        machine.control(1, &request("p", ControlOperation::Pause, None), NOW),
    );
    let (clear, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::ClearQueue);
    let actions = drive!(
        machine,
        machine.native(
            Native::Response {
                op: clear,
                result: Ok(NativeReply {
                    handled: false,
                    cleared,
                }),
            },
            NOW,
        ),
    );
    assert_eq!(
        commands(&actions)[0].1,
        Command::Interrupt,
        "abort follows clear_queue"
    );
    let actions = machine.native(Native::Settled, NOW + 10);
    let answer = reply(&actions, 1);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert_eq!(answer.reason, None);
    let state = answer.state.unwrap();
    assert_eq!(state.condition, ExecutionCondition::Paused);
    assert_eq!(
        state.wait_deadline_ms,
        Some(NOW + INTERACTIVE_WAIT_LIMIT_MS),
        "wait starts at send"
    );
    assert!(
        !closes(&actions),
        "a confirmed Pause never continues or closes"
    );
    machine
}

#[test]
fn settlement_without_pending_work_closes_then_terminates_after_grace() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = started(kind);
        assert_eq!(machine.state().condition, ExecutionCondition::Running);
        assert!(machine.state().turn_active);
        let actions = machine.native(Native::Settled, NOW);
        assert!(closes(&actions), "{kind:?}");
        assert!(actions.contains(&Action::Arm {
            timer: Timer::CloseGrace,
            after: CLOSE_GRACE
        }));
        assert_eq!(machine.state().condition, ExecutionCondition::Closing);
        assert_eq!(
            machine.timer(Timer::CloseGrace, NOW),
            vec![Action::Terminate]
        );
        let pause = machine.control(9, &request("late", ControlOperation::Pause, None), NOW);
        assert_eq!(reply(&pause, 9).reason, Some(ControlReason::Closing));
        let late = machine.control(10, &append("late2", "x", AppendDelivery::FollowUp), NOW);
        assert_eq!(reply(&late, 10).outcome, ControlOutcome::Rejected);
    }
}

#[test]
fn pi_pause_withdraws_the_queue_then_resume_runs_held_messages_in_order() {
    let mut machine = paused_pi(vec!["queued steer".into(), "queued follow".into()]);
    assert_eq!(machine.state().held_messages, 2);
    let held = machine.control(
        2,
        &append("a", "while paused", AppendDelivery::FollowUp),
        NOW,
    );
    let answer = reply(&held, 2);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert_eq!(answer.delivery, Some(AppendDelivery::FollowUp));
    assert_eq!(answer.reason, Some(ControlReason::HeldByWorker));
    assert!(
        commands(&held).is_empty(),
        "nothing reaches the Harness while paused"
    );
    let steer = machine.control(3, &append("s", "steer", AppendDelivery::Steer), NOW);
    assert_eq!(reply(&steer, 3).reason, Some(ControlReason::NoActiveTurn));
    let again = machine.control(4, &request("p2", ControlOperation::Pause, None), NOW);
    assert_eq!(reply(&again, 4).reason, Some(ControlReason::AlreadyPaused));

    let actions = drive!(
        machine,
        machine.control(
            6,
            &request("r", ControlOperation::Resume, Some("resume msg")),
            NOW,
        ),
    );
    let (resume_op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Prompt("queued steer".into()));
    assert!(
        no_reply(&actions),
        "Resume waits for the native prompt response"
    );
    let accepted = machine.native(ok(resume_op), NOW);
    let answer = reply(&accepted, 6);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    let state = answer.state.unwrap();
    assert_eq!(state.condition, ExecutionCondition::Running);
    assert_eq!(state.wait_deadline_ms, None);
    assert_eq!(state.held_messages, 3);

    let mut delivered = Vec::new();
    for _ in 0..3 {
        let actions = drive!(machine, machine.native(Native::Settled, NOW));
        let (op, command) = commands(&actions)[0].clone();
        delivered.push(command);
        machine.native(ok(op), NOW);
    }
    assert_eq!(
        delivered,
        vec![
            Command::Prompt("queued follow".into()),
            Command::Prompt("while paused".into()),
            Command::Prompt("resume msg".into()),
        ]
    );
    assert!(closes(&machine.native(Native::Settled, NOW)));
}

#[test]
fn resume_without_input_sends_the_fixed_continuation_text() {
    let mut machine = paused_pi(Vec::new());
    let actions = drive!(
        machine,
        machine.control(2, &request("r", ControlOperation::Resume, None), NOW),
    );
    assert_eq!(
        commands(&actions)[0].1,
        Command::Prompt(CONTINUE_TEXT.into())
    );
}

#[test]
fn an_unconfirmed_interrupt_is_uncertain_and_a_later_settlement_still_pauses() {
    let mut machine = started(HarnessKind::Claude);
    let actions = drive!(
        machine,
        machine.control(1, &request("p", ControlOperation::Pause, None), NOW),
    );
    assert_eq!(commands(&actions)[0].1, Command::Interrupt);
    let gen = actions
        .iter()
        .find_map(|action| match action {
            Action::Arm {
                timer: Timer::PauseConfirm(gen),
                ..
            } => Some(*gen),
            _ => None,
        })
        .unwrap();
    let timeout = machine.timer(Timer::PauseConfirm(gen), NOW + 8_000);
    let answer = reply(&timeout, 1);
    assert_eq!(answer.outcome, ControlOutcome::Uncertain);
    assert_eq!(answer.reason, Some(ControlReason::InterruptUnconfirmed));
    let state = answer.state.clone().unwrap();
    assert_eq!(state.condition, ExecutionCondition::Pausing);
    assert_eq!(
        state.wait_deadline_ms,
        Some(NOW + INTERACTIVE_WAIT_LIMIT_MS)
    );
    let settled = machine.native(Native::Settled, NOW + 9_000);
    assert!(no_reply(&settled) && !closes(&settled));
    assert_eq!(machine.state().condition, ExecutionCondition::Paused);
    let repeat = reply(
        &machine.control(2, &request("p", ControlOperation::Pause, None), NOW),
        2,
    );
    assert_eq!(
        (repeat.outcome, repeat.reason),
        (answer.outcome, answer.reason),
        "a repeated ID returns the recorded outcome"
    );
    assert_eq!(
        repeat.state,
        Some(machine.state()),
        "with the live state of now"
    );
}

#[test]
fn a_turn_that_completes_while_a_pause_is_pending_ends_paused() {
    let mut machine = started(HarnessKind::Codex);
    drive!(
        machine,
        machine.control(1, &request("p", ControlOperation::Pause, None), NOW),
    );
    let actions = machine.native(Native::Settled, NOW);
    let answer = reply(&actions, 1);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert_eq!(answer.reason, Some(ControlReason::ToolsMayContinue));
    assert!(!closes(&actions) && commands(&actions).is_empty());
}

#[test]
fn codex_interrupt_waits_for_the_native_turn_id() {
    let mut machine = Machine::new(HarnessKind::Codex.profile());
    let actions = drive!(machine, machine.start("startup".into()));
    let (op, _) = commands(&actions)[0].clone();
    let pause = drive!(
        machine,
        machine.control(1, &request("p", ControlOperation::Pause, None), NOW),
    );
    assert!(commands(&pause).is_empty(), "no turn id to interrupt yet");
    let started = drive!(machine, machine.native(ok(op), NOW));
    assert!(commands(&started).is_empty());
    let ready = drive!(machine, machine.native(Native::TurnStarted, NOW));
    assert_eq!(commands(&ready)[0].1, Command::Interrupt);
    let steer = machine.control(2, &append("s", "x", AppendDelivery::Steer), NOW);
    assert_eq!(reply(&steer, 2).reason, Some(ControlReason::PausePending));
}

#[test]
fn pi_pause_is_not_claimed_when_the_queue_withdrawal_is_unconfirmed() {
    let mut machine = started(HarnessKind::Pi);
    let actions = drive!(
        machine,
        machine.control(1, &request("p", ControlOperation::Pause, None), NOW),
    );
    let (clear, _) = commands(&actions)[0].clone();
    let timeout = machine.timer(Timer::Response(clear), NOW + 5_000);
    let answer = reply(&timeout, 1);
    assert_eq!(answer.outcome, ControlOutcome::Uncertain);
    assert_eq!(answer.reason, Some(ControlReason::NativeDeliveryUnknown));
    assert_eq!(answer.state.unwrap().condition, ExecutionCondition::Running);
    assert!(
        commands(&timeout).is_empty(),
        "never abort with the queue still in place"
    );
    // A late answer still returns the withdrawn texts to the Worker.
    let late = machine.native(
        Native::Response {
            op: clear,
            result: Ok(NativeReply {
                handled: false,
                cleared: vec!["q".into()],
            }),
        },
        NOW,
    );
    assert!(commands(&late).is_empty());
    let next = drive!(machine, machine.native(Native::Settled, NOW));
    assert_eq!(commands(&next)[0].1, Command::Prompt("q".into()));
}

#[test]
fn claude_steers_are_unsupported_and_follow_ups_are_held_until_result() {
    let mut machine = started(HarnessKind::Claude);
    let steer = machine.control(1, &append("s", "x", AppendDelivery::Steer), NOW);
    assert_eq!(reply(&steer, 1).outcome, ControlOutcome::Unsupported);
    assert_eq!(reply(&steer, 1).reason, Some(ControlReason::NotSupported));
    let follow = machine.control(
        2,
        &request("f", ControlOperation::Append, Some("later")),
        NOW,
    );
    let answer = reply(&follow, 2);
    assert_eq!(
        (answer.outcome, answer.delivery),
        (ControlOutcome::Accepted, Some(AppendDelivery::FollowUp))
    );
    assert_eq!(answer.reason, Some(ControlReason::HeldByWorker));
    assert!(commands(&follow).is_empty());
    let next = drive!(machine, machine.native(Native::Settled, NOW));
    assert_eq!(commands(&next)[0].1, Command::Prompt("later".into()));
    assert!(!closes(&next));
    assert!(closes(&machine.native(Native::Settled, NOW)));
}

#[test]
fn native_steering_is_answered_from_the_harness_response() {
    for kind in [HarnessKind::Pi, HarnessKind::Codex] {
        let mut machine = started(kind);
        let actions = drive!(
            machine,
            machine.control(1, &append("s", "turn left", AppendDelivery::Steer), NOW),
        );
        let (op, command) = commands(&actions)[0].clone();
        assert_eq!(command, Command::Steer("turn left".into()));
        let answer = reply(&machine.native(ok(op), NOW), 1);
        assert_eq!(
            (answer.outcome, answer.delivery),
            (ControlOutcome::Accepted, Some(AppendDelivery::Steer))
        );
        let actions = drive!(
            machine,
            machine.control(2, &append("s2", "again", AppendDelivery::Steer), NOW),
        );
        let (op, _) = commands(&actions)[0].clone();
        let rejected = machine.native(
            Native::Response {
                op,
                result: Err("no active turn".into()),
            },
            NOW,
        );
        assert_eq!(reply(&rejected, 2).outcome, ControlOutcome::Uncertain);
        assert_eq!(
            reply(&rejected, 2).reason,
            Some(ControlReason::NativeRejected)
        );
    }
}

#[test]
fn a_pi_follow_up_racing_settlement_is_never_lost() {
    let mut machine = started(HarnessKind::Pi);
    let actions = drive!(
        machine,
        machine.control(1, &append("f", "more", AppendDelivery::FollowUp), NOW),
    );
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::FollowUp("more".into()));
    let settled = machine.native(Native::Settled, NOW);
    assert!(!closes(&settled), "an in-flight follow-up defers closing");
    let refused = drive!(
        machine,
        machine.native(
            Native::Response {
                op,
                result: Err("idle".into()),
            },
            NOW,
        ),
    );
    assert_eq!(reply(&refused, 1).reason, Some(ControlReason::HeldByWorker));
    assert_eq!(commands(&refused)[0].1, Command::Prompt("more".into()));
}

#[test]
fn pi_messages_left_queued_after_settlement_are_recovered() {
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::QueueChanged(1), NOW);
    assert_eq!(machine.state().queued_messages, 1);
    let settled = machine.native(Native::Settled, NOW);
    assert!(settled.contains(&Action::Arm {
        timer: Timer::SettleRecheck,
        after: SETTLE_RECHECK
    }));
    assert!(!closes(&settled));
    let actions = drive!(machine, machine.timer(Timer::SettleRecheck, NOW));
    let (clear, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::ClearQueue);
    let next = drive!(
        machine,
        machine.native(
            Native::Response {
                op: clear,
                result: Ok(NativeReply {
                    handled: false,
                    cleared: vec!["late".into()],
                }),
            },
            NOW,
        ),
    );
    assert_eq!(commands(&next)[0].1, Command::Prompt("late".into()));
}

#[test]
fn request_ids_are_fingerprinted_before_any_native_write() {
    let mut machine = started(HarnessKind::Pi);
    let first = drive!(
        machine,
        machine.control(1, &append("id", "a", AppendDelivery::Steer), NOW),
    );
    assert_eq!(commands(&first).len(), 1);
    let in_flight = machine.control(2, &append("id", "a", AppendDelivery::Steer), NOW);
    assert_eq!(reply(&in_flight, 2).outcome, ControlOutcome::Uncertain);
    assert_eq!(
        reply(&in_flight, 2).reason,
        Some(ControlReason::RequestInFlight)
    );
    assert!(commands(&in_flight).is_empty());
    let reused = machine.control(3, &append("id", "b", AppendDelivery::Steer), NOW);
    assert_eq!(
        reply(&reused, 3).reason,
        Some(ControlReason::RequestIdReused)
    );
    let answered = machine.native(ok(commands(&first)[0].0), NOW);
    let repeat = machine.control(4, &append("id", "a", AppendDelivery::Steer), NOW);
    assert_eq!(reply(&repeat, 4), reply(&answered, 1));
    assert!(commands(&repeat).is_empty(), "never applied twice");
    // Status reads are not recorded.
    machine.control(5, &request("status", ControlOperation::Status, None), NOW);
    let fresh = machine.control(6, &append("status", "c", AppendDelivery::Steer), NOW);
    assert_eq!(commands(&fresh).len(), 1);
}

#[test]
fn resume_is_refused_at_the_deadline_and_a_rejected_resume_stays_paused() {
    let mut machine = paused_pi(vec!["held".into()]);
    let deadline = NOW + INTERACTIVE_WAIT_LIMIT_MS;
    let expired = machine.control(
        2,
        &request("late", ControlOperation::Resume, None),
        deadline,
    );
    assert_eq!(reply(&expired, 2).reason, Some(ControlReason::WaitExpired));
    assert!(commands(&expired).is_empty());

    let actions = drive!(
        machine,
        machine.control(3, &request("r", ControlOperation::Resume, Some("go")), NOW),
    );
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Prompt("held".into()));
    let rejected = machine.native(
        Native::Response {
            op,
            result: Err("no".into()),
        },
        NOW,
    );
    let answer = reply(&rejected, 3);
    assert_eq!(
        (answer.outcome, answer.reason),
        (
            ControlOutcome::Uncertain,
            Some(ControlReason::NativeRejected)
        )
    );
    let state = answer.state.unwrap();
    assert_eq!(state.condition, ExecutionCondition::Paused);
    assert_eq!(
        state.held_messages, 1,
        "the held message is restored, the resume message dropped"
    );
    let notpaused =
        started(HarnessKind::Pi).control(4, &request("x", ControlOperation::Resume, None), NOW);
    assert_eq!(reply(&notpaused, 4).reason, Some(ControlReason::NotPaused));
}

#[test]
fn the_held_queue_is_bounded() {
    let mut machine = started(HarnessKind::Codex);
    for index in 0..MAX_HELD_MESSAGES {
        let actions = machine.control(
            index as u64,
            &append(&format!("f{index}"), "m", AppendDelivery::FollowUp),
            NOW,
        );
        assert_eq!(
            reply(&actions, index as u64).outcome,
            ControlOutcome::Accepted
        );
    }
    let full = machine.control(99, &append("full", "m", AppendDelivery::FollowUp), NOW);
    assert_eq!(reply(&full, 99).reason, Some(ControlReason::QueueFull));
}

#[test]
fn exit_settles_outstanding_answers_honestly() {
    let mut machine = started(HarnessKind::Pi);
    let actions = drive!(
        machine,
        machine.control(1, &append("s", "x", AppendDelivery::Steer), NOW),
    );
    assert_eq!(commands(&actions).len(), 1);
    let exited = machine.exited(NOW);
    assert_eq!(
        reply(&exited, 1).reason,
        Some(ControlReason::NativeDeliveryUnknown)
    );
    assert!(
        machine.native(Native::Settled, NOW).is_empty(),
        "nothing happens after exit"
    );
    assert!(machine.exited(NOW).is_empty());

    let mut paused = started(HarnessKind::Claude);
    drive!(
        paused,
        paused.control(1, &request("p", ControlOperation::Pause, None), NOW),
    );
    let exited = paused.exited(NOW);
    assert_eq!(
        reply(&exited, 1).reason,
        Some(ControlReason::InterruptUnconfirmed)
    );
}

#[test]
fn pause_needs_an_active_turn_and_the_startup_prompt_is_sent_once() {
    let mut machine = started(HarnessKind::Pi);
    assert!(machine.start("again".into()).is_empty());
    machine.native(Native::QueueChanged(1), NOW);
    machine.native(Native::Settled, NOW);
    let pause = machine.control(1, &request("p", ControlOperation::Pause, None), NOW);
    assert_eq!(reply(&pause, 1).reason, Some(ControlReason::NoActiveTurn));
}

/// Pause a started Claude machine at `at` and confirm it; returns the answer's deadline.
fn pause_claude(machine: &mut Machine, call: Call, id: &str, at: i64) -> i64 {
    let actions = machine.control(call, &request(id, ControlOperation::Pause, None), at);
    let actions = deliver(machine, actions);
    assert_eq!(commands(&actions)[0].1, Command::Interrupt);
    let answer = reply(&machine.native(Native::Settled, at), call);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    answer.state.unwrap().wait_deadline_ms.unwrap()
}

#[test]
fn a_replayed_answer_carries_the_live_state_not_the_recorded_one() {
    let mut machine = started(HarnessKind::Claude);
    let first = pause_claude(&mut machine, 1, "p1", NOW);
    let resumed = drive!(
        machine,
        machine.control(2, &request("r", ControlOperation::Resume, None), NOW + 100),
    );
    let answer = reply(&resumed, 2);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert_eq!(answer.state.unwrap().wait_deadline_ms, None);
    let second = pause_claude(&mut machine, 3, "p2", NOW + 1_000);
    assert!(second > first);

    // Repeating the accepted Resume or the first Pause applies nothing and reports the
    // current wait, so neither can clear nor shorten the second Pause's deadline.
    for (call, id, operation) in [
        (4, "r", ControlOperation::Resume),
        (5, "p1", ControlOperation::Pause),
    ] {
        let replay = machine.control(call, &request(id, operation, None), NOW + 2_000);
        assert!(commands(&replay).is_empty(), "never applied twice");
        let answer = reply(&replay, call);
        assert_eq!(answer.outcome, ControlOutcome::Accepted, "{id}");
        let state = answer.state.unwrap();
        assert_eq!(state.condition, ExecutionCondition::Paused, "{id}");
        assert_eq!(state.wait_deadline_ms, Some(second), "{id}");
    }
}

#[test]
fn an_append_without_delivery_is_the_same_request_as_a_follow_up() {
    let mut machine = started(HarnessKind::Claude);
    let first = machine.control(
        1,
        &request("a", ControlOperation::Append, Some("more")),
        NOW,
    );
    assert_eq!(reply(&first, 1).outcome, ControlOutcome::Accepted);
    let repeat = machine.control(2, &append("a", "more", AppendDelivery::FollowUp), NOW);
    assert_eq!(reply(&repeat, 2).outcome, ControlOutcome::Accepted);
    assert_eq!(machine.state().held_messages, 1, "held once");
}

#[test]
fn a_resume_while_another_is_delivered_is_uncertain() {
    let mut machine = started(HarnessKind::Pi);
    let actions = drive!(
        machine,
        machine.control(1, &request("p", ControlOperation::Pause, None), NOW),
    );
    let clear = commands(&actions)[0].0;
    drive!(machine, machine.native(ok(clear), NOW));
    machine.native(Native::Settled, NOW);
    let first = drive!(
        machine,
        machine.control(2, &request("r1", ControlOperation::Resume, None), NOW),
    );
    assert_eq!(
        commands(&first).len(),
        1,
        "the first Resume is being delivered"
    );
    let second = machine.control(3, &request("r2", ControlOperation::Resume, None), NOW);
    let answer = reply(&second, 3);
    assert_eq!(
        (answer.outcome, answer.reason),
        (
            ControlOutcome::Uncertain,
            Some(ControlReason::RequestInFlight)
        )
    );
}

#[test]
fn the_pause_confirmation_bound_counts_from_the_request() {
    let mut machine = started(HarnessKind::Pi);
    let actions = machine.control(1, &request("p", ControlOperation::Pause, None), NOW);
    let arm = actions
        .iter()
        .position(|action| {
            matches!(
                action,
                Action::Arm {
                    timer: Timer::PauseConfirm(_),
                    ..
                }
            )
        })
        .expect("armed");
    let clear = actions
        .iter()
        .position(|action| matches!(action, Action::Native { .. }))
        .expect("clear_queue");
    assert!(
        arm < clear,
        "armed before the queue withdrawal write: {actions:?}"
    );
}

#[test]
fn a_resume_write_failure_clears_resuming_and_keeps_accepted_messages() {
    let mut machine = paused_pi(vec!["held".into()]);
    let actions = machine.control(2, &request("r1", ControlOperation::Resume, Some("go")), NOW);
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Prompt("held".into()));

    // The stdin write fails. The Harness may or may not have seen a partial line, so the
    // answer is `uncertain`, but no accepted message may be lost and `resuming` must clear.
    let failed = machine.written(op, Written::Failed, NOW);
    let answer = reply(&failed, 2);
    assert_eq!(
        (answer.outcome, answer.reason),
        (
            ControlOutcome::Uncertain,
            Some(ControlReason::NativeDeliveryUnknown)
        )
    );
    let state = answer.state.expect("live state");
    assert_eq!(state.condition, ExecutionCondition::Paused);
    assert_eq!(
        state.held_messages, 1,
        "the popped message is restored; the Resume message that never left is dropped"
    );

    // No stale `resuming`: the next Resume is attempted instead of `requestInFlight`.
    let again = machine.control(3, &request("r2", ControlOperation::Resume, None), NOW);
    assert!(no_reply(&again), "the retry is delivered, not refused");
    let (_, command) = commands(&again)[0].clone();
    assert_eq!(command, Command::Prompt("held".into()));
}

#[test]
fn a_late_resume_rejection_keeps_a_follow_up_accepted_meanwhile() {
    let mut machine = paused_pi(vec!["first".into()]);
    let actions = machine.control(
        2,
        &request("r", ControlOperation::Resume, Some("resume-msg")),
        NOW,
    );
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Prompt("first".into()));

    // The native response times out; the Resume message stays queued behind `first`.
    let timed_out = machine.timer(
        Timer::Response(op),
        NOW + i64::try_from(RESPONSE_BOUND.as_millis()).expect("bound"),
    );
    assert_eq!(
        reply(&timed_out, 2).reason,
        Some(ControlReason::NativeDeliveryUnknown)
    );
    assert_eq!(machine.state().held_messages, 1);

    // A follow-up accepted while the original response is in flight joins the queue.
    let follow = machine.control(3, &append("f", "follow-up", AppendDelivery::FollowUp), NOW);
    let answer = reply(&follow, 3);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert_eq!(answer.reason, Some(ControlReason::HeldByWorker));
    assert_eq!(machine.state().held_messages, 2);

    // The late rejection rolls back only the Resume's own appended entry.
    let late = machine.native(
        Native::Response {
            op,
            result: Err("no".into()),
        },
        NOW,
    );
    assert!(
        no_reply(&late),
        "the call was already answered as uncertain"
    );
    let state = machine.state();
    assert_eq!(state.condition, ExecutionCondition::Paused);
    assert_eq!(
        state.held_messages, 2,
        "the restored message and the later follow-up are both held"
    );

    // FIFO: the restored message runs first, then the follow-up on the next turn.
    let resumed = machine.control(4, &request("r2", ControlOperation::Resume, None), NOW);
    let (op, command) = commands(&resumed)[0].clone();
    assert_eq!(command, Command::Prompt("first".into()));
    let _ = machine.written(op, Written::Ok, NOW);
    let _ = machine.native(Native::TurnStarted, NOW);
    let _ = machine.native(
        Native::Response {
            op,
            result: Ok(NativeReply::default()),
        },
        NOW,
    );
    let settled = machine.native(Native::Settled, NOW);
    let (_, command) = commands(&settled)[0].clone();
    assert_eq!(command, Command::Prompt("follow-up".into()));
}
