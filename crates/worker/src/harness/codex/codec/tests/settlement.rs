use super::*;
use crate::harness::state::{Action, Machine};
use protocol::LifecycleEvent;

fn manual_session() -> (Codec, Machine) {
    use crate::harness::HarnessKind;
    use protocol::CompletionPolicy;

    let codec = opened();
    let mut machine = Machine::new(
        HarnessKind::Codex.harness().profile,
        CompletionPolicy::Manual,
    );
    let _ = machine.start("startup".into());
    (codec, machine)
}

// Always drive the full batch, even if an earlier event has already settled the Round.
fn apply_and_check_settlement(machine: &mut Machine, events: Vec<Native>) -> bool {
    let mut settled = false;
    for event in events {
        for action in machine.native(event) {
            if matches!(
                action,
                Action::Lifecycle {
                    event: LifecycleEvent::Settle { .. },
                    ..
                }
            ) {
                settled = true;
            }
        }
    }
    settled
}

fn second_round_after_interrupt(spawn_frame: &str, prompt: &str) -> (Codec, Machine) {
    use protocol::{ControlOperation, TaskControlPayload, TaskId};

    let (mut codec, mut machine) = manual_session();

    // Round 1 starts and spawns a child that remains active.
    for raw in [
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1","status":"inProgress"}}}"#,
        spawn_frame,
    ] {
        for event in decode(&mut codec, raw).events {
            let _ = machine.native(event);
        }
    }
    assert_eq!(machine.open_round(), Some(1));

    // The interrupt clears the Machine's per-Round count while the Codec keeps the
    // child's identity and membership until the next Round-starting prompt.
    let interrupt = TaskControlPayload {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        request_id: "interrupt-round-1".into(),
        operation: ControlOperation::Interrupt,
        message: None,
        after_round: None,
    };
    let _ = machine.control(1, &interrupt);
    let aborted = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"interrupted"}}}"#,
    );
    assert_eq!(aborted.events, vec![Native::Settled { interrupted: true }]);
    for event in aborted.events {
        let _ = machine.native(event);
    }
    assert_eq!(machine.open_round(), None);

    // Round 2 appends into the same live Session and starts a fresh parent turn.
    let append = TaskControlPayload {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        request_id: "append-round-2".into(),
        operation: ControlOperation::Append,
        message: Some(prompt.into()),
        after_round: Some(1),
    };
    let _ = machine.control(2, &append);
    assert!(
        codec.encode(3, &Command::Prompt(prompt.into())).is_some(),
        "the idle Append frames a new turn/start prompt"
    );
    for event in decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu2","status":"inProgress"}}}"#,
    )
    .events
    {
        let _ = machine.native(event);
    }
    assert_eq!(machine.open_round(), Some(2));
    (codec, machine)
}

#[test]
fn resumed_child_reopens_terminal_state_and_blocks_parent_settlement() {
    let (mut codec, mut machine) = manual_session();

    // Parent turn starts, spawns an explicit managed child, and the child finishes while
    // the parent turn is still active.
    for raw in [
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1","status":"inProgress"}}}"#,
        r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
        r#"{"method":"turn/completed","params":{"threadId":"child1","turn":{"id":"ct1","status":"completed"}}}"#,
    ] {
        let events = decode(&mut codec, raw).events;
        for event in events {
            let _ = machine.native(event);
        }
    }
    assert_eq!(machine.open_round(), Some(1));

    // The parent explicitly resumes the same managed child thread through resumeAgent.
    let resumed = decode(
        &mut codec,
        r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c2","type":"collabAgentToolCall","tool":"resumeAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
    );
    assert_eq!(
        resumed.events,
        vec![Native::ChildAgentsChanged { active: 1 }],
        "a fresh resumeAgent item reopens the child instead of being suppressed as stale"
    );
    for event in resumed.events {
        let _ = machine.native(event);
    }

    // The parent foreground turn finishes before the resumed child. The Round must stay
    // open until the resumed child reaches terminal state.
    let parent_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#,
    );
    assert_eq!(
        parent_done.events,
        vec![Native::Settled { interrupted: false }]
    );
    let settled = apply_and_check_settlement(&mut machine, parent_done.events);
    assert!(!settled, "resumed child must keep the parent Round open");
    assert_eq!(machine.open_round(), Some(1));

    // The resumed child starts and later completes its fresh turn.
    for event in decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"child1","turn":{"id":"ct2","status":"inProgress"}}}"#,
    )
    .events
    {
        let _ = machine.native(event);
    }
    let child_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"child1","turn":{"id":"ct2","status":"completed"}}}"#,
    );
    assert_eq!(
        child_done.events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
    for event in child_done.events {
        let _ = machine.native(event);
    }
    assert_eq!(machine.open_round(), None);
    assert!(machine.control_available());
}

#[test]
fn pending_child_resyncs_to_next_round_after_interrupt_and_send_input() {
    let (mut codec, mut machine) = second_round_after_interrupt(
        r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
        "send input to child",
    );

    // sendInput targets child1 and re-associates it with the new Round. The absolute
    // active count must be emitted for Round 2.
    let send_input = decode(
        &mut codec,
        r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu2","item":{"id":"c2","type":"collabAgentToolCall","tool":"sendInput","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
    );
    assert_eq!(
        send_input.events,
        vec![Native::ChildAgentsChanged { active: 1 }],
        "fresh child collaboration evidence resynchronizes the new Round's absolute count"
    );
    for event in send_input.events {
        let _ = machine.native(event);
    }

    // The Round 2 parent foreground turn finishes before the reused child. The Round
    // must remain open until that child becomes terminal.
    let parent_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu2","status":"completed"}}}"#,
    );
    assert_eq!(
        parent_done.events,
        vec![Native::Settled { interrupted: false }]
    );
    let settled = apply_and_check_settlement(&mut machine, parent_done.events);
    assert!(!settled, "reused child must keep Round 2 open");
    assert_eq!(machine.open_round(), Some(2));

    // The child later completes, allowing Round 2 to settle normally.
    let child_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"child1","turn":{"id":"ct1","status":"completed"}}}"#,
    );
    assert_eq!(
        child_done.events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
    for event in child_done.events {
        let _ = machine.native(event);
    }
    assert_eq!(machine.open_round(), None);
}

#[test]
fn previous_round_child_does_not_block_next_round_settlement() {
    let (mut codec, mut machine) = second_round_after_interrupt(
        r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["childA"],"agentsStates":{"childA":{"status":"running","message":null}}}}}"#,
        "start another child",
    );

    // childB belongs to Round 2; childA remains alive from Round 1 and is not counted.
    let spawn_b = decode(
        &mut codec,
        r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu2","item":{"id":"c2","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["childB"],"agentsStates":{"childB":{"status":"running","message":null}}}}}"#,
    );
    assert_eq!(
        spawn_b.events,
        vec![Native::ChildAgentsChanged { active: 1 }],
        "Round 1's live child must not be included in Round 2's count"
    );
    for event in spawn_b.events {
        let _ = machine.native(event);
    }

    // The Round 2 foreground turn ends, but childB keeps the Round open.
    let parent_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu2","status":"completed"}}}"#,
    );
    assert_eq!(
        parent_done.events,
        vec![Native::Settled { interrupted: false }]
    );
    let settled = apply_and_check_settlement(&mut machine, parent_done.events);
    assert!(!settled, "Round 2's own child must still gate settlement");
    assert_eq!(machine.open_round(), Some(2));

    // childB completes before childA; Round 2 settles without waiting for Round 1's child.
    let child_b_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"childB","turn":{"id":"ctB","status":"completed"}}}"#,
    );
    assert_eq!(
        child_b_done.events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
    let mut round_two_settled = false;
    for event in child_b_done.events {
        for action in machine.native(event) {
            if matches!(
                action,
                Action::Lifecycle {
                    event: LifecycleEvent::Settle {
                        round_number: 2,
                        ..
                    },
                    ..
                }
            ) {
                round_two_settled = true;
            }
        }
    }
    assert!(
        round_two_settled,
        "Round 2 must settle when childB finishes even while childA is still alive"
    );
    assert_eq!(machine.open_round(), None);

    // childA's later completion is terminal bookkeeping only; the settled Round stays final.
    let child_a_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"childA","turn":{"id":"ctA","status":"completed"}}}"#,
    );
    assert_eq!(
        child_a_done.events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
    for event in child_a_done.events {
        let _ = machine.native(event);
    }
    assert_eq!(machine.open_round(), None);
}

#[test]
fn second_parent_turn_in_one_open_round_keeps_pending_children() {
    let (mut codec, mut machine) = manual_session();

    // Round 1: the parent starts and spawns childA and childB.
    for raw in [
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1","status":"inProgress"}}}"#,
        r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["childA","childB"],"agentsStates":{"childA":{"status":"running","message":null},"childB":{"status":"running","message":null}}}}}"#,
    ] {
        for event in decode(&mut codec, raw).events {
            let _ = machine.native(event);
        }
    }
    assert_eq!(machine.open_round(), Some(1));

    // Parent T1 completes normally, but both children keep the Round open.
    let parent_one_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#,
    );
    assert_eq!(
        parent_one_done.events,
        vec![Native::Settled { interrupted: false }]
    );
    let settled = apply_and_check_settlement(&mut machine, parent_one_done.events);
    assert!(!settled, "active children keep Round 1 open after T1");
    assert_eq!(machine.open_round(), Some(1));

    // A second parent turn starts inside the same open Round, without an outbound Prompt
    // (for example a child sends input to the inactive parent thread).
    for event in decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu2","status":"inProgress"}}}"#,
    )
    .events
    {
        let _ = machine.native(event);
    }
    assert_eq!(machine.open_round(), Some(1));

    // childA completes while childB is still running: the count must remain one.
    let child_a_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"childA","turn":{"id":"ctA","status":"completed"}}}"#,
    );
    assert_eq!(
        child_a_done.events,
        vec![Native::ChildAgentsChanged { active: 1 }],
        "T2 inside the same Round must not drop childB from the pending count"
    );
    for event in child_a_done.events {
        let _ = machine.native(event);
    }

    // T2 completing still waits for childB; the Round must not settle early.
    let parent_two_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu2","status":"completed"}}}"#,
    );
    assert_eq!(
        parent_two_done.events,
        vec![Native::Settled { interrupted: false }]
    );
    let settled = apply_and_check_settlement(&mut machine, parent_two_done.events);
    assert!(!settled, "childB still gates Round 1 settlement after T2");
    assert_eq!(machine.open_round(), Some(1));

    // childB drains last, then the single open Round settles once.
    let child_b_done = decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"childB","turn":{"id":"ctB","status":"completed"}}}"#,
    );
    assert_eq!(
        child_b_done.events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
    let mut round_one_settled = false;
    for event in child_b_done.events {
        for action in machine.native(event) {
            if matches!(
                action,
                Action::Lifecycle {
                    event: LifecycleEvent::Settle {
                        round_number: 1,
                        ..
                    },
                    ..
                }
            ) {
                round_one_settled = true;
            }
        }
    }
    assert!(
        round_one_settled,
        "Round 1 settles only after childB drains"
    );
    assert_eq!(machine.open_round(), None);
}
