use protocol::{
    AppendDelivery, CompletionPolicy, ControlAnswer, ControlOperation, ControlOutcome,
    ControlReason, ExecutionState, TaskControlPayload, TaskId,
};

use super::*;
use crate::harness::HarnessKind;

fn append(id: &str, message: &str, delivery: Option<AppendDelivery>) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("task_1"),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: Some(message.to_owned()),
        delivery,
    }
}

fn follow(id: &str, message: &str) -> TaskControlPayload {
    append(id, message, Some(AppendDelivery::FollowUp))
}

fn steer(id: &str, message: &str) -> TaskControlPayload {
    append(id, message, Some(AppendDelivery::Steer))
}

fn close(id: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("task_1"),
        request_id: id.to_owned(),
        operation: ControlOperation::Close,
        message: None,
        delivery: None,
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
            queue.extend(machine.written(*op, Written::Ok));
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

fn has_close_grace(actions: &[Action]) -> bool {
    actions.iter().any(|action| {
        matches!(
            action,
            Action::Arm {
                timer: Timer::CloseGrace,
                ..
            }
        )
    })
}

fn ok(op: Op) -> Native {
    Native::Response {
        op,
        result: Ok(NativeReply::default()),
    }
}

/// A started machine whose startup prompt was written (and acknowledged where native).
fn started_policy(kind: HarnessKind, policy: CompletionPolicy) -> Machine {
    let mut machine = Machine::new(kind.harness().profile, policy);
    let actions = drive!(machine, machine.start("startup".into()));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Prompt("startup".into()));
    if kind.harness().profile.acks_prompt {
        assert!(machine.native(ok(op)).is_empty());
    }
    if kind == HarnessKind::Codex {
        machine.native(Native::TurnStarted);
    }
    machine
}

fn started(kind: HarnessKind) -> Machine {
    started_policy(kind, CompletionPolicy::Auto)
}

/// A manual machine that has settled its first turn and is idle and available.
fn idle_manual(kind: HarnessKind) -> Machine {
    let mut machine = started_policy(kind, CompletionPolicy::Manual);
    let actions = machine.native(Native::Settled);
    assert!(!closes(&actions), "manual settlement must not close");
    assert!(!has_close_grace(&actions));
    assert_eq!(machine.execution_state(), Some(ExecutionState::Idle));
    machine
}

#[test]
fn settlement_without_pending_work_closes_then_terminates_after_grace() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = started(kind);
        assert_eq!(machine.execution_state(), Some(ExecutionState::Running));
        let actions = machine.native(Native::Settled);
        assert!(closes(&actions), "{kind:?}");
        assert!(has_close_grace(&actions));
        assert_eq!(machine.execution_state(), Some(ExecutionState::Closing));
        assert_eq!(machine.timer(Timer::CloseGrace), vec![Action::Terminate]);
        let late = machine.control(9, &follow("late", "x"));
        assert_eq!(reply(&late, 9).outcome, ControlOutcome::Rejected);
        assert_eq!(reply(&late, 9).reason, Some(ControlReason::Closing));
    }
}

#[test]
fn manual_settlement_stays_live_and_idle_without_closing() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = idle_manual(kind);
        // No EOF, no close-grace timer, and no termination merely because a turn ended.
        assert!(!closes(&machine.timer(Timer::SettleRecheck)));
        assert_eq!(machine.execution_state(), Some(ExecutionState::Idle));
    }
}

#[test]
fn an_idle_append_starts_another_native_turn_in_the_same_execution() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = idle_manual(kind);
        let actions = drive!(machine, machine.control(1, &follow("f1", "more work")));
        let (op, command) = commands(&actions)
            .into_iter()
            .find(|(_, command)| matches!(command, Command::Prompt(_)))
            .expect("a prompt starts the next turn");
        assert_eq!(command, Command::Prompt("more work".into()), "{kind:?}");
        // The startup prompt was not replayed; this is one new prompt only.
        assert_eq!(
            commands(&actions)
                .iter()
                .filter(|(_, command)| matches!(command, Command::Prompt(_)))
                .count(),
            1
        );
        assert_eq!(machine.execution_state(), Some(ExecutionState::Running));
        match kind.harness().profile.acks_prompt {
            true => {
                let answered = machine.native(ok(op));
                let answer = reply(&answered, 1);
                assert_eq!(
                    (answer.outcome, answer.delivery),
                    (ControlOutcome::Accepted, Some(AppendDelivery::FollowUp))
                );
            }
            false => {
                // Claude acknowledges no user message: delivery is the acceptance.
                let answer = reply(&actions, 1);
                assert_eq!(answer.outcome, ControlOutcome::Accepted);
            }
        }
        // Settlement returns the execution to idle, not to closing.
        let settled = machine.native(Native::Settled);
        assert!(!closes(&settled), "{kind:?}");
        assert_eq!(machine.execution_state(), Some(ExecutionState::Idle));
    }
}

#[test]
fn several_idle_append_cycles_reuse_one_execution() {
    let mut machine = idle_manual(HarnessKind::Claude);
    for cycle in 0..3 {
        let request = format!("f{cycle}");
        let actions = drive!(
            machine,
            machine.control(10 + cycle, &follow(&request, "again"))
        );
        assert!(commands(&actions)
            .iter()
            .any(|(_, command)| matches!(command, Command::Prompt(_))));
        assert!(!closes(&actions));
        let settled = machine.native(Native::Settled);
        assert!(!closes(&settled));
        assert_eq!(machine.execution_state(), Some(ExecutionState::Idle));
    }
}

#[test]
fn an_idle_steer_is_rejected_without_starting_a_turn() {
    let mut machine = idle_manual(HarnessKind::Pi);
    let actions = machine.control(1, &steer("s", "left"));
    assert_eq!(reply(&actions, 1).outcome, ControlOutcome::Rejected);
    assert_eq!(reply(&actions, 1).reason, Some(ControlReason::NoActiveTurn));
    assert!(commands(&actions).is_empty());
    assert_eq!(machine.execution_state(), Some(ExecutionState::Idle));
}

#[test]
fn a_pending_follow_up_is_drained_before_a_manual_execution_idles() {
    // A follow-up accepted while a turn is active stays pending at settlement.
    let mut machine = started_policy(HarnessKind::Claude, CompletionPolicy::Manual);
    let follow = machine.control(1, &follow("f", "later"));
    assert_eq!(reply(&follow, 1).reason, Some(ControlReason::HeldByWorker));
    let actions = drive!(machine, machine.native(Native::Settled));
    assert_eq!(commands(&actions)[0].1, Command::Prompt("later".into()));
    assert!(!closes(&actions), "manual drains, then idles");
    let settled = machine.native(Native::Settled);
    assert!(!closes(&settled));
    assert_eq!(machine.execution_state(), Some(ExecutionState::Idle));
}

#[test]
fn claude_steers_are_unsupported_and_follow_ups_are_held_until_result() {
    let mut machine = started(HarnessKind::Claude);
    let steer = machine.control(1, &steer("s", "x"));
    assert_eq!(reply(&steer, 1).outcome, ControlOutcome::Unsupported);
    assert_eq!(reply(&steer, 1).reason, Some(ControlReason::NotSupported));
    let follow = machine.control(2, &append("f", "later", None));
    let answer = reply(&follow, 2);
    assert_eq!(
        (answer.outcome, answer.delivery),
        (ControlOutcome::Accepted, Some(AppendDelivery::FollowUp))
    );
    assert_eq!(answer.reason, Some(ControlReason::HeldByWorker));
    assert!(commands(&follow).is_empty());
    let next = drive!(machine, machine.native(Native::Settled));
    assert_eq!(commands(&next)[0].1, Command::Prompt("later".into()));
    assert!(!closes(&next));
    assert!(closes(&machine.native(Native::Settled)));
}

#[test]
fn native_steering_is_answered_from_the_harness_response() {
    for kind in [HarnessKind::Pi, HarnessKind::Codex] {
        let mut machine = started(kind);
        let actions = drive!(machine, machine.control(1, &steer("s", "turn left")));
        let (op, command) = commands(&actions)[0].clone();
        assert_eq!(command, Command::Steer("turn left".into()));
        let answer = reply(&machine.native(ok(op)), 1);
        assert_eq!(
            (answer.outcome, answer.delivery),
            (ControlOutcome::Accepted, Some(AppendDelivery::Steer))
        );
        let actions = drive!(machine, machine.control(2, &steer("s2", "again")));
        let (op, _) = commands(&actions)[0].clone();
        let rejected = machine.native(Native::Response {
            op,
            result: Err("no active turn".into()),
        });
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
    let actions = drive!(machine, machine.control(1, &follow("f", "more")));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::FollowUp("more".into()));
    let settled = machine.native(Native::Settled);
    assert!(!closes(&settled), "an in-flight follow-up defers closing");
    let refused = drive!(
        machine,
        machine.native(Native::Response {
            op,
            result: Err("idle".into()),
        }),
    );
    assert_eq!(reply(&refused, 1).reason, Some(ControlReason::HeldByWorker));
    assert_eq!(commands(&refused)[0].1, Command::Prompt("more".into()));
}

#[test]
fn pi_messages_left_queued_after_settlement_are_recovered() {
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::QueueChanged(1));
    let settled = machine.native(Native::Settled);
    assert!(settled.contains(&Action::Arm {
        timer: Timer::SettleRecheck,
        after: SETTLE_RECHECK
    }));
    assert!(!closes(&settled));
    assert_eq!(machine.execution_state(), Some(ExecutionState::Running));
    let actions = drive!(machine, machine.timer(Timer::SettleRecheck));
    let (clear, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::ClearQueue);
    let next = drive!(
        machine,
        machine.native(Native::Response {
            op: clear,
            result: Ok(NativeReply {
                handled: false,
                cleared: vec!["late".into()],
            }),
        }),
    );
    assert_eq!(commands(&next)[0].1, Command::Prompt("late".into()));
}

#[test]
fn request_ids_are_fingerprinted_before_any_native_write() {
    let mut machine = started(HarnessKind::Pi);
    let first = drive!(machine, machine.control(1, &steer("id", "a")));
    assert_eq!(commands(&first).len(), 1);
    let in_flight = machine.control(2, &steer("id", "a"));
    assert_eq!(reply(&in_flight, 2).outcome, ControlOutcome::Uncertain);
    assert_eq!(
        reply(&in_flight, 2).reason,
        Some(ControlReason::RequestInFlight)
    );
    assert!(commands(&in_flight).is_empty());
    let reused = machine.control(3, &steer("id", "b"));
    assert_eq!(
        reply(&reused, 3).reason,
        Some(ControlReason::RequestIdReused)
    );
    let answered = machine.native(ok(commands(&first)[0].0));
    let repeat = machine.control(4, &steer("id", "a"));
    assert_eq!(reply(&repeat, 4), reply(&answered, 1));
    assert!(commands(&repeat).is_empty(), "never applied twice");
}

#[test]
fn a_steer_waits_for_the_codex_turn_id() {
    let mut machine = Machine::new(HarnessKind::Codex.harness().profile, CompletionPolicy::Auto);
    let actions = drive!(machine, machine.start("startup".into()));
    let (op, _) = commands(&actions)[0].clone();
    let rejected = machine.control(1, &steer("s", "x"));
    assert_eq!(
        reply(&rejected, 1).reason,
        Some(ControlReason::NoActiveTurn),
        "no turn id to steer yet"
    );
    machine.native(ok(op));
    machine.native(Native::TurnStarted);
    let ready = drive!(machine, machine.control(2, &steer("s2", "x")));
    assert_eq!(commands(&ready)[0].1, Command::Steer("x".into()));
}

#[test]
fn an_empty_append_is_unsupported_and_never_reaches_the_harness() {
    let mut machine = started(HarnessKind::Pi);
    let blank = machine.control(1, &append("b", "  ", None));
    assert_eq!(reply(&blank, 1).outcome, ControlOutcome::Unsupported);
    assert!(commands(&blank).is_empty());
}

/// A native prompt rejection that started no turn is not a completed turn: manual stays idle
/// and usable, auto still closes as before, and neither invents an accepted append.
#[test]
fn a_rejected_prompt_starts_no_turn_and_does_not_fabricate_settlement() {
    // First-prompt rejection under manual: the usable execution stays idle.
    let mut machine = Machine::new(HarnessKind::Pi.harness().profile, CompletionPolicy::Manual);
    let actions = drive!(machine, machine.start("startup".into()));
    let (op, _) = commands(&actions)[0].clone();
    let rejected = machine.native(Native::Response {
        op,
        result: Err("busy".into()),
    });
    assert!(!closes(&rejected));
    assert_eq!(machine.execution_state(), Some(ExecutionState::Idle));

    // Subsequent-prompt rejection from an idle append answers honestly and returns to idle.
    let appended = drive!(machine, machine.control(1, &follow("f", "again")));
    let (op, command) = commands(&appended)
        .into_iter()
        .find(|(_, command)| matches!(command, Command::Prompt(_)))
        .expect("a prompt");
    assert_eq!(command, Command::Prompt("again".into()));
    let rejected = machine.native(Native::Response {
        op,
        result: Err("no free turn".into()),
    });
    let answer = reply(&rejected, 1);
    assert_eq!(answer.outcome, ControlOutcome::Uncertain);
    assert_eq!(answer.reason, Some(ControlReason::NativeRejected));
    assert!(!closes(&rejected));
    assert_eq!(machine.execution_state(), Some(ExecutionState::Idle));

    // Auto still closes on the same rejection, preserving previous behavior.
    let mut auto = Machine::new(HarnessKind::Pi.harness().profile, CompletionPolicy::Auto);
    let actions = drive!(auto, auto.start("startup".into()));
    let (op, _) = commands(&actions)[0].clone();
    assert!(closes(&auto.native(Native::Response {
        op,
        result: Err("busy".into()),
    })));
}

/// An idle append whose native write fails leaves no started turn behind, so the execution
/// remains available for the next attempt rather than appearing to have failed a turn.
#[test]
fn an_undelivered_idle_append_leaves_the_execution_available() {
    let mut machine = idle_manual(HarnessKind::Codex);
    let actions = drive!(machine, machine.control(2, &follow("g", "x")));
    let op = commands(&actions)[0].0;
    let answer = machine.written(op, Written::Failed);
    assert_eq!(reply(&answer, 2).outcome, ControlOutcome::Uncertain);
    assert_eq!(
        reply(&answer, 2).reason,
        Some(ControlReason::NativeDeliveryUnknown)
    );
    assert_eq!(machine.execution_state(), Some(ExecutionState::Idle));
}

#[test]
fn an_idle_close_closes_immediately_and_rejects_later_appends() {
    let mut machine = idle_manual(HarnessKind::Pi);
    let actions = machine.control(1, &close("c"));
    let answer = reply(&actions, 1);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert_eq!(answer.delivery, None, "close carries no delivery");
    assert!(
        closes(&actions),
        "idle close enters the ordinary close path"
    );
    assert!(has_close_grace(&actions));
    assert_eq!(machine.execution_state(), Some(ExecutionState::Closing));

    let later = machine.control(2, &follow("f", "work"));
    assert_eq!(reply(&later, 2).outcome, ControlOutcome::Rejected);
    assert_eq!(reply(&later, 2).reason, Some(ControlReason::Closing));
}

#[test]
fn a_running_close_drains_the_active_turn_and_held_follow_ups() {
    let mut machine = started_policy(HarnessKind::Claude, CompletionPolicy::Manual);
    // Accept a follow-up while the turn is active: it is held for the next turn.
    let held = machine.control(1, &follow("f", "queued"));
    assert_eq!(reply(&held, 1).reason, Some(ControlReason::HeldByWorker));
    // Close while running: latch, answer accepted, but do not interrupt the active turn.
    let actions = machine.control(2, &close("c"));
    assert_eq!(reply(&actions, 2).outcome, ControlOutcome::Accepted);
    assert!(!closes(&actions), "an active turn is allowed to finish");
    // A later append is rejected though the execution is still running.
    let rejected = machine.control(3, &follow("g", "too late"));
    assert_eq!(reply(&rejected, 3).reason, Some(ControlReason::Closing));
    assert_eq!(machine.execution_state(), Some(ExecutionState::Closing));
    // Settlement drains the held follow-up first.
    let drained = drive!(machine, machine.native(Native::Settled));
    assert_eq!(commands(&drained)[0].1, Command::Prompt("queued".into()));
    assert!(!closes(&drained), "the drained turn must finish too");
    // The drained turn settles, and only then does closing start exactly once.
    let closing = machine.native(Native::Settled);
    assert!(closes(&closing));
}

#[test]
fn a_close_accepted_before_an_append_rejects_it_before_any_native_write() {
    let mut machine = idle_manual(HarnessKind::Codex);
    machine.control(1, &close("c"));
    let rejected = machine.control(2, &follow("f", "late"));
    assert_eq!(reply(&rejected, 2).outcome, ControlOutcome::Rejected);
    assert_eq!(reply(&rejected, 2).reason, Some(ControlReason::Closing));
    assert!(commands(&rejected).is_empty(), "never reached the Harness");
}

#[test]
fn repeated_close_is_idempotent_and_does_not_reopen_or_duplicate_closing() {
    let mut machine = idle_manual(HarnessKind::Claude);
    let first = machine.control(1, &close("c1"));
    assert!(closes(&first));
    let second = machine.control(2, &close("c2"));
    assert_eq!(
        reply(&second, 2).outcome,
        ControlOutcome::Accepted,
        "a repeated close acknowledges the accepted drain request"
    );
    assert!(
        !closes(&second),
        "the execution is not re-closed or reopened"
    );
    assert!(!has_close_grace(&second), "no duplicate close timer");
    // The same request ID and payload replays the recorded answer without applying twice.
    let replay = machine.control(3, &close("c1"));
    assert_eq!(reply(&replay, 3), reply(&first, 1));
    assert!(!closes(&replay));
}

#[test]
fn reusing_a_request_id_across_operations_is_rejected() {
    let mut machine = idle_manual(HarnessKind::Pi);
    // Use the ID for an append first, then for a close: a different payload under the same
    // ID is a reused request and must not apply.
    let actions = drive!(machine, machine.control(1, &follow("shared", "work")));
    let (op, _) = commands(&actions)[0].clone();
    let accepted = machine.native(ok(op));
    assert_eq!(reply(&accepted, 1).outcome, ControlOutcome::Accepted);
    let reused = machine.control(2, &close("shared"));
    assert_eq!(reply(&reused, 2).outcome, ControlOutcome::Rejected);
    assert_eq!(
        reply(&reused, 2).reason,
        Some(ControlReason::RequestIdReused)
    );
    assert!(commands(&reused).is_empty());
}

#[test]
fn a_settlement_race_with_close_has_one_deterministic_outcome() {
    // Settle first, then close: the manual execution idles and the close terminates.
    let mut settle_then_close = idle_manual(HarnessKind::Claude);
    let close_actions = settle_then_close.control(1, &close("c"));
    assert!(closes(&close_actions));

    // Close first, then settle: closing was latched while running, so settlement closes.
    let mut close_then_settle = started_policy(HarnessKind::Claude, CompletionPolicy::Manual);
    let close_actions = close_then_settle.control(1, &close("c"));
    assert!(!closes(&close_actions), "the active turn finishes first");
    assert!(closes(&close_then_settle.native(Native::Settled)));
}

#[test]
fn explicit_close_also_works_under_auto() {
    let mut machine = started(HarnessKind::Pi);
    let close_actions = machine.control(1, &close("c"));
    assert_eq!(reply(&close_actions, 1).outcome, ControlOutcome::Accepted);
    assert!(
        !closes(&close_actions),
        "the active turn is not interrupted"
    );
    assert!(closes(&machine.native(Native::Settled)));
}

/// A usable manual execution whose control is gone publishes no observation, so it can never
/// be reported as idle.
#[test]
fn an_ended_execution_reports_no_observation() {
    let mut machine = idle_manual(HarnessKind::Claude);
    machine.exited();
    assert_eq!(machine.execution_state(), None);
}
