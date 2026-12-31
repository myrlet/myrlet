use protocol::{
    CompletionPolicy, ControlAnswer, ControlOperation, ControlOutcome, ControlReason,
    LifecycleEvent, RoundEndReason, TaskControlPayload, TaskId,
};

use super::*;
use crate::harness::HarnessKind;

fn append(id: &str, message: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: Some(message.to_owned()),
        after_round: None,
    }
}

fn follow(id: &str, message: &str) -> TaskControlPayload {
    append(id, message)
}

fn interrupt(id: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        request_id: id.to_owned(),
        operation: ControlOperation::Interrupt,
        message: None,
        after_round: None,
    }
}

fn close(id: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        request_id: id.to_owned(),
        operation: ControlOperation::Close,
        message: None,
        after_round: None,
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
    let mut queue: std::collections::VecDeque<Action> = actions.into();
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

/// Every lifecycle event in `actions`, with its end offset.
fn lifecycle(actions: &[Action]) -> Vec<(&LifecycleEvent, u64)> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Lifecycle { event, end_offset } => Some((event, *end_offset)),
            _ => None,
        })
        .collect()
}

fn lifecycle_events(actions: &[Action]) -> Vec<LifecycleEvent> {
    lifecycle(actions)
        .into_iter()
        .map(|(event, _)| event.clone())
        .collect()
}

/// The Settle events (and their end offsets) in `actions`.
fn settles(actions: &[Action]) -> Vec<(u32, RoundEndReason, u64)> {
    lifecycle(actions)
        .into_iter()
        .filter_map(|(event, offset)| match event {
            LifecycleEvent::Settle {
                round_number,
                reason,
                ..
            } => Some((*round_number, *reason, offset)),
            _ => None,
        })
        .collect()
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

fn has_reconcile(actions: &[Action], op: Op) -> bool {
    actions.iter().any(|action| {
        matches!(
            action,
            Action::Arm {
                timer: Timer::Reconcile(armed),
                ..
            } if *armed == op
        )
    })
}

fn ok(op: Op) -> Native {
    Native::Response {
        op,
        result: Ok(NativeReply::default()),
    }
}

fn children(active: usize) -> Native {
    Native::ChildAgentsChanged { active }
}

/// A started machine whose startup prompt was written (and acknowledged where native).
fn started_policy(kind: HarnessKind, policy: CompletionPolicy) -> Machine {
    let mut machine = Machine::new(kind.harness().profile, policy);
    let actions = drive!(machine, machine.start("startup".into()));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Prompt("startup".into()));
    // Writing the startup prompt opens no Round.
    assert_eq!(machine.open_round(), None, "{kind:?}");
    if kind.harness().profile.acks_prompt {
        let ack = machine.native(ok(op));
        // A native acceptance is the first evidence and opens Round 1.
        assert_eq!(machine.open_round(), Some(1), "{kind:?}");
        assert!(lifecycle_events(&ack).iter().any(|event| matches!(
            event,
            LifecycleEvent::Begin {
                round_number: 1,
                ..
            }
        )));
    }
    if kind == HarnessKind::Codex {
        assert!(machine.native(Native::TurnStarted).is_empty());
        assert_eq!(machine.open_round(), Some(1));
    }
    machine
}

fn started(kind: HarnessKind) -> Machine {
    started_policy(kind, CompletionPolicy::Auto)
}

fn active_claude(policy: CompletionPolicy) -> Machine {
    let mut machine = started_policy(HarnessKind::Claude, policy);
    let _ = machine.native(Native::Capabilities {
        steer: true,
        interrupt: true,
    });
    machine.native(Native::TurnStarted);
    machine
}

/// A manual machine that has settled its first turn and is idle and available.
fn idle_manual(kind: HarnessKind) -> Machine {
    let mut machine = started_policy(kind, CompletionPolicy::Manual);
    let actions = machine.native(Native::Settled { interrupted: false });
    assert!(!closes(&actions), "manual settlement must not close");
    assert!(!has_close_grace(&actions));
    assert_eq!(machine.open_round(), None);
    assert!(machine.control_available());
    machine
}

/// Round 1 has settled and the next prompt is written but still awaiting its ACK.
fn pending_codex_append() -> (Machine, Op) {
    let mut machine = idle_manual(HarnessKind::Codex);
    let actions = drive!(machine, machine.control(1, &follow("a", "work")));
    let op = commands(&actions)[0].0;
    (machine, op)
}

// ---------------------------------------------------------------------------
// Round boundaries (#302).
// ---------------------------------------------------------------------------

#[test]
fn a_round_opens_only_on_native_evidence_and_settles_after_the_record() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        // A fresh machine whose startup prompt was only written: no Round exists yet.
        let mut machine = Machine::new(kind.harness().profile, CompletionPolicy::Manual);
        let actions = drive!(machine, machine.start("startup".into()));
        let (op, _) = commands(&actions)[0].clone();
        assert_eq!(
            machine.open_round(),
            None,
            "{kind:?}: no start from a pipe write"
        );
        if kind.harness().profile.acks_prompt {
            // A native acceptance is the first evidence for a Harness that acknowledges.
            let ack = machine.native(ok(op));
            assert_eq!(
                lifecycle_events(&ack),
                vec![LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None
                }],
                "{kind:?}: native acceptance opens Round 1"
            );
            assert_eq!(lifecycle(&ack)[0].1, 0);
        } else {
            machine.observe(Span { start: 10, end: 40 });
            let started = machine.native(Native::TurnStarted);
            assert_eq!(
                lifecycle_events(&started),
                vec![LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None
                }],
                "{kind:?}: native start evidence opens Round 1"
            );
            assert_eq!(
                lifecycle(&started)[0].1,
                10,
                "Begin pins its record's start"
            );
        }
        assert_eq!(machine.open_round(), Some(1));
        machine.observe(Span { start: 40, end: 90 });
        let settled = machine.native(Native::Settled { interrupted: false });
        assert_eq!(
            lifecycle_events(&settled),
            vec![LifecycleEvent::Settle {
                round_number: 1,
                reason: RoundEndReason::Idle,
            }],
            "{kind:?}: manual settlement is a genuine idle"
        );
        assert_eq!(
            lifecycle(&settled)[0].1,
            90,
            "Settle pins the end of the draining record"
        );
        assert_eq!(machine.open_round(), None);
    }
}

#[test]
fn native_round_output_is_bounded_before_it_is_reported() {
    let mut machine = started(HarnessKind::Claude);
    let long = "x".repeat(protocol::MAX_OUTPUT_TEXT_BYTES + 1024);
    assert!(machine
        .native(Native::Note {
            text: Some(long),
            usage: None,
        })
        .is_empty());

    let actions = machine.native(Native::Settled { interrupted: false });
    let text = actions
        .iter()
        .find_map(|action| match action {
            Action::RoundFacts { text, .. } => text.clone(),
            _ => None,
        })
        .expect("the Round reports its captured output");
    assert!(text.len() <= protocol::MAX_OUTPUT_TEXT_BYTES);
    assert!(text.contains("truncated"));
}

#[test]
fn settlement_before_the_first_ack_still_opens_and_settles_one_round() {
    let mut machine = Machine::new(
        HarnessKind::Claude.harness().profile,
        CompletionPolicy::Manual,
    );
    let _ = drive!(machine, machine.start("startup".into()));
    machine.observe(Span {
        start: 100,
        end: 210,
    });
    // The `result` record is the very first evidence of this execution.
    let actions = machine.native(Native::Settled { interrupted: false });
    assert_eq!(
        lifecycle_events(&actions),
        vec![
            LifecycleEvent::Begin {
                round_number: 1,
                request_id: None
            },
            LifecycleEvent::Settle {
                round_number: 1,
                reason: RoundEndReason::Idle,
            },
        ]
    );
    assert_eq!(lifecycle(&actions)[0].1, 100);
    assert_eq!(lifecycle(&actions)[1].1, 210);
}

#[test]
fn an_observation_opens_the_round_before_its_work() {
    // Claude emits assistant records before its `result`; the first one opens the Round.
    let mut machine = Machine::new(
        HarnessKind::Claude.harness().profile,
        CompletionPolicy::Manual,
    );
    let _ = drive!(machine, machine.start("startup".into()));
    machine.observe(Span { start: 5, end: 60 });
    let actions = machine.native(Native::Observed);
    assert_eq!(
        lifecycle_events(&actions),
        vec![LifecycleEvent::Begin {
            round_number: 1,
            request_id: None
        }]
    );
    assert_eq!(lifecycle(&actions)[0].1, 5);
    // A repeated observation never reopens or duplicates the Round.
    machine.observe(Span { start: 60, end: 90 });
    assert!(machine.native(Native::Observed).is_empty());
}

#[test]
fn an_interrupted_first_prompt_leaves_no_round() {
    let mut machine = Machine::new(HarnessKind::Pi.harness().profile, CompletionPolicy::Manual);
    let actions = drive!(machine, machine.start("startup".into()));
    let (op, _) = commands(&actions)[0].clone();
    // A definitive rejection that started no run must not open a boundary.
    let rejected = machine.native(Native::Response {
        op,
        result: Err("busy".into()),
    });
    assert_eq!(machine.open_round(), None);
    assert_eq!(
        lifecycle_events(&rejected),
        [LifecycleEvent::Rejected { request_id: None }]
    );
}

#[test]
fn an_accepted_running_append_correlates_the_current_round() {
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::TurnStarted);
    let actions = drive!(machine, machine.control(1, &follow("s", "turn left")));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Steer("turn left".into()));
    let answered = machine.native(ok(op));
    let answer = reply(&answered, 1);
    assert_eq!(answer.round_number, Some(1));
    assert!(!answer.starts_round, "a running append starts no new Round");
}

// ---------------------------------------------------------------------------
// Settlement, close and drain.
// ---------------------------------------------------------------------------

#[test]
fn settlement_without_pending_work_closes_then_terminates_after_grace() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = started(kind);
        assert!(machine.control_available());
        let actions = machine.native(Native::Settled { interrupted: false });
        assert!(closes(&actions), "{kind:?}");
        assert!(has_close_grace(&actions));
        // For Claude the settlement is also the first evidence, so Begin precedes Settle.
        assert_eq!(
            settles(&actions),
            vec![(1, RoundEndReason::Idle, 0)],
            "{kind:?}: auto settlement reports a genuine idle Round then closes"
        );
        assert!(!machine.control_available());
        assert_eq!(machine.timer(Timer::CloseGrace), vec![Action::Terminate]);
        let late = machine.control(9, &follow("late", "x"));
        assert_eq!(reply(&late, 9).outcome, ControlOutcome::Rejected);
        assert_eq!(reply(&late, 9).reason, Some(ControlReason::Closing));
    }
}

#[test]
fn manual_settlement_stays_live_and_idle_without_closing() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        let machine = idle_manual(kind);
        assert!(machine.control_available());
    }
}

#[test]
fn a_running_close_drains_then_settles_the_round_to_closed() {
    let mut machine = started_policy(HarnessKind::Claude, CompletionPolicy::Manual);
    machine.native(Native::TurnStarted);
    let actions = machine.control(2, &close("c"));
    assert_eq!(reply(&actions, 2).outcome, ControlOutcome::Accepted);
    assert!(!closes(&actions), "an active turn is allowed to finish");
    // The Close transition is published before the caller is woken (#301): the reply is the
    // last action of the input.
    let kinds: Vec<_> = actions
        .iter()
        .map(|action| match action {
            Action::Lifecycle { .. } => "lifecycle",
            Action::Reply { .. } => "reply",
            Action::Native { .. } => "native",
            Action::CloseStdin => "close",
            Action::Arm { .. } => "arm",
            Action::Terminate => "terminate",
            Action::RoundFacts { .. } => "facts",
        })
        .collect();
    assert_eq!(lifecycle_events(&actions), vec![LifecycleEvent::Closing]);
    assert!(
        kinds.iter().position(|kind| *kind == "lifecycle")
            < kinds.iter().position(|kind| *kind == "reply"),
        "Closing is published before the reply: {kinds:?}"
    );
    let rejected = machine.control(3, &follow("g", "too late"));
    assert_eq!(reply(&rejected, 3).reason, Some(ControlReason::Closing));
    assert!(!machine.control_available());
    let closing = machine.native(Native::Settled { interrupted: false });
    assert!(closes(&closing));
    assert_eq!(
        lifecycle_events(&closing),
        vec![LifecycleEvent::Settle {
            round_number: 1,
            reason: RoundEndReason::Closed,
        }]
    );
}

#[test]
fn an_idle_close_publishes_closing_before_the_reply_and_starts_no_round() {
    let mut machine = idle_manual(HarnessKind::Pi);
    let actions = machine.control(1, &close("c"));
    let answer = reply(&actions, 1);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert!(closes(&actions));
    assert_eq!(lifecycle_events(&actions), vec![LifecycleEvent::Closing]);
    assert!(!machine.control_available());
    let later = machine.control(2, &follow("f", "work"));
    assert_eq!(reply(&later, 2).outcome, ControlOutcome::Rejected);
    assert_eq!(reply(&later, 2).reason, Some(ControlReason::Closing));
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
    assert_eq!(lifecycle_events(&first), vec![LifecycleEvent::Closing]);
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
    assert!(
        lifecycle_events(&second).is_empty(),
        "a repeated close publishes no second Closing"
    );
    let replay = machine.control(3, &close("c1"));
    assert_eq!(reply(&replay, 3), reply(&first, 1));
    assert!(!closes(&replay));
}

#[test]
fn a_settlement_race_with_close_has_one_deterministic_outcome() {
    // Settle first, then close: the manual execution idles and the close terminates.
    let mut settle_then_close = idle_manual(HarnessKind::Claude);
    let close_actions = settle_then_close.control(1, &close("c"));
    assert!(closes(&close_actions));

    // Close first, then settle: closing was latched while running, so settlement closes.
    let mut close_then_settle = started_policy(HarnessKind::Claude, CompletionPolicy::Manual);
    close_then_settle.native(Native::TurnStarted);
    let close_actions = close_then_settle.control(1, &close("c"));
    assert!(!closes(&close_actions), "the active turn finishes first");
    let settled = close_then_settle.native(Native::Settled { interrupted: false });
    assert!(closes(&settled));
    assert_eq!(
        lifecycle_events(&settled),
        vec![LifecycleEvent::Settle {
            round_number: 1,
            reason: RoundEndReason::Closed,
        }]
    );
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
    let settled = machine.native(Native::Settled { interrupted: false });
    assert!(closes(&settled));
    assert_eq!(
        settles(&settled),
        vec![(1, RoundEndReason::Closed, 0)],
        "explicit Close still settles closed under auto"
    );
}

// ---------------------------------------------------------------------------
// Idle continuation and Append delivery.
// ---------------------------------------------------------------------------

#[test]
fn an_idle_append_announces_starting_then_begins_on_evidence() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = idle_manual(kind);
        let actions = drive!(machine, machine.control(1, &follow("f1", "more work")));
        let (op, command) = commands(&actions)
            .into_iter()
            .find(|(_, command)| matches!(command, Command::Prompt(_)))
            .expect("a prompt starts the next turn");
        assert_eq!(command, Command::Prompt("more work".into()), "{kind:?}");
        // Accepted idle input is a control outcome. It publishes no lifecycle event and
        // opens no Round; the Task stays idle until native evidence.
        assert!(
            lifecycle_events(&actions).is_empty(),
            "{kind:?}: accepting an idle input does not change lifecycle"
        );
        assert_eq!(
            machine.open_round(),
            None,
            "{kind:?}: accepting an idle input starts no Round"
        );
        // The answer names the anticipated next Round and requires the exact request ID.
        match kind.harness().profile.acks_prompt {
            true => {
                let answered = machine.native(ok(op));
                let answer = reply(&answered, 1);
                assert_eq!(answer.round_number, Some(2));
                assert!(answer.starts_round);
                assert!(lifecycle_events(&answered)
                    .iter()
                    .any(|event| matches!(event, LifecycleEvent::Begin { .. })));
            }
            false => {
                let answer = reply(&actions, 1);
                assert_eq!(answer.round_number, Some(2));
                assert!(answer.starts_round);
            }
        }
        if kind.harness().profile.acks_prompt {
            assert_eq!(
                machine.open_round(),
                Some(2),
                "{kind:?}: native acceptance opens the anticipated Round"
            );
        } else {
            // Claude's pipe write is not execution evidence: the Round stays unopened until a
            // native record proves the turn ran.
            assert_eq!(
                machine.open_round(),
                None,
                "{kind:?}: a pipe write opens no Round"
            );
            machine.native(Native::TurnStarted);
            assert_eq!(machine.open_round(), Some(2), "{kind:?}");
        }
        let settled = machine.native(Native::Settled { interrupted: false });
        assert!(!closes(&settled), "{kind:?}");
        // For Claude the settlement is also the first evidence of this Round.
        assert_eq!(
            settles(&settled),
            vec![(2, RoundEndReason::Idle, 0)],
            "{kind:?}: manual settlement idles the anticipated Round"
        );
    }
}

#[test]
fn claude_idle_append_opens_its_round_only_on_native_evidence() {
    let mut machine = idle_manual(HarnessKind::Claude);
    let actions = drive!(machine, machine.control(1, &follow("f1", "again")));
    // The pipe write is accepted but opens nothing; the answer anticipates Round 2.
    assert_eq!(machine.open_round(), None);
    assert_eq!(reply(&actions, 1).round_number, Some(2));
    assert!(reply(&actions, 1).starts_round);
    // A native turn-start record is the evidence that opens it, carrying the request ID.
    machine.observe(Span { start: 0, end: 20 });
    let begun = machine.native(Native::TurnStarted);
    assert_eq!(
        lifecycle_events(&begun),
        vec![LifecycleEvent::Begin {
            round_number: 2,
            request_id: Some("f1".into())
        }]
    );
}

#[test]
fn several_idle_append_cycles_open_distinct_rounds() {
    let mut machine = idle_manual(HarnessKind::Claude);
    assert_eq!(machine.open_round(), None);
    // The startup turn already settled as Round 1, so the first continuation begins Round 2.
    for cycle in 0u32..3 {
        let request = format!("f{cycle}");
        let actions = drive!(
            machine,
            machine.control(10 + cycle as u64, &follow(&request, "again"))
        );
        assert!(commands(&actions)
            .iter()
            .any(|(_, command)| matches!(command, Command::Prompt(_))));
        machine.native(Native::TurnStarted);
        assert_eq!(machine.open_round(), Some(cycle + 2));
        let settled = machine.native(Native::Settled { interrupted: false });
        assert!(!closes(&settled));
        assert_eq!(machine.open_round(), None);
    }
}

#[test]
fn running_appends_use_native_steer_for_all_harnesses() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = started(kind);
        if kind == HarnessKind::Claude {
            let _ = machine.native(Native::Capabilities {
                steer: true,
                interrupt: true,
            });
        }
        if machine.open_round().is_none() {
            machine.native(Native::TurnStarted);
        }
        assert_eq!(machine.open_round(), Some(1), "{kind:?}");
        let actions = drive!(machine, machine.control(1, &follow("f", "turn left")));
        let (op, command) = commands(&actions)[0].clone();
        assert_eq!(command, Command::Steer("turn left".into()), "{kind:?}");
        let answered = machine.native(ok(op));
        let answer = reply(&answered, 1);
        assert_eq!(answer.outcome, ControlOutcome::Accepted, "{kind:?}");
        assert_eq!(answer.round_number, Some(1), "{kind:?}");
        assert!(
            !answer.starts_round,
            "{kind:?}: a running steer starts no new Round"
        );
        assert!(
            machine.pending_steers.contains(&op),
            "{kind:?}: accepted but unconsumed"
        );
        let consumed = machine.native(Native::SteerConsumed { op });
        assert!(
            !machine.pending_steers.contains(&op),
            "{kind:?}: consumption is distinct from acceptance"
        );
        assert!(settles(&consumed).is_empty());
        let settled = machine.native(Native::Settled { interrupted: false });
        assert_eq!(
            settles(&settled),
            vec![(1, RoundEndReason::Idle, 0)],
            "{kind:?}: after consumption the ordinary completion policy applies"
        );
    }
}

#[test]
fn claude_steer_is_capability_gated() {
    let mut machine = started(HarnessKind::Claude);
    let missing = machine.control(1, &follow("f", "x"));
    assert_eq!(reply(&missing, 1).outcome, ControlOutcome::Unsupported);
    assert_eq!(reply(&missing, 1).reason, Some(ControlReason::NotSupported));
    assert!(
        commands(&missing).is_empty(),
        "nothing reaches the unsupported CLI"
    );
    let _ = machine.native(Native::Capabilities {
        steer: false,
        interrupt: true,
    });
    let old = machine.control(2, &follow("f2", "x"));
    assert_eq!(reply(&old, 2).outcome, ControlOutcome::Unsupported);
    assert!(commands(&old).is_empty());
}

#[test]
fn codex_steer_response_after_turn_end_is_not_accepted() {
    let mut machine = started(HarnessKind::Codex);
    machine.native(Native::TurnStarted);
    let actions = drive!(machine, machine.control(1, &follow("c", "x")));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Steer("x".into()));
    let before = machine.native(Native::Settled { interrupted: false });
    assert!(
        settles(&before).is_empty(),
        "an in-flight steer defers settlement until its answer"
    );
    let late = machine.native(ok(op));
    let answer = reply(&late, 1);
    assert_eq!(answer.outcome, ControlOutcome::Uncertain);
    assert_eq!(answer.reason, Some(ControlReason::NativeDeliveryUnknown));
    assert!(!machine.pending_steers.contains(&op));
    assert_eq!(
        settles(&late).len(),
        1,
        "the late uncertainty resolves settlement"
    );
}

#[test]
fn pi_steer_response_after_turn_end_is_withdrawn_and_rejected() {
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::TurnStarted);
    let actions = drive!(machine, machine.control(1, &follow("c", "x")));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Steer("x".into()));
    let before = machine.native(Native::Settled { interrupted: false });
    assert!(
        settles(&before).is_empty(),
        "an in-flight steer defers settlement"
    );
    let late = machine.native(ok(op));
    let answer = reply(&late, 1);
    assert_eq!(answer.outcome, ControlOutcome::Rejected);
    assert_eq!(answer.reason, Some(ControlReason::NoActiveTurn));
    let (cleanup, command) = commands(&late)[0].clone();
    assert_eq!(command, Command::ClearQueue);
    assert!(
        settles(&late).is_empty(),
        "Idle waits for the tracked clear acknowledgement"
    );
    assert!(machine.pending_steers.contains(&op));
    let cleared = machine.native(ok(cleanup));
    assert_eq!(settles(&cleared).len(), 1);
    assert!(machine.pending_steers.is_empty());
}

#[test]
fn silent_claude_prompts_bound_close_without_inventing_a_round() {
    for idle in [false, true] {
        let mut machine = Machine::new(
            HarnessKind::Claude.harness().profile,
            CompletionPolicy::Manual,
        );
        let mut actions = drive!(machine, machine.start("start".into()));
        if idle {
            machine.native(Native::Settled { interrupted: false });
            actions = drive!(machine, machine.control(1, &append("next", "continue")));
            assert_eq!(reply(&actions, 1).outcome, ControlOutcome::Accepted);
        }
        let op = commands(&actions)[0].0;
        assert!(has_reconcile(&actions, op));
        assert!(!closes(&machine.control(2, &close("close"))));
        let expired = machine.timer(Timer::Reconcile(op));
        assert!(closes(&expired) && has_close_grace(&expired));
        assert!(lifecycle_events(&expired).is_empty());
        assert_eq!(machine.open_round(), None);
    }
}

#[test]
fn claude_continuation_consumed_before_ack_waits_for_its_own_result() {
    let mut machine = active_claude(CompletionPolicy::Manual);
    let actions = drive!(machine, machine.control(1, &follow("f", "late")));
    let op = commands(&actions)[0].0;
    machine.native(Native::Settled { interrupted: false });
    machine.native(Native::SteerConsumed { op });
    let accepted = machine.native(ok(op));
    assert_eq!(reply(&accepted, 1).outcome, ControlOutcome::Accepted);
    assert!(settles(&accepted).is_empty());
    machine.native(Native::TurnStarted);
    assert_eq!(
        settles(&machine.native(Native::Settled { interrupted: false })),
        vec![(1, RoundEndReason::Idle, 0)]
    );
}

#[test]
fn a_claude_steer_crossing_turn_end_keeps_the_same_round() {
    let mut machine = active_claude(CompletionPolicy::Manual);
    let actions = drive!(machine, machine.control(1, &follow("f", "late")));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Steer("late".into()));
    let accepted = machine.native(ok(op));
    assert_eq!(reply(&accepted, 1).outcome, ControlOutcome::Accepted);
    assert!(machine.pending_steers.contains(&op));
    // The active turn ends before the queued message was consumed: do not settle and do
    // not mark the ended turn as a successful injection.
    let settled = machine.native(Native::Settled { interrupted: false });
    assert!(settles(&settled).is_empty());
    assert_eq!(machine.open_round(), Some(1));
    assert!(machine.pending_steers.contains(&op));
    // Claude can emit command_lifecycle started just before the next init/TurnStarted.
    let consumed = machine.native(Native::SteerConsumed { op });
    assert!(!machine.pending_steers.contains(&op));
    assert!(
        settles(&consumed).is_empty(),
        "consumption alone must not settle before the next turn settles"
    );
    let next = machine.native(Native::TurnStarted);
    assert!(settles(&next).is_empty());
    assert_eq!(machine.open_round(), Some(1));
    let done = machine.native(Native::Settled { interrupted: false });
    assert_eq!(
        settles(&done),
        vec![(1, RoundEndReason::Idle, 0)],
        "the Round settles only after the steered turn drains"
    );
}

#[test]
fn a_claude_queued_acceptance_after_result_stays_in_the_same_round() {
    let mut machine = active_claude(CompletionPolicy::Auto);
    let actions = drive!(machine, machine.control(1, &follow("f", "late")));
    let (op, _) = commands(&actions)[0].clone();
    let before = machine.native(Native::Settled { interrupted: false });
    assert!(
        settles(&before).is_empty(),
        "in-flight steer defers settlement"
    );
    let accepted = machine.native(ok(op));
    assert_eq!(reply(&accepted, 1).outcome, ControlOutcome::Accepted);
    assert!(settles(&accepted).is_empty());
    assert!(machine.pending_steers.contains(&op));
    assert_eq!(machine.open_round(), Some(1));
    machine.native(Native::TurnStarted);
    machine.native(Native::SteerConsumed { op });
    let done = machine.native(Native::Settled { interrupted: false });
    assert_eq!(
        settles(&done),
        vec![(1, RoundEndReason::Idle, 0)],
        "auto completion applies after the steered turn drains"
    );
}

#[test]
fn claude_timed_out_steer_blocks_round_and_keeps_late_next_turn_inside_it() {
    let mut machine = active_claude(CompletionPolicy::Auto);
    let actions = drive!(
        machine,
        machine.control(1, &follow("f", "late after timeout"))
    );
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Steer("late after timeout".into()));
    let timed = machine.timer(Timer::Response(op));
    let answer = reply(&timed, 1);
    assert_eq!(answer.outcome, ControlOutcome::Uncertain);
    assert_eq!(answer.reason, Some(ControlReason::NativeDeliveryUnknown));
    assert!(machine.pending_steers.contains(&op));

    let ended = machine.native(Native::Settled { interrupted: false });
    assert!(
        settles(&ended).is_empty(),
        "an uncertain timed-out Claude Steer keeps settlement blocked"
    );
    assert_eq!(machine.open_round(), Some(1));

    // The delayed queued acceptance proves the steer may still start the next native turn.
    let late = machine.native(ok(op));
    assert!(!late
        .iter()
        .any(|action| matches!(action, Action::Reply { call: 1, .. })));
    assert!(settles(&late).is_empty());
    assert_eq!(machine.open_round(), Some(1));
    assert!(machine.pending_steers.contains(&op));

    let started = machine.native(Native::TurnStarted);
    assert!(
        lifecycle_events(&started).is_empty(),
        "the queued continuation stays in the same open Round"
    );
    assert_eq!(machine.open_round(), Some(1));
    machine.native(Native::SteerConsumed { op });
    let done = machine.native(Native::Settled { interrupted: false });
    assert_eq!(settles(&done), vec![(1, RoundEndReason::Idle, 0)]);
}

#[test]
fn claude_timed_out_steer_rejection_releases_blocked_settlement() {
    let mut machine = active_claude(CompletionPolicy::Manual);
    let actions = drive!(machine, machine.control(1, &follow("f", "rejected late")));
    let (op, _) = commands(&actions)[0].clone();
    let _ = machine.timer(Timer::Response(op));
    assert!(settles(&machine.native(Native::Settled { interrupted: false })).is_empty());
    let rejected = machine.native(Native::Response {
        op,
        result: Err("not queued".into()),
    });
    assert_eq!(settles(&rejected), vec![(1, RoundEndReason::Idle, 0)]);
    assert!(!machine.pending_steers.contains(&op));
}

#[test]
fn pi_stale_cleanup_blocks_idle_until_clear_acknowledged() {
    let mut machine = started_policy(HarnessKind::Pi, CompletionPolicy::Manual);
    machine.native(Native::TurnStarted);
    let actions = drive!(machine, machine.control(1, &follow("f", "stale")));
    let (steer_op, _) = commands(&actions)[0].clone();
    let _ = machine.native(ok(steer_op));
    assert!(machine.pending_steers.contains(&steer_op));
    let ended = machine.native(Native::Settled { interrupted: false });
    assert!(settles(&ended).is_empty());
    let (cleanup_op, command) = commands(&ended)[0].clone();
    assert_eq!(command, Command::ClearQueue);
    assert!(machine.pending_steers.contains(&steer_op));
    assert!(!machine.is_usable_idle());
    let busy = machine.control(2, &follow("next", "must wait"));
    assert_eq!(reply(&busy, 2).outcome, ControlOutcome::Rejected);
    assert_eq!(reply(&busy, 2).reason, Some(ControlReason::ControlBusy));

    let cleared = machine.native(ok(cleanup_op));
    assert_eq!(settles(&cleared), vec![(1, RoundEndReason::Idle, 0)]);
    assert!(machine.pending_steers.is_empty());
    assert!(machine.is_usable_idle());
}

fn pending_pi_cleanup() -> (Machine, Op) {
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::TurnStarted);
    let actions = drive!(machine, machine.control(1, &follow("f", "stale")));
    let (steer_op, _) = commands(&actions)[0].clone();
    let _ = machine.native(ok(steer_op));
    let ended = machine.native(Native::Settled { interrupted: false });
    let (cleanup_op, command) = commands(&ended)[0].clone();
    assert_eq!(command, Command::ClearQueue);
    (machine, cleanup_op)
}

#[test]
fn pi_stale_cleanup_failure_keeps_control_unavailable_and_closes() {
    let (mut machine, cleanup_op) = pending_pi_cleanup();
    let failed = machine.native(Native::Response {
        op: cleanup_op,
        result: Err("clear failed".into()),
    });
    assert!(settles(&failed).is_empty());
    assert!(closes(&failed));
    assert!(has_close_grace(&failed));
    assert!(!machine.control_available());
    assert!(!machine.is_usable_idle());
    let next = machine.control(2, &follow("next", "must not run"));
    assert_eq!(reply(&next, 2).outcome, ControlOutcome::Rejected);
    assert_eq!(reply(&next, 2).reason, Some(ControlReason::Closing));
}

#[test]
fn pi_stale_cleanup_timeout_keeps_control_unavailable_and_closes() {
    let (mut machine, cleanup_op) = pending_pi_cleanup();
    let timed_out = machine.timer(Timer::Response(cleanup_op));
    assert!(settles(&timed_out).is_empty());
    assert!(closes(&timed_out));
    assert!(has_close_grace(&timed_out));
    assert!(!machine.control_available());
    assert!(!machine.is_usable_idle());
}

#[test]
fn pi_queue_empty_evidence_retires_stale_cleanup_before_ack() {
    let mut machine = started_policy(HarnessKind::Pi, CompletionPolicy::Manual);
    machine.native(Native::TurnStarted);
    let actions = drive!(machine, machine.control(1, &follow("f", "stale")));
    let (steer_op, _) = commands(&actions)[0].clone();
    let _ = machine.native(ok(steer_op));
    let ended = machine.native(Native::Settled { interrupted: false });
    let (cleanup_op, _) = commands(&ended)[0].clone();
    assert!(settles(&ended).is_empty());
    let empty = machine.native(Native::QueueChanged(0));
    assert_eq!(settles(&empty), vec![(1, RoundEndReason::Idle, 0)]);
    assert!(machine.pending_steers.is_empty());
    assert!(machine.is_usable_idle());
    // A delayed failure after explicit empty-queue evidence cannot undo the proof.
    let late = machine.native(Native::Response {
        op: cleanup_op,
        result: Err("late failure".into()),
    });
    assert!(settles(&late).is_empty());
    assert!(!closes(&late));
    assert!(machine.is_usable_idle());
}

#[test]
fn steer_rejection_and_timeout_are_explicit_and_never_replayed() {
    let mut codex = started(HarnessKind::Codex);
    codex.native(Native::TurnStarted);
    let actions = drive!(codex, codex.control(1, &follow("r", "x")));
    let (op, _) = commands(&actions)[0].clone();
    let rejected = codex.native(Native::Response {
        op,
        result: Err("no active turn".into()),
    });
    let answer = reply(&rejected, 1);
    assert_eq!(answer.outcome, ControlOutcome::Rejected);
    assert_eq!(answer.reason, Some(ControlReason::NativeRejected));
    assert!(!codex.pending_steers.contains(&op));
    assert!(settles(&rejected).is_empty());
    let settled = codex.native(Native::Settled { interrupted: false });
    assert_eq!(settles(&settled).len(), 1);

    let mut pi = started(HarnessKind::Pi);
    pi.native(Native::TurnStarted);
    let actions = drive!(pi, pi.control(2, &follow("t", "x")));
    let (op, _) = commands(&actions)[0].clone();
    let timed = pi.timer(Timer::Response(op));
    let answer = reply(&timed, 2);
    assert_eq!(answer.outcome, ControlOutcome::Uncertain);
    assert_eq!(answer.reason, Some(ControlReason::NativeDeliveryUnknown));
    let late = pi.native(ok(op));
    assert!(
        !late
            .iter()
            .any(|action| matches!(action, Action::Reply { call: 2, .. })),
        "a late response never replays an already-answered timeout"
    );
    assert!(pi.pending_steers.contains(&op));
    let _ = pi.native(Native::SteerConsumed { op });
    assert!(!pi.pending_steers.contains(&op));
}

#[test]
fn timed_out_steer_correlations_are_bounded_and_dropped_at_settlement() {
    let mut machine = started_policy(HarnessKind::Pi, CompletionPolicy::Manual);
    let window = STEER_CORRELATION_WINDOW as usize;
    let mut first_op = None;
    for index in 0..=window {
        let call = index as Call + 1;
        let actions = drive!(
            machine,
            machine.control(
                call,
                &follow(&format!("timed-out-{index}"), "still timed out")
            )
        );
        let (op, _) = commands(&actions)[0].clone();
        first_op.get_or_insert(op);
        let timed_out = machine.timer(Timer::Response(op));
        assert_eq!(reply(&timed_out, call).outcome, ControlOutcome::Uncertain);
    }
    let retained = |machine: &Machine| {
        machine
            .inflight
            .iter()
            .filter(|(_, flight)| {
                flight.timed_out && matches!(flight.purpose, Purpose::Steer { .. })
            })
            .count()
    };
    assert_eq!(retained(&machine), window);
    assert!(
        !machine.inflight.contains_key(&first_op.unwrap()),
        "the oldest expired Steer correlation is evicted"
    );

    machine.native(Native::Settled { interrupted: false });
    assert_eq!(
        retained(&machine),
        0,
        "settlement drops all timed-out Steers"
    );
}

#[test]
fn claude_timed_out_steers_are_bounded_and_expired_entries_do_not_block_settlement() {
    let mut machine = active_claude(CompletionPolicy::Manual);
    assert_eq!(machine.open_round(), Some(1));

    let window = STEER_CORRELATION_WINDOW as usize;
    let mut steers = Vec::with_capacity(window + 1);
    for index in 0..=window {
        let call = index as Call + 1;
        let actions = drive!(
            machine,
            machine.control(call, &follow(&format!("claude-timeout-{index}"), "queued"))
        );
        let (op, command) = commands(&actions)[0].clone();
        assert_eq!(command, Command::Steer("queued".into()));
        let timed_out = machine.timer(Timer::Response(op));
        assert_eq!(reply(&timed_out, call).outcome, ControlOutcome::Uncertain);
        steers.push(op);
    }

    assert_eq!(machine.pending_steers.len(), window);
    assert!(!machine.pending_steers.contains(&steers[0]));
    assert!(!machine.inflight.contains_key(&steers[0]));
    assert!(machine.pending_steers.contains(&steers[1]));

    let settled = machine.native(Native::Settled { interrupted: false });
    assert!(
        settles(&settled).is_empty(),
        "recent queued Steers still gate Claude settlement"
    );
    assert_eq!(machine.open_round(), Some(1));

    for op in &steers[1..window] {
        let cleared = machine.native(Native::SteerCancelled { op: *op });
        assert!(
            settles(&cleared).is_empty(),
            "the Round stays open until every recent pending Steer resolves"
        );
    }
    let cleared = machine.native(Native::SteerCancelled { op: steers[window] });
    assert_eq!(settles(&cleared), vec![(1, RoundEndReason::Idle, 0)]);
    assert!(machine.pending_steers.is_empty());
    assert_eq!(machine.open_round(), None);
}

#[test]
fn claude_timed_out_steer_outside_the_window_is_never_left_pending() {
    let mut machine = active_claude(CompletionPolicy::Manual);

    let actions = drive!(
        machine,
        machine.control(1, &follow("claude-old-steer", "old"))
    );
    let (old_op, _) = commands(&actions)[0].clone();
    let window = STEER_CORRELATION_WINDOW as usize;
    let mut newer = Vec::with_capacity(window);
    for index in 0..window {
        let call = index as Call + 2;
        let actions = drive!(
            machine,
            machine.control(call, &follow(&format!("claude-new-steer-{index}"), "new"))
        );
        let (op, _) = commands(&actions)[0].clone();
        newer.push(op);
    }
    assert_eq!(machine.next_op, old_op + STEER_CORRELATION_WINDOW);

    let timed_out = machine.timer(Timer::Response(old_op));
    assert_eq!(reply(&timed_out, 1).outcome, ControlOutcome::Uncertain);
    assert!(
        !machine.pending_steers.contains(&old_op),
        "an already-evicted Steer must not be re-added to the settlement gate"
    );
    assert!(!machine.inflight.contains_key(&old_op));
    assert!(newer.iter().all(|op| machine.inflight.contains_key(op)));
}

#[test]
fn a_pi_follow_up_is_answered_from_the_harness_response() {
    let mut machine = started(HarnessKind::Pi);
    let actions = drive!(machine, machine.control(1, &follow("f", "turn left")));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Steer("turn left".into()));
    let answer = reply(&machine.native(ok(op)), 1);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    let actions = drive!(machine, machine.control(2, &follow("f2", "again")));
    let (op, _) = commands(&actions)[0].clone();
    let rejected = machine.native(Native::Response {
        op,
        result: Err("no active turn".into()),
    });
    assert_eq!(reply(&rejected, 2).outcome, ControlOutcome::Rejected);
    assert_eq!(
        reply(&rejected, 2).reason,
        Some(ControlReason::NativeRejected)
    );
}

#[test]
fn native_refusal_does_not_start_a_synthetic_turn() {
    let mut machine = started(HarnessKind::Pi);
    let actions = drive!(machine, machine.control(1, &follow("f", "more")));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Steer("more".into()));
    let settled = machine.native(Native::Settled { interrupted: false });
    assert!(!closes(&settled), "an in-flight follow-up defers closing");
    let refused = drive!(
        machine,
        machine.native(Native::Response {
            op,
            result: Err("idle".into()),
        }),
    );
    assert_eq!(reply(&refused, 1).outcome, ControlOutcome::Rejected);
    assert!(commands(&refused).is_empty());
}

#[test]
fn pi_queue_belongs_to_the_native_process() {
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::QueueChanged(1));
    assert!(!closes(
        &machine.native(Native::Settled { interrupted: false })
    ));
    let busy = machine.control(1, &follow("f", "later"));
    assert_eq!(reply(&busy, 1).reason, Some(ControlReason::ControlBusy));
    assert!(commands(&busy).is_empty());
    machine.native(Native::TurnStarted);
    machine.native(Native::QueueChanged(0));
    assert!(closes(
        &machine.native(Native::Settled { interrupted: false })
    ));
}

#[test]
fn an_empty_append_is_unsupported_and_never_reaches_the_harness() {
    let mut machine = started(HarnessKind::Pi);
    let blank = machine.control(1, &append("b", "  "));
    assert_eq!(reply(&blank, 1).outcome, ControlOutcome::Unsupported);
    assert!(commands(&blank).is_empty());
}

#[test]
fn request_ids_are_fingerprinted_before_any_native_write() {
    let mut machine = started(HarnessKind::Pi);
    let first = drive!(machine, machine.control(1, &follow("id", "a")));
    assert_eq!(commands(&first).len(), 1);
    let in_flight = machine.control(2, &follow("id", "a"));
    assert_eq!(reply(&in_flight, 2).outcome, ControlOutcome::Uncertain);
    assert_eq!(
        reply(&in_flight, 2).reason,
        Some(ControlReason::RequestInFlight)
    );
    assert!(commands(&in_flight).is_empty());
    let reused = machine.control(3, &follow("id", "b"));
    assert_eq!(
        reply(&reused, 3).reason,
        Some(ControlReason::RequestIdReused)
    );
    let answered = machine.native(ok(commands(&first)[0].0));
    let repeat = machine.control(4, &follow("id", "a"));
    assert_eq!(reply(&repeat, 4), reply(&answered, 1));
    assert!(commands(&repeat).is_empty(), "never applied twice");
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
fn an_interrupt_waits_for_the_native_terminal_observation() {
    let mut machine = started(HarnessKind::Codex);
    machine.native(Native::TurnStarted);
    // The native interrupt command is issued; success is not the command write.
    let actions = drive!(machine, machine.control(1, &interrupt("pause")));
    assert_eq!(commands(&actions)[0].1, Command::Interrupt);
    assert!(!actions
        .iter()
        .any(|action| matches!(action, Action::Reply { call: 1, .. })));
    // The explicit native interrupted terminal event settles the Round as interrupted
    // and releases the accepted answer with the interrupted Round number.
    let settled = machine.native(Native::Settled { interrupted: true });
    assert_eq!(settles(&settled), vec![(1, RoundEndReason::Interrupted, 0)]);
    let answer = reply(&settled, 1);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert_eq!(answer.round_number, Some(1));
    assert!(!closes(&settled), "interrupt never enters the close path");
    assert!(!has_close_grace(&settled));
    assert!(
        machine.control_available(),
        "the live Session stays idle and usable"
    );
}

#[test]
fn interrupt_ack_without_terminal_still_times_out() {
    for kind in [HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = if kind == HarnessKind::Claude {
            active_claude(CompletionPolicy::Manual)
        } else {
            started(kind)
        };
        let actions = drive!(machine, machine.control(1, &interrupt("pause")));
        let op = commands(&actions)[0].0;
        machine.native(ok(op));
        let expired = machine.timer(Timer::Response(op));
        assert_eq!(reply(&expired, 1).outcome, ControlOutcome::Uncertain);
        assert!(machine.pending_interrupt.is_none());
        assert_eq!(closes(&expired), kind == HarnessKind::Claude);
    }
}

#[test]
fn claude_interrupt_is_capability_gated_and_session_preserving() {
    let mut machine = started(HarnessKind::Claude);
    let missing = machine.control(1, &interrupt("p0"));
    assert_eq!(reply(&missing, 1).outcome, ControlOutcome::Unsupported);
    assert_eq!(reply(&missing, 1).reason, Some(ControlReason::NotSupported));
    assert!(commands(&missing).is_empty());
    assert!(!missing.contains(&Action::Terminate));

    let _ = machine.native(Native::Capabilities {
        steer: true,
        interrupt: true,
    });
    machine.native(Native::TurnStarted);
    let actions = drive!(machine, machine.control(2, &interrupt("pause")));
    assert_eq!(commands(&actions)[0].1, Command::Interrupt);
    assert!(!actions.contains(&Action::Terminate));
    // The receipt acknowledges the command, not the interrupted terminal state.
    let op = commands(&actions)[0].0;
    let receipt = machine.native(ok(op));
    assert!(!receipt
        .iter()
        .any(|action| matches!(action, Action::Reply { call: 2, .. })));
    assert!(settles(&receipt).is_empty());
    let settled = machine.native(Native::Settled { interrupted: true });
    let answer = reply(&settled, 2);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert_eq!(answer.round_number, Some(1));
    assert_eq!(settles(&settled), vec![(1, RoundEndReason::Interrupted, 0)]);
    assert!(!closes(&settled));
    assert!(machine.control_available(), "the live session stays idle");
    assert!(machine
        .native(Native::Settled { interrupted: true })
        .is_empty());
    assert!(machine.timer(Timer::Response(op)).is_empty());
    assert!(machine.control_available());
    // A later Idle Append starts the next Round in the same Session.
    let next = drive!(machine, machine.control(3, &follow("next", "continue")));
    assert!(commands(&next)
        .iter()
        .any(|(_, command)| matches!(command, Command::Prompt(_))));
}

#[test]
fn claude_interrupt_receipt_cancels_queued_steers() {
    let mut machine = active_claude(CompletionPolicy::Auto);
    let actions = drive!(machine, machine.control(1, &follow("f", "queued")));
    let (steer_op, _) = commands(&actions)[0].clone();
    let accepted = machine.native(ok(steer_op));
    assert_eq!(reply(&accepted, 1).outcome, ControlOutcome::Accepted);
    assert!(machine.pending_steers.contains(&steer_op));
    let pause = drive!(machine, machine.control(2, &interrupt("pause")));
    let (interrupt_op, _) = commands(&pause)[0].clone();
    let receipt = machine.native(Native::Response {
        op: interrupt_op,
        result: Ok(NativeReply::default()),
    });
    assert!(!receipt
        .iter()
        .any(|action| matches!(action, Action::Reply { call: 2, .. })));
    assert!(machine.pending_steers.contains(&steer_op));
    let cancelled = machine.native(Native::SteerCancelled { op: steer_op });
    assert!(!machine.pending_steers.contains(&steer_op));
    assert!(settles(&cancelled).is_empty());
    let settled = machine.native(Native::Settled { interrupted: true });
    assert_eq!(reply(&settled, 2).outcome, ControlOutcome::Accepted);
    assert_eq!(settles(&settled), vec![(1, RoundEndReason::Interrupted, 0)]);
}

#[test]
fn claude_unconfirmed_interrupt_receipt_blocks_interrupted_idle_and_next_append() {
    let mut machine = active_claude(CompletionPolicy::Auto);
    let actions = drive!(machine, machine.control(1, &follow("f", "queued")));
    let (steer_op, _) = commands(&actions)[0].clone();
    let accepted = machine.native(ok(steer_op));
    assert_eq!(reply(&accepted, 1).outcome, ControlOutcome::Accepted);
    assert!(machine.pending_steers.contains(&steer_op));

    let pause = drive!(machine, machine.control(2, &interrupt("pause")));
    let (interrupt_op, _) = commands(&pause)[0].clone();
    let failed = machine.native(Native::Response {
        op: interrupt_op,
        result: Err("interrupt receipt did not withdraw queued input".into()),
    });
    assert_eq!(reply(&failed, 2).outcome, ControlOutcome::Rejected);
    assert_eq!(
        reply(&failed, 2).reason,
        Some(ControlReason::NativeRejected)
    );
    assert!(
        machine.pending_steers.contains(&steer_op),
        "a rejected receipt must not drop pending native queued input"
    );
    assert!(closes(&failed), "receipt failure converges through Close");
    assert!(!machine.control_available());

    let aborted = machine.native(Native::Settled { interrupted: true });
    assert!(
        settles(&aborted).is_empty(),
        "an aborted result after an unconfirmed receipt cannot settle Interrupted Idle"
    );
    assert!(!machine.control_available());
    assert!(machine.pending_steers.contains(&steer_op));

    let next = machine.control(3, &follow("next", "must not run the old queue"));
    assert_eq!(reply(&next, 3).outcome, ControlOutcome::Rejected);
    assert_eq!(reply(&next, 3).reason, Some(ControlReason::Closing));
    assert!(commands(&next).is_empty());
}

#[test]
fn claude_failed_receipt_with_zero_pending_steers_still_blocks_idle_and_closes() {
    let mut machine = active_claude(CompletionPolicy::Auto);
    let pause = drive!(machine, machine.control(1, &interrupt("pause")));
    let (interrupt_op, _) = commands(&pause)[0].clone();
    let failed = machine.native(Native::Response {
        op: interrupt_op,
        result: Err("interrupt receipt is missing".into()),
    });
    assert_eq!(reply(&failed, 1).outcome, ControlOutcome::Rejected);
    assert_eq!(
        reply(&failed, 1).reason,
        Some(ControlReason::NativeRejected)
    );
    assert!(closes(&failed));
    assert!(has_close_grace(&failed));
    assert!(!machine.control_available());

    let aborted = machine.native(Native::Settled { interrupted: true });
    assert!(
        settles(&aborted).is_empty(),
        "a failed receipt with zero tracked steers still cannot release Interrupted Idle"
    );
    assert!(!machine.control_available());
    let next = machine.control(2, &follow("next", "must not run"));
    assert_eq!(reply(&next, 2).outcome, ControlOutcome::Rejected);
    assert_eq!(reply(&next, 2).reason, Some(ControlReason::Closing));
}

#[test]
fn claude_aborted_result_before_receipt_waits_for_receipt_confirmation() {
    let mut machine = active_claude(CompletionPolicy::Manual);
    let actions = drive!(machine, machine.control(1, &follow("f", "queued")));
    let (steer_op, _) = commands(&actions)[0].clone();
    let accepted = machine.native(ok(steer_op));
    assert_eq!(reply(&accepted, 1).outcome, ControlOutcome::Accepted);
    assert!(machine.pending_steers.contains(&steer_op));

    let pause = drive!(machine, machine.control(2, &interrupt("pause")));
    let (interrupt_op, _) = commands(&pause)[0].clone();
    let aborted = machine.native(Native::Settled { interrupted: true });
    assert!(
        settles(&aborted).is_empty(),
        "the aborted event alone does not confirm Claude Pause"
    );
    assert!(
        !aborted
            .iter()
            .any(|action| matches!(action, Action::Reply { call: 2, .. })),
        "the Pause answer waits for both receipt and aborted evidence"
    );
    assert!(machine.pending_interrupt.is_some());
    assert!(machine.pending_steers.contains(&steer_op));
    assert!(!machine.control_available());

    let receipt = machine.native(ok(interrupt_op));
    assert_eq!(reply(&receipt, 2).outcome, ControlOutcome::Accepted);
    assert_eq!(
        settles(&receipt),
        vec![(1, RoundEndReason::Interrupted, 0)],
        "receipt completes the interrupted settlement once both facts are present"
    );
    assert!(!machine.pending_steers.contains(&steer_op));
    assert!(machine.control_available(), "the live Session stays idle");
    assert!(!closes(&receipt));
}

#[test]
fn claude_aborted_steer_cancelled_then_receipt_settles_interrupted_once() {
    for policy in [CompletionPolicy::Auto, CompletionPolicy::Manual] {
        let mut machine = started_policy(HarnessKind::Claude, policy);
        let _ = machine.native(Native::Capabilities {
            steer: true,
            interrupt: true,
        });
        machine.native(Native::TurnStarted);
        let actions = drive!(machine, machine.control(1, &follow("f", "queued")));
        let (steer_op, _) = commands(&actions)[0].clone();
        let accepted = machine.native(ok(steer_op));
        assert_eq!(reply(&accepted, 1).outcome, ControlOutcome::Accepted);
        assert!(machine.pending_steers.contains(&steer_op));
        let pause = drive!(machine, machine.control(2, &interrupt("pause")));
        let (interrupt_op, _) = commands(&pause)[0].clone();

        // Actual Claude codec order for one receipt record: aborted result first, then
        // each cancelled queued steer, then the interrupt control_response.
        let aborted = machine.native(Native::Settled { interrupted: true });
        assert!(
            settles(&aborted).is_empty(),
            "{policy:?}: aborted waits for its required receipt"
        );
        let cancelled = machine.native(Native::SteerCancelled { op: steer_op });
        assert!(
            settles(&cancelled).is_empty(),
            "{policy:?}: cancelling the last queued steer while the receipt is pending must not emit ordinary settlement"
        );
        assert!(!closes(&cancelled), "{policy:?}: no close before receipt");
        assert!(!machine.pending_steers.contains(&steer_op));

        let receipt = machine.native(ok(interrupt_op));
        assert_eq!(
            settles(&receipt),
            vec![(1, RoundEndReason::Interrupted, 0)],
            "{policy:?}: exactly one interrupted settlement and no idle settlement"
        );
        assert_eq!(reply(&receipt, 2).outcome, ControlOutcome::Accepted);
        assert!(!closes(&receipt), "{policy:?}: interrupt never auto-closes");
        assert!(!has_close_grace(&receipt), "{policy:?}");
        assert!(
            machine.control_available(),
            "{policy:?}: the live Session stays idle"
        );
        assert!(machine.is_usable_idle(), "{policy:?}");
    }
}

#[test]
fn interrupt_on_usable_idle_is_an_idempotent_success() {
    let mut machine = idle_manual(HarnessKind::Pi);
    let actions = machine.control(1, &interrupt("pause"));
    assert_eq!(reply(&actions, 1).outcome, ControlOutcome::Accepted);
    assert!(commands(&actions).is_empty());
    assert!(lifecycle_events(&actions).is_empty());
}

#[test]
fn a_normal_turn_end_before_an_interrupt_is_never_relabelled() {
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::TurnStarted);
    let _ = drive!(machine, machine.control(1, &interrupt("pause")));
    let settled = machine.native(Native::Settled { interrupted: false });
    let outcome = reply(&settled, 1);
    assert_eq!(outcome.outcome, ControlOutcome::Rejected);
    assert_eq!(outcome.reason, Some(ControlReason::NoActiveTurn));
    let reasons: Vec<_> = settles(&settled)
        .into_iter()
        .map(|(_, reason, _)| reason)
        .collect();
    assert!(!reasons.contains(&RoundEndReason::Interrupted));
}

#[test]
fn an_auto_task_remains_live_after_an_interrupted_settlement_and_resumes() {
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::TurnStarted);
    let _ = drive!(machine, machine.control(1, &interrupt("pause")));
    let settled = machine.native(Native::Settled { interrupted: true });
    assert!(!closes(&settled), "an interrupted Auto Task stays idle");
    assert!(!has_close_grace(&settled));
    assert!(machine.control_available());
    // A subsequent Append starts a new Round in the same Session; normal auto behavior
    // resumes for that later Round.
    let appended = drive!(machine, machine.control(2, &follow("next", "continue")));
    let (op, command) = commands(&appended)[0].clone();
    assert_eq!(command, Command::Prompt("continue".into()));
    assert_eq!(
        reply(&machine.native(ok(op)), 2).outcome,
        ControlOutcome::Accepted
    );
    assert_eq!(machine.open_round(), Some(2));
    let done = machine.native(Native::Settled { interrupted: false });
    assert!(closes(&done), "ordinary auto settlement still closes");
}

// ---------------------------------------------------------------------------
// Rejections, timeouts and uncertain control.
// ---------------------------------------------------------------------------

/// A native prompt rejection that started no turn is not a completed turn: manual stays idle
/// and usable, auto still closes as before, and neither invents an accepted append.
#[test]
fn a_rejected_prompt_starts_no_turn_and_does_not_fabricate_settlement() {
    // First-prompt rejection under manual: the usable execution stays idle with no Round.
    let mut machine = Machine::new(HarnessKind::Pi.harness().profile, CompletionPolicy::Manual);
    let actions = drive!(machine, machine.start("startup".into()));
    let (op, _) = commands(&actions)[0].clone();
    let rejected = machine.native(Native::Response {
        op,
        result: Err("busy".into()),
    });
    assert!(!closes(&rejected));
    assert_eq!(
        lifecycle_events(&rejected),
        [LifecycleEvent::Rejected { request_id: None }]
    );
    assert!(machine.control_available());
    assert_eq!(machine.open_round(), None);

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
    assert!(machine.control_available());
    assert_eq!(
        lifecycle_events(&rejected),
        vec![LifecycleEvent::Rejected {
            request_id: Some("f".into())
        }],
        "a rejected input starts no Round and is reported as no-start"
    );

    // Auto still closes on the same rejection, preserving previous behavior.
    let mut auto = Machine::new(HarnessKind::Pi.harness().profile, CompletionPolicy::Auto);
    let actions = drive!(auto, auto.start("startup".into()));
    let (op, _) = commands(&actions)[0].clone();
    assert!(closes(&auto.native(Native::Response {
        op,
        result: Err("busy".into()),
    })));
}

/// A failed native write means the control pipe is gone. The execution must not remain
/// advertised as usable idle: it enters the ordinary bounded close path with no premature
/// exit, while the request is honestly answered `uncertain`.
#[test]
fn a_failed_write_ends_the_execution_instead_of_reporting_idle() {
    let mut machine = idle_manual(HarnessKind::Codex);
    let actions = drive!(machine, machine.control(2, &follow("g", "x")));
    let op = commands(&actions)[0].0;
    let answer = machine.written(op, Written::Failed);
    assert_eq!(reply(&answer, 2).outcome, ControlOutcome::Uncertain);
    assert_eq!(
        reply(&answer, 2).reason,
        Some(ControlReason::NativeDeliveryUnknown)
    );
    assert!(
        closes(&answer),
        "a broken control pipe closes the execution"
    );
    assert!(has_close_grace(&answer));
    assert!(!machine.control_available());
}

/// A codec `NoActiveTurn` refusal leaves the pipe intact, so it does not force closing.
#[test]
fn a_no_active_turn_refusal_does_not_close_the_pipe() {
    let mut machine = idle_manual(HarnessKind::Codex);
    let actions = drive!(machine, machine.control(2, &follow("g", "x")));
    let op = commands(&actions)[0].0;
    let written = machine.written(op, Written::NoActiveTurn);
    assert!(!closes(&written), "the channel stays open");
    assert_eq!(
        reply(&written, 2).outcome,
        ControlOutcome::Uncertain,
        "a codec refusal on intact control stays uncertain, not closing"
    );
    assert!(machine.control_available());
}

/// A lost native control channel (a failed reply or auxiliary write) ends an idle manual
/// execution through the ordinary close path instead of leaving it advertised as usable.
#[test]
fn a_lost_control_channel_closes_an_idle_manual_execution_without_settling_a_round() {
    let mut machine = idle_manual(HarnessKind::Claude);
    let actions = machine.control_lost();
    assert!(closes(&actions));
    assert!(has_close_grace(&actions));
    assert!(
        lifecycle_events(&actions).is_empty(),
        "uncertain termination is not an Idle boundary"
    );
    assert!(!machine.control_available());
    assert!(machine.control_lost().is_empty());
}

/// A round stays open through uncertain termination; the runtime settles it only once the
/// process group is proven gone.
#[test]
fn a_round_stays_open_through_an_uncertain_exit() {
    for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
        let mut machine = started_policy(kind, CompletionPolicy::Manual);
        if machine.open_round().is_none() {
            machine.native(Native::TurnStarted);
        }
        assert_eq!(machine.open_round(), Some(1), "{kind:?}");
        let actions = machine.exited();
        assert!(
            lifecycle_events(&actions).is_empty(),
            "{kind:?}: the runtime settles the open Round only once the group is proven gone"
        );
        assert_eq!(machine.open_round(), Some(1), "{kind:?}");
        assert!(!machine.control_available(), "{kind:?}");
    }
}

/// A handled idle input (a slash or extension command) starts no run, so it is a no-start.
#[test]
fn a_handled_idle_append_clears_the_turn_and_keeps_close_working() {
    let mut machine = idle_manual(HarnessKind::Pi);
    let actions = drive!(machine, machine.control(1, &follow("cmd", "/status")));
    let (op, _) = commands(&actions)[0].clone();
    let handled = machine.native(Native::Response {
        op,
        result: Ok(NativeReply { handled: true }),
    });
    assert_eq!(reply(&handled, 1).outcome, ControlOutcome::Accepted);
    assert_eq!(
        lifecycle_events(&handled),
        vec![LifecycleEvent::Rejected {
            request_id: Some("cmd".into())
        }],
        "a handled command leaves no Round"
    );
    assert_eq!(machine.open_round(), None);
    // Close drains a genuinely idle execution instead of waiting for a settlement.
    let closed = machine.control(2, &close("c"));
    assert_eq!(reply(&closed, 2).outcome, ControlOutcome::Accepted);
    assert!(closes(&closed));
}

/// A non-handled acceptance keeps the turn active as running until settlement.
#[test]
fn a_started_idle_append_stays_running_until_settlement() {
    let mut machine = idle_manual(HarnessKind::Pi);
    let actions = drive!(machine, machine.control(1, &follow("run", "work")));
    let (op, _) = commands(&actions)[0].clone();
    let accepted = machine.native(ok(op));
    assert_eq!(reply(&accepted, 1).outcome, ControlOutcome::Accepted);
    assert_eq!(machine.open_round(), Some(2));
    machine.native(Native::Settled { interrupted: false });
    assert_eq!(machine.open_round(), None);
}

/// A late native acknowledgment after the response timer already answered `uncertain` must
/// not erase evidence of a turn the Harness actually started.
#[test]
fn a_late_ack_after_timeout_does_not_erase_started_turn_evidence() {
    let (mut machine, op) = pending_codex_append();
    let timed_out = machine.timer(Timer::Response(op));
    assert_eq!(reply(&timed_out, 1).outcome, ControlOutcome::Uncertain);
    // The turn really started, then the late acceptance arrives.
    machine.native(Native::TurnStarted);
    assert_eq!(machine.open_round(), Some(2));
    let late = machine.native(ok(op));
    assert!(
        late.is_empty(),
        "a late response on an already-answered append reconciles nothing"
    );
    assert_eq!(
        machine.open_round(),
        Some(2),
        "the late ACK does not undo the started turn"
    );
    machine.native(Native::Settled { interrupted: false });
    assert_eq!(machine.open_round(), None);
}

/// A latched Close must not be undone by a late ACK for an append whose timer already fired.
#[test]
fn a_late_ack_does_not_disturb_a_latched_close() {
    let (mut machine, op) = pending_codex_append();
    machine.timer(Timer::Response(op));
    let close_actions = machine.control(2, &close("c"));
    assert_eq!(reply(&close_actions, 2).outcome, ControlOutcome::Accepted);
    let late = machine.native(ok(op));
    assert!(commands(&late).is_empty());
    assert!(!machine.control_available());
}

/// A missing ACK is uncertainty, not settlement: a timed-out idle Append whose turn may
/// still start stays active, is never reported as usable idle, and a latched Close drains
/// only once native evidence (settlement) or a definitive late no-run reconciles it.
#[test]
fn a_timed_out_append_is_uncertain_and_keeps_the_turn_owned() {
    let (mut machine, op) = pending_codex_append();
    let timed_out = machine.timer(Timer::Response(op));
    assert_eq!(reply(&timed_out, 1).outcome, ControlOutcome::Uncertain);
    assert!(machine.optimistic_prompt_taken());
    assert_eq!(machine.open_round(), None, "uncertainty opens no Round");
    // A Close latches but must not close stdin while the native turn may still be running.
    let closed = machine.control(2, &close("c"));
    assert_eq!(reply(&closed, 2).outcome, ControlOutcome::Accepted);
    assert!(!closes(&closed), "no EOF while the turn may be active");
    // The turn really ran and settles: only then does the latched Close drain.
    machine.native(Native::TurnStarted);
    let closing = machine.native(Native::Settled { interrupted: false });
    assert!(closes(&closing));
    assert_eq!(
        lifecycle_events(&closing),
        vec![LifecycleEvent::Settle {
            round_number: 2,
            reason: RoundEndReason::Closed,
        }]
    );
}

/// A turn observed before its ACK times out is genuinely running: the timeout must not
/// clear it, and an Append/Close arriving afterwards must not overlap it.
#[test]
fn a_start_before_the_ack_timeout_keeps_the_running_turn() {
    let (mut machine, op) = pending_codex_append();
    machine.native(Native::TurnStarted);
    let timed_out = machine.timer(Timer::Response(op));
    assert_eq!(reply(&timed_out, 1).outcome, ControlOutcome::Uncertain);
    assert_eq!(machine.open_round(), Some(2));
    // Codex steers the active turn through turn/steer with the active turn id.
    let later = drive!(machine, machine.control(2, &follow("b", "more")));
    let (steer_op, command) = commands(&later)[0].clone();
    assert_eq!(command, Command::Steer("more".into()));
    let accepted = machine.native(ok(steer_op));
    assert_eq!(reply(&accepted, 2).outcome, ControlOutcome::Accepted);
    let _ = machine.native(Native::SteerConsumed { op: steer_op });
    let closed = machine.control(3, &close("c"));
    assert!(!closes(&closed));
    assert!(closes(
        &machine.native(Native::Settled { interrupted: false })
    ));
}

/// Close latched before the ACK timeout is released by a definitive late rejection: the
/// prompt never ran, so the latched Close drains instead of waiting forever.
#[test]
fn a_late_rejection_after_close_and_timeout_drains_the_latched_close() {
    let (mut machine, op) = pending_codex_append();
    machine.timer(Timer::Response(op));
    let closed = machine.control(2, &close("c"));
    assert_eq!(reply(&closed, 2).outcome, ControlOutcome::Accepted);
    assert!(!closes(&closed), "still uncertain while the turn may run");
    // The late, definitive answer says the prompt started no turn.
    let late = machine.native(Native::Response {
        op,
        result: Err("no free turn".into()),
    });
    assert!(
        closes(&late),
        "a definitive no-run releases the optimistic turn and drains the Close"
    );
    assert!(!machine.control_available());
    assert!(settles(&late).is_empty(), "a no-run never settles a Round");
    assert!(
        lifecycle_events(&late).is_empty(),
        "a Close already latched: a late no-run does not report a return to idle"
    );
}

/// A late `handled` disposition (a command that ran without a run) also releases the
/// optimistic turn and lets the latched Close drain.
#[test]
fn a_late_handled_response_after_close_and_timeout_drains_the_latched_close() {
    let mut machine = idle_manual(HarnessKind::Pi);
    let actions = drive!(machine, machine.control(1, &follow("a", "/status")));
    let op = commands(&actions)[0].0;
    machine.timer(Timer::Response(op));
    let closed = machine.control(2, &close("c"));
    assert!(!closes(&closed));
    let late = machine.native(Native::Response {
        op,
        result: Ok(NativeReply { handled: true }),
    });
    assert!(closes(&late), "a handled no-run drains the Close");
}

/// An older response for an earlier prompt must not clear the state of a newer turn.
#[test]
fn an_older_response_never_clears_a_newer_turn() {
    let mut machine = idle_manual(HarnessKind::Pi);
    let first = drive!(machine, machine.control(1, &follow("a", "one")));
    let first_op = commands(&first)[0].0;
    // Settlement precedes the ACK, then a new prompt starts the next turn.
    machine.native(Native::TurnStarted);
    machine.native(Native::Settled { interrupted: false });
    let second = drive!(machine, machine.control(2, &follow("b", "two")));
    let _second_op = commands(&second)[0].0;
    machine.native(Native::TurnStarted);
    // The stale rejection for the first prompt arrives while the second turn runs.
    let stale = machine.native(Native::Response {
        op: first_op,
        result: Err("too late".into()),
    });
    assert!(
        !stale.contains(&Action::CloseStdin) && commands(&stale).is_empty(),
        "the stale response starts and ends nothing"
    );
    assert_eq!(machine.open_round(), Some(3), "the newer turn is untouched");
    // Its own settlement still ends the newer turn normally, without closing under manual.
    let settled = machine.native(Native::Settled { interrupted: false });
    assert!(
        !closes(&settled),
        "manual settlement idles, it does not close"
    );
    assert_eq!(machine.open_round(), None);
}

/// A settlement that arrives before the append's acknowledgment is authoritative: the late
/// ACK reconciles only its own prompt and starts no spurious new turn.
#[test]
fn a_settlement_before_the_ack_keeps_the_execution_idle() {
    let (mut machine, op) = pending_codex_append();
    // Native turn record order can put settlement ahead of the correlated acceptance reply.
    machine.native(Native::TurnStarted);
    machine.native(Native::Settled { interrupted: false });
    assert_eq!(machine.open_round(), None);
    let late = machine.native(ok(op));
    assert!(
        commands(&late).is_empty(),
        "the late ACK starts no new turn"
    );
    assert_eq!(reply(&late, 1).outcome, ControlOutcome::Accepted);
    // Close still drains a genuinely idle execution.
    let closed = machine.control(2, &close("c"));
    assert_eq!(reply(&closed, 2).outcome, ControlOutcome::Accepted);
    assert!(closes(&closed));
}

/// An idle Append whose ACK never arrives, with no whole-execution timeout, is bounded: the
/// reconcile timer ends it through the ordinary close path instead of holding it forever.
#[test]
fn an_ack_timeout_with_no_native_evidence_is_bounded_by_reconciliation() {
    let (mut machine, op) = pending_codex_append();
    let timed_out = machine.timer(Timer::Response(op));
    assert_eq!(reply(&timed_out, 1).outcome, ControlOutcome::Uncertain);
    assert!(
        has_reconcile(&timed_out, op),
        "the unresolved prompt arms its reconciliation bound"
    );
    assert!(machine.optimistic_prompt_taken());
    let reconciled = machine.timer(Timer::Reconcile(op));
    assert!(
        closes(&reconciled),
        "the reconcile bound enters the close path"
    );
    assert!(has_close_grace(&reconciled));
    assert!(
        lifecycle_events(&reconciled).is_empty(),
        "the unresolved bound manufactures no Idle boundary"
    );
    assert_eq!(machine.timer(Timer::CloseGrace), vec![Action::Terminate]);
}

/// A latched Close converges even when the ACK never arrives: the reconciliation bound ends
/// the unresolved execution through the same drain/close rules.
#[test]
fn a_close_latched_on_an_unresolved_prompt_converges_without_a_task_timeout() {
    let mut machine = idle_manual(HarnessKind::Pi);
    let actions = drive!(machine, machine.control(1, &follow("a", "work")));
    let op = commands(&actions)[0].0;
    machine.timer(Timer::Response(op));
    let closed = machine.control(2, &close("c"));
    assert_eq!(reply(&closed, 2).outcome, ControlOutcome::Accepted);
    assert!(
        !closes(&closed),
        "the unresolved turn is not closed prematurely"
    );
    assert!(closes(&machine.timer(Timer::Reconcile(op))));
    assert_eq!(machine.timer(Timer::CloseGrace), vec![Action::Terminate]);
}

/// A late definitive rejection or handled-no-run reconciles the prompt before the bound, so
/// a manual execution returns to usable idle and never terminates.
#[test]
fn a_late_definitive_response_reconciles_before_the_reconcile_bound() {
    for handled in [false, true] {
        let mut machine = idle_manual(HarnessKind::Pi);
        let actions = drive!(machine, machine.control(1, &follow("a", "work")));
        let op = commands(&actions)[0].0;
        machine.timer(Timer::Response(op));
        let late = machine.native(Native::Response {
            op,
            result: if handled {
                Ok(NativeReply { handled: true })
            } else {
                Err("no free turn".into())
            },
        });
        assert!(
            !closes(&late),
            "{handled}: a definitive no-run does not close"
        );
        let idle = machine.timer(Timer::Reconcile(op));
        assert!(
            idle.is_empty(),
            "{handled}: ownership was reconciled, so the bound is inert"
        );
        assert!(machine.control_available());
    }
}

/// A valid late start record reconciles the prompt; the reconcile bound is then inert and
/// the genuinely running turn settles normally instead of being terminated as unresolved.
#[test]
fn a_late_start_before_the_reconcile_bound_preserves_the_running_turn() {
    let (mut machine, op) = pending_codex_append();
    machine.timer(Timer::Response(op));
    machine.native(Native::TurnStarted);
    assert!(
        machine.timer(Timer::Reconcile(op)).is_empty(),
        "native start evidence reconciles the prompt before the bound"
    );
    let settled = machine.native(Native::Settled { interrupted: false });
    assert!(!closes(&settled), "the settled manual execution idles");
    assert_eq!(machine.open_round(), None);
}

/// A delayed ACK alone is not settlement: it is native acceptance evidence that opens the
/// anticipated Round, and only that Round's own settlement ends it.
#[test]
fn a_delayed_ack_does_not_settle_an_unreconciled_turn() {
    let mut machine = idle_manual(HarnessKind::Pi);
    let actions = drive!(machine, machine.control(1, &follow("a", "work")));
    let op = commands(&actions)[0].0;
    machine.timer(Timer::Response(op));
    let late_ack = machine.native(ok(op));
    assert!(commands(&late_ack).is_empty() && !closes(&late_ack));
    assert!(settles(&late_ack).is_empty(), "an ACK is not settlement");
    assert_eq!(machine.open_round(), Some(2), "acceptance opens the Round");
    assert!(machine.timer(Timer::Reconcile(op)).is_empty());
    assert!(!closes(
        &machine.native(Native::Settled { interrupted: false })
    ));
    assert_eq!(machine.open_round(), None);
}

// ---------------------------------------------------------------------------
// afterRound compare-and-act guard.
// ---------------------------------------------------------------------------

#[test]
fn an_after_round_guard_matches_the_running_round() {
    let mut machine = started_policy(HarnessKind::Pi, CompletionPolicy::Manual);
    let mut request = follow("g", "into round 1");
    request.after_round = Some(1);
    let actions = drive!(machine, machine.control(1, &request));
    let (op, _) = commands(&actions)[0].clone();
    let answered = machine.native(ok(op));
    assert_eq!(reply(&answered, 1).outcome, ControlOutcome::Accepted);
    assert_eq!(reply(&answered, 1).round_number, Some(1));
    assert!(!reply(&answered, 1).starts_round);

    let mut wrong = follow("h", "mismatch");
    wrong.after_round = Some(9);
    let rejected = machine.control(2, &wrong);
    assert_eq!(reply(&rejected, 2).outcome, ControlOutcome::Rejected);
    assert_eq!(
        reply(&rejected, 2).reason,
        Some(ControlReason::RoundMismatch)
    );
    assert!(commands(&rejected).is_empty());
}

#[test]
fn an_after_round_guard_on_live_idle_names_the_settled_round() {
    let mut machine = idle_manual(HarnessKind::Pi);
    assert_eq!(machine.open_round(), None);
    // The execution is genuinely usable idle and the guard names the Round just settled.
    let mut request = follow("g", "next round");
    request.after_round = Some(1);
    let actions = drive!(machine, machine.control(1, &request));
    let (op, _) = commands(&actions)[0].clone();
    let answered = machine.native(ok(op));
    assert_eq!(reply(&answered, 1).outcome, ControlOutcome::Accepted);
    assert_eq!(reply(&answered, 1).round_number, Some(2));
    assert!(reply(&answered, 1).starts_round);
}

#[test]
fn an_after_round_guard_never_satisfies_a_stale_idle() {
    // The driver rejects a guard that names an older Round than the one the execution would
    // actually begin next: a stale prior idle never satisfies waiting.
    let mut machine = idle_manual(HarnessKind::Pi);
    let mut stale = follow("g", "late");
    stale.after_round = Some(0);
    let rejected = machine.control(1, &stale);
    assert_eq!(reply(&rejected, 1).outcome, ControlOutcome::Rejected);
    assert_eq!(
        reply(&rejected, 1).reason,
        Some(ControlReason::RoundMismatch)
    );
    assert!(commands(&rejected).is_empty());
    // A guard into a non-usable execution is likewise rejected.
    let mut closing = idle_manual(HarnessKind::Pi);
    closing.control(1, &close("c"));
    let mut after = follow("g", "closed");
    after.after_round = Some(1);
    let rejected = closing.control(2, &after);
    assert_eq!(
        reply(&rejected, 2).reason,
        Some(ControlReason::Closing),
        "a closed execution rejects before the guard is even considered"
    );
}

#[test]
fn delayed_native_records_cannot_reopen_an_idle_task() {
    let mut machine = idle_manual(HarnessKind::Claude);
    for event in [
        Native::TurnStarted,
        Native::Observed,
        Native::Settled { interrupted: false },
    ] {
        assert!(lifecycle_events(&machine.native(event)).is_empty());
    }
    assert!(machine.is_usable_idle());
    assert_eq!(machine.open_round(), None);
}

#[test]
fn late_clear_queue_reply_never_issues_abort_after_timeout_or_settlement() {
    // Pi: pause issues clear_queue; its response times out and the interrupt answers
    // uncertain. A late response must not issue abort for that stale interrupt.
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::TurnStarted);
    let actions = drive!(machine, machine.control(1, &interrupt("pause")));
    let (clear_op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::ClearQueue);
    let timed_out = machine.timer(Timer::Response(clear_op));
    assert_eq!(reply(&timed_out, 1).outcome, ControlOutcome::Uncertain);
    let late = machine.native(Native::Response {
        op: clear_op,
        result: Ok(NativeReply::default()),
    });
    assert!(
        !commands(&late)
            .iter()
            .any(|(_, command)| *command == Command::Interrupt),
        "a late clear_queue reply must not abort: {late:?}"
    );
}

#[test]
fn clear_queue_rejection_rejects_interrupt_without_abort() {
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::TurnStarted);
    let actions = drive!(machine, machine.control(1, &interrupt("pause")));
    let (clear_op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::ClearQueue);
    let rejected = machine.native(Native::Response {
        op: clear_op,
        result: Err("clear failed".into()),
    });
    assert!(commands(&rejected).is_empty());
    let answer = reply(&rejected, 1);
    assert_eq!(answer.outcome, ControlOutcome::Rejected);
    assert_eq!(answer.reason, Some(ControlReason::NativeRejected));
}

#[test]
fn a_close_accepted_while_an_interrupted_turn_is_finishing_enters_closing() {
    let mut machine = Machine::new(HarnessKind::Codex.harness().profile, CompletionPolicy::Auto);
    let actions = drive!(machine, machine.start("startup".into()));
    let (op, _) = commands(&actions)[0].clone();
    let _ = machine.native(ok(op));
    machine.native(Native::TurnStarted);
    let _ = drive!(machine, machine.control(1, &interrupt("pause")));
    // The turn takes longer than the interrupt bound; the interrupt answers uncertain.
    let closed = drive!(machine, machine.control(2, &close("shutdown")));
    assert_eq!(reply(&closed, 2).outcome, ControlOutcome::Accepted);
    assert!(!closes(&closed), "the turn is still active while draining");
    let settled = machine.native(Native::Settled { interrupted: true });
    assert_eq!(settles(&settled), vec![(1, RoundEndReason::Interrupted, 0)]);
    assert!(
        closes(&settled),
        "latched Close starts closing after the turn ends"
    );
    assert!(has_close_grace(&settled));
}

#[test]
fn a_close_after_an_interrupted_settlement_still_drains_queued_work() {
    let mut machine = started_policy(HarnessKind::Pi, CompletionPolicy::Manual);
    machine.native(Native::TurnStarted);
    // Pi withdraws its native queue before aborting, then the abort is observed.
    let pause = drive!(machine, machine.control(1, &interrupt("pause")));
    let (clear_op, command) = commands(&pause)[0].clone();
    assert_eq!(command, Command::ClearQueue);
    let _ = drive!(machine, machine.native(ok(clear_op)));
    // A queued follow-up becomes observable while the interrupted turn is finishing;
    // an explicit Close is accepted but must not close the pipe over that accepted work.
    machine.native(Native::QueueChanged(1));
    let closed = drive!(machine, machine.control(2, &close("shutdown")));
    assert_eq!(reply(&closed, 2).outcome, ControlOutcome::Accepted);
    assert!(!closes(&closed), "the turn is still active while draining");
    let settled = machine.native(Native::Settled { interrupted: true });
    assert_eq!(settles(&settled), vec![(1, RoundEndReason::Interrupted, 0)]);
    assert!(
        !closes(&settled),
        "an interrupted settlement must not bypass the queued-work drain check"
    );
    let drained = machine.native(Native::QueueChanged(0));
    assert!(
        closes(&drained),
        "the latched Close closes once the native queue drains"
    );
    assert!(has_close_grace(&drained));
}

#[test]
fn a_rejected_append_does_not_auto_close_an_interrupted_auto_task() {
    let mut machine = started(HarnessKind::Pi);
    machine.native(Native::TurnStarted);
    let _ = drive!(machine, machine.control(1, &interrupt("pause")));
    let settled = machine.native(Native::Settled { interrupted: true });
    assert!(!closes(&settled));
    // A rejected idle Append (handled disposition) must leave the Auto Task live idle with
    // no Close, until an explicit Append, Close, or Cancel.
    let appended = drive!(machine, machine.control(2, &follow("bad", "/unknown")));
    let (op, _) = commands(&appended)[0].clone();
    let handled = machine.native(Native::Response {
        op,
        result: Ok(NativeReply { handled: true }),
    });
    assert_eq!(reply(&handled, 2).outcome, ControlOutcome::Accepted);
    assert!(
        !closes(&handled),
        "auto must stay idle after interrupted settlement"
    );
    assert!(machine.control_available());
}

// ---------------------------------------------------------------------------
// Deliverable checkpoint settlement (#354/#336): foreground completion plus no
// explicitly tracked active child agent. Ordinary background work is not gated.
// ---------------------------------------------------------------------------

#[test]
fn active_foreground_turn_prevents_settlement() {
    for kind in [HarnessKind::Pi, HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = started_policy(kind, CompletionPolicy::Manual);
        if kind == HarnessKind::Claude {
            let _ = machine.native(Native::Capabilities {
                steer: true,
                interrupt: true,
            });
        }
        machine.native(Native::TurnStarted);
        let actions = machine.native(children(0));
        assert!(settles(&actions).is_empty(), "{kind:?}");
        assert_eq!(machine.open_round(), Some(1), "{kind:?}");
        assert!(!machine.is_usable_idle(), "{kind:?}");
    }
}

#[test]
fn completed_foreground_with_active_child_waits_until_child_is_terminal() {
    for kind in [HarnessKind::Claude, HarnessKind::Codex] {
        let mut machine = started_policy(kind, CompletionPolicy::Manual);
        if kind == HarnessKind::Claude {
            let _ = machine.native(Native::Capabilities {
                steer: true,
                interrupt: true,
            });
        }
        machine.native(Native::TurnStarted);
        machine.native(Native::Note {
            text: Some("PARENT".into()),
            usage: None,
        });
        machine.native(children(1));
        let parent_done = machine.native(Native::Settled { interrupted: false });
        assert!(
            settles(&parent_done).is_empty(),
            "{kind:?}: completed foreground cannot settle with an active child"
        );
        assert!(!closes(&parent_done), "{kind:?}");
        assert_eq!(machine.open_round(), Some(1));
        assert!(!machine.is_usable_idle());

        let child_done = machine.native(children(0));
        assert_eq!(
            settles(&child_done),
            vec![(1, RoundEndReason::Idle, 0)],
            "{kind:?}: terminal child drains the same Round"
        );
        assert_eq!(machine.open_round(), None);
        assert!(machine.is_usable_idle());
        assert!(child_done.iter().any(|action| matches!(
            action,
            Action::RoundFacts {
                text: Some(text),
                usage: None
            } if text == "PARENT"
        )));
    }
}

#[test]
fn auto_settlement_closes_after_the_last_child_becomes_terminal() {
    let mut machine = started(HarnessKind::Codex);
    machine.native(Native::TurnStarted);
    machine.native(children(1));
    let parent_done = machine.native(Native::Settled { interrupted: false });
    assert!(settles(&parent_done).is_empty());
    assert!(!closes(&parent_done));
    assert_eq!(machine.open_round(), Some(1));

    let child_done = machine.native(children(0));
    assert_eq!(settles(&child_done), vec![(1, RoundEndReason::Idle, 0)]);
    assert!(closes(&child_done));
    assert_eq!(machine.open_round(), None);
}

#[test]
fn foreground_completion_settles_without_any_child_check_for_pi() {
    let mut machine = started_policy(HarnessKind::Pi, CompletionPolicy::Manual);
    let actions = machine.native(Native::Settled { interrupted: false });
    assert_eq!(
        settles(&actions),
        vec![(1, RoundEndReason::Idle, 0)],
        "Pi requires no background or child gate"
    );
    assert!(machine.is_usable_idle());
}

#[test]
fn settled_round_is_final_and_late_child_events_cannot_mutate_it() {
    let mut machine = active_claude(CompletionPolicy::Manual);
    machine.native(Native::Note {
        text: Some("ROUND ONE".into()),
        usage: None,
    });
    let settled = machine.native(Native::Settled { interrupted: false });
    assert_eq!(settles(&settled), vec![(1, RoundEndReason::Idle, 0)]);

    for late in [
        children(1),
        children(0),
        Native::Settled { interrupted: false },
    ] {
        let actions = machine.native(late);
        assert!(lifecycle_events(&actions).is_empty());
        assert!(actions
            .iter()
            .all(|action| !matches!(action, Action::RoundFacts { .. })));
    }
    assert_eq!(machine.open_round(), None);
    assert!(machine.is_usable_idle());

    // A real foreground turn from an explicit idle Append belongs to a new Round.
    let appended = drive!(
        machine,
        machine.control(1, &follow("round-two", "continue"))
    );
    let (_op, command) = commands(&appended)[0].clone();
    assert_eq!(command, Command::Prompt("continue".into()));
    let started = machine.native(Native::TurnStarted);
    assert_eq!(
        lifecycle_events(&started),
        vec![LifecycleEvent::Begin {
            round_number: 2,
            request_id: Some("round-two".into()),
        }]
    );
    assert_eq!(machine.open_round(), Some(2));
}

#[test]
fn close_keeps_its_independent_contract_while_a_child_is_active() {
    for kind in [HarnessKind::Claude, HarnessKind::Codex] {
        // An active foreground turn still drains before Close settles closed, but the
        // tracked child does not hold the execution open.
        let mut active = started_policy(kind, CompletionPolicy::Manual);
        if kind == HarnessKind::Claude {
            let _ = active.native(Native::Capabilities {
                steer: true,
                interrupt: true,
            });
        }
        active.native(Native::TurnStarted);
        active.native(children(1));
        let close_actions = active.control(1, &close("close-active"));
        assert_eq!(reply(&close_actions, 1).outcome, ControlOutcome::Accepted);
        assert!(
            !closes(&close_actions),
            "{kind:?}: active turn still drains"
        );
        let settled = active.native(Native::Settled { interrupted: false });
        assert_eq!(
            settles(&settled),
            vec![(1, RoundEndReason::Closed, 0)],
            "{kind:?}: Close settles closed without waiting for the active child"
        );
        assert!(closes(&settled));
        assert!(has_close_grace(&settled));
        assert_eq!(active.open_round(), None);

        // With the foreground turn already complete, a latched Close settles closed
        // immediately even though the explicit child is still active.
        let mut idle = started_policy(kind, CompletionPolicy::Manual);
        if kind == HarnessKind::Claude {
            let _ = idle.native(Native::Capabilities {
                steer: true,
                interrupt: true,
            });
        }
        idle.native(Native::TurnStarted);
        idle.native(children(1));
        let parent_done = idle.native(Native::Settled { interrupted: false });
        assert!(settles(&parent_done).is_empty());
        let close_actions = idle.control(1, &close("close-idle"));
        assert_eq!(reply(&close_actions, 1).outcome, ControlOutcome::Accepted);
        assert_eq!(
            settles(&close_actions),
            vec![(1, RoundEndReason::Closed, 0)],
            "{kind:?}: Close does not become a child-drain barrier"
        );
        assert!(closes(&close_actions));
        assert!(has_close_grace(&close_actions));
        assert_eq!(idle.open_round(), None);
    }
}

#[test]
fn interrupt_keeps_its_existing_contract_while_a_child_is_active() {
    let mut machine = started_policy(HarnessKind::Codex, CompletionPolicy::Manual);
    machine.native(Native::TurnStarted);
    machine.native(children(1));
    let pause = drive!(machine, machine.control(1, &interrupt("pause")));
    let (op, command) = commands(&pause)[0].clone();
    assert_eq!(command, Command::Interrupt);
    let settled = machine.native(Native::Settled { interrupted: true });
    assert_eq!(
        settles(&settled),
        vec![(1, RoundEndReason::Interrupted, 0)],
        "Interrupt settles independently rather than waiting for child drain"
    );
    let answer = reply(&settled, 1);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert!(!closes(&settled));
    assert_eq!(machine.open_round(), None);
    assert!(machine.is_usable_idle());
    let _ = op;
}

// ---------------------------------------------------------------------------
// ACP staged session/load acknowledgement (idle Append delivery boundary).
// ---------------------------------------------------------------------------

#[test]
fn acp_staged_load_defers_idle_append_ack_until_the_prompt_write() {
    let mut machine = idle_manual(HarnessKind::Acp);
    let actions = machine.control(1, &follow("a", "second"));
    let (op, command) = commands(&actions)[0].clone();
    assert_eq!(command, Command::Prompt("second".into()));
    let staged = machine.written(op, Written::Staged);
    assert!(
        !staged
            .iter()
            .any(|action| matches!(action, Action::Reply { call: 1, .. })),
        "the staged load write must not acknowledge the Append: {staged:?}"
    );
    assert!(staged.iter().any(|action| matches!(
        action,
        Action::Arm {
            timer: Timer::Staged(armed),
            after,
        } if *armed == op && *after == STAGED_LOAD_BOUND
    )));
    let delivered = machine.written(op, Written::Ok);
    let answer = reply(&delivered, 1);
    assert_eq!(answer.outcome, ControlOutcome::Accepted);
    assert_eq!(answer.round_number, Some(2));
    assert!(answer.starts_round);
    assert_eq!(
        machine.open_round(),
        None,
        "delivery is not execution evidence"
    );
    let timed = machine.timer(Timer::Staged(op));
    assert!(
        timed.is_empty(),
        "a stale staged timer cannot disturb the delivered prompt"
    );
}

#[test]
fn acp_staged_load_rejection_and_timeout_are_never_accepted() {
    let mut machine = idle_manual(HarnessKind::Acp);
    let actions = machine.control(1, &follow("a", "second"));
    let (op, _) = commands(&actions)[0].clone();
    let _ = machine.written(op, Written::Staged);
    let rejected = machine.native(Native::Response {
        op,
        result: Err("load refused".into()),
    });
    let answer = reply(&rejected, 1);
    assert_eq!(answer.outcome, ControlOutcome::Rejected);
    assert_eq!(answer.reason, Some(ControlReason::NativeRejected));
    assert_eq!(machine.open_round(), None);
    assert!(machine.control_available());

    let actions = machine.control(2, &follow("b", "third"));
    let (op, _) = commands(&actions)[0].clone();
    let _ = machine.written(op, Written::Staged);
    let timed_out = machine.timer(Timer::Staged(op));
    let answer = reply(&timed_out, 2);
    assert_eq!(answer.outcome, ControlOutcome::Uncertain);
    assert_eq!(answer.reason, Some(ControlReason::NativeDeliveryUnknown));
    // A late real start record still belongs to this accepted work and settles normally.
    let started = machine.native(Native::TurnStarted);
    assert_eq!(machine.open_round(), Some(2));
    assert!(settles(&started).is_empty());
    let settled = machine.native(Native::Settled { interrupted: false });
    assert_eq!(settles(&settled), vec![(2, RoundEndReason::Idle, 0)]);

    let actions = machine.control(3, &follow("c", "fourth"));
    let (op, _) = commands(&actions)[0].clone();
    let _ = machine.written(op, Written::Staged);
    let failed = machine.written(op, Written::Failed);
    let answer = reply(&failed, 3);
    assert_eq!(answer.outcome, ControlOutcome::Uncertain);
    assert_eq!(answer.reason, Some(ControlReason::NativeDeliveryUnknown));
}

#[test]
fn a_late_staged_write_cannot_ack_twice_or_reopen_after_exit() {
    let mut machine = idle_manual(HarnessKind::Acp);
    let request = append("late", "next");
    let start = machine.control(1, &request);
    let op = commands(&start)[0].0;
    machine.written(op, Written::Staged);
    let timeout = machine.timer(Timer::Staged(op));
    let uncertain = reply(&timeout, 1);
    assert_eq!(uncertain.outcome, ControlOutcome::Uncertain);
    assert!(has_reconcile(&timeout, op));
    let late = machine.written(op, Written::Ok);
    assert!(!late
        .iter()
        .any(|action| matches!(action, Action::Reply { .. })));
    let duplicate = machine.control(2, &request);
    assert_eq!(reply(&duplicate, 2), uncertain);
    assert!(commands(&duplicate).is_empty());
    assert!(lifecycle_events(&machine.exited()).is_empty());
    assert!(machine.timer(Timer::Reconcile(op)).is_empty());
    assert!(machine.native(Native::TurnStarted).is_empty());
    assert!(machine
        .native(Native::Settled { interrupted: true })
        .is_empty());
    assert!(!machine.control_available());
    assert_eq!(machine.open_round(), None);
}
