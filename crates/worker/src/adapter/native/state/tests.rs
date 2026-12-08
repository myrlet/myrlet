use myrlet_protocol::{
    AppendDelivery, ControlAnswer, ControlOperation, ControlOutcome, ControlReason,
    TaskControlPayload, TaskId,
};

use super::*;
use crate::adapter::harness::HarnessKind;

const NOW: i64 = 1_000_000;

fn append(id: &str, message: Option<&str>, delivery: Option<AppendDelivery>) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("task_1"),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: message.map(str::to_owned),
        delivery,
    }
}

fn follow(id: &str, message: &str) -> TaskControlPayload {
    append(id, Some(message), Some(AppendDelivery::FollowUp))
}

fn steer(id: &str, message: &str) -> TaskControlPayload {
    append(id, Some(message), Some(AppendDelivery::Steer))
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
    let actions = drive!(machine, machine.start("startup".into()));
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

#[test]
fn settlement_without_pending_work_closes_then_terminates_after_grace() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = started(kind);
        let actions = machine.native(Native::Settled, NOW);
        assert!(closes(&actions), "{kind:?}");
        assert!(actions.contains(&Action::Arm {
            timer: Timer::CloseGrace,
            after: CLOSE_GRACE
        }));
        assert_eq!(
            machine.timer(Timer::CloseGrace, NOW),
            vec![Action::Terminate]
        );
        let late = machine.control(9, &follow("late", "x"), NOW);
        assert_eq!(reply(&late, 9).outcome, ControlOutcome::Rejected);
        assert_eq!(reply(&late, 9).reason, Some(ControlReason::Closing));
    }
}

#[test]
fn claude_steers_are_unsupported_and_follow_ups_are_held_until_result() {
    let mut machine = started(HarnessKind::Claude);
    let steer = machine.control(1, &steer("s", "x"), NOW);
    assert_eq!(reply(&steer, 1).outcome, ControlOutcome::Unsupported);
    assert_eq!(reply(&steer, 1).reason, Some(ControlReason::NotSupported));
    let follow = machine.control(2, &append("f", Some("later"), None), NOW);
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
        let actions = drive!(machine, machine.control(1, &steer("s", "turn left"), NOW));
        let (op, command) = commands(&actions)[0].clone();
        assert_eq!(command, Command::Steer("turn left".into()));
        let answer = reply(&machine.native(ok(op), NOW), 1);
        assert_eq!(
            (answer.outcome, answer.delivery),
            (ControlOutcome::Accepted, Some(AppendDelivery::Steer))
        );
        let actions = drive!(machine, machine.control(2, &steer("s2", "again"), NOW));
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
    let actions = drive!(machine, machine.control(1, &follow("f", "more"), NOW));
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
    let first = drive!(machine, machine.control(1, &steer("id", "a"), NOW));
    assert_eq!(commands(&first).len(), 1);
    let in_flight = machine.control(2, &steer("id", "a"), NOW);
    assert_eq!(reply(&in_flight, 2).outcome, ControlOutcome::Uncertain);
    assert_eq!(
        reply(&in_flight, 2).reason,
        Some(ControlReason::RequestInFlight)
    );
    assert!(commands(&in_flight).is_empty());
    let reused = machine.control(3, &steer("id", "b"), NOW);
    assert_eq!(
        reply(&reused, 3).reason,
        Some(ControlReason::RequestIdReused)
    );
    let answered = machine.native(ok(commands(&first)[0].0), NOW);
    let repeat = machine.control(4, &steer("id", "a"), NOW);
    assert_eq!(reply(&repeat, 4), reply(&answered, 1));
    assert!(commands(&repeat).is_empty(), "never applied twice");
}

#[test]
fn a_steer_waits_for_the_codex_turn_id() {
    let mut machine = Machine::new(HarnessKind::Codex.profile());
    let actions = drive!(machine, machine.start("startup".into()));
    let (op, _) = commands(&actions)[0].clone();
    let rejected = machine.control(1, &steer("s", "x"), NOW);
    assert_eq!(
        reply(&rejected, 1).reason,
        Some(ControlReason::NoActiveTurn),
        "no turn id to steer yet"
    );
    machine.native(ok(op), NOW);
    machine.native(Native::TurnStarted, NOW);
    let ready = drive!(machine, machine.control(2, &steer("s2", "x"), NOW));
    assert_eq!(commands(&ready)[0].1, Command::Steer("x".into()));
}

#[test]
fn an_empty_append_is_unsupported_and_never_reaches_the_harness() {
    let mut machine = started(HarnessKind::Pi);
    let blank = machine.control(1, &append("b", Some("  "), None), NOW);
    assert_eq!(reply(&blank, 1).outcome, ControlOutcome::Unsupported);
    assert!(commands(&blank).is_empty());
    let missing = machine.control(2, &append("m", None, None), NOW);
    assert_eq!(reply(&missing, 2).reason, Some(ControlReason::NotSupported));
    assert!(commands(&missing).is_empty());
}
