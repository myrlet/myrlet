use super::*;
use crate::harness::codec::RecoveryCheckpoint;

#[test]
fn managed_child_thread_keeps_background_pending_without_polluting_parent() {
    let mut codec = opened();
    assert!(decode(
        &mut codec,
        r#"{"method":"item/started","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"inProgress","senderThreadId":"th1","receiverThreadIds":[],"agentsStates":{}}}}"#
    )
    .events
    .is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"pendingInit","message":null}}}}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    // Parent ends first while the managed child keeps running.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#
        )
        .events,
        vec![Native::Settled { interrupted: false }]
    );
    // Child turn messages and usage never become parent Round facts.
    assert!(decode(
        &mut codec,
        r#"{"method":"item/completed","params":{"threadId":"child1","turnId":"ct1","item":{"type":"agentMessage","text":"CHILD ONLY"}}}"#
    )
    .events
    .is_empty());
    assert!(decode(
        &mut codec,
        r#"{"method":"thread/tokenUsage/updated","params":{"threadId":"child1","turnId":"ct1","tokenUsage":{"last":{"inputTokens":9,"outputTokens":4}}}}"#
    )
    .events
    .is_empty());
    // The child completion drains the pending set; the parent is not woken.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"child1","turn":{"id":"ct1","status":"completed"}}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
}

#[test]
fn unmanaged_or_failed_child_threads_are_handled_explicitly() {
    let mut codec = opened();
    // An unrelated thread is never tracked.
    assert!(decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"stranger","turn":{"id":"x","status":"completed"}}}"#
    )
    .events
    .is_empty());
    // A failed child turn still drains its managed background entry.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c2","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child2"],"agentsStates":{"child2":{"status":"running","message":null}}}}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"child2","turn":{"id":"ct2","status":"failed"}}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
    // A terminal agentsStates update is also conclusive.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c3","type":"collabAgentToolCall","tool":"resumeAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child3"],"agentsStates":{"child3":{"status":"running","message":null}}}}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c4","type":"collabAgentToolCall","tool":"closeAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child3"],"agentsStates":{"child3":{"status":"completed","message":null}}}}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
}
#[test]
fn terminal_child_is_not_revived_by_stale_running_agents_states() {
    let mut codec = opened();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    // Terminal evidence for the child is monotonic.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"child1","turn":{"id":"ct1","status":"completed"}}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
    for stale in [
        r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c2","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
        r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c3","type":"collabAgentToolCall","tool":"closeAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child1"],"agentsStates":{"child1":{"status":"running","message":null}}}}}"#,
    ] {
        assert!(
            decode(&mut codec, stale).events.is_empty(),
            "stale running state must not revive a terminal child: {stale}"
        );
    }
    // New explicit parent/child work is still tracked normally.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"id":"c4","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th1","receiverThreadIds":["child2"],"agentsStates":{"child2":{"status":"running","message":null}}}}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
}

fn sync_children(codec: &mut Codec, ids: &[String], status: &str) -> Vec<Native> {
    let states = ids
        .iter()
        .map(|id| (id.clone(), json!({"status": status, "message": null})))
        .collect::<serde_json::Map<_, _>>();
    codec
        .decode(&json!({
            "method": "item/completed",
            "params": {
                "threadId": "th1",
                "turnId": "tu1",
                "item": {
                    "id": "collab",
                    "type": "collabAgentToolCall",
                    "tool": "spawnAgent",
                    "status": "completed",
                    "senderThreadId": "th1",
                    "receiverThreadIds": ids,
                    "agentsStates": states,
                }
            }
        }))
        .events
}

fn complete_child(codec: &mut Codec, id: &str) -> Vec<Native> {
    codec
        .decode(&json!({
            "method": "turn/completed",
            "params": {
                "threadId": id,
                "turn": {"id": "ct1", "status": "completed"}
            }
        }))
        .events
}

#[test]
fn child_budget_pins_pending_children_and_fails_closed_when_over_budget() {
    let mut codec = opened();
    let pending = (0..MAX_MANAGED_CHILDREN)
        .map(|index| format!("child-{index:03}"))
        .collect::<Vec<_>>();

    assert_eq!(
        sync_children(&mut codec, &pending, "running").last(),
        Some(&Native::ChildAgentsChanged {
            active: MAX_MANAGED_CHILDREN
        })
    );
    assert_eq!(codec.managed_children.len(), MAX_MANAGED_CHILDREN);
    assert_eq!(codec.pending_children.len(), MAX_MANAGED_CHILDREN);

    // The over-budget child is not retained while every slot is pinned by a pending child,
    // but the Round gate stays closed instead of forgetting that child.
    let over_budget = "overflow-child".to_owned();
    assert_eq!(
        sync_children(&mut codec, std::slice::from_ref(&over_budget), "running"),
        vec![Native::ChildAgentsChanged {
            active: MAX_MANAGED_CHILDREN
        }]
    );
    assert!(!codec.managed_children.contains(&over_budget));
    assert!(codec.children_overflowed);
    assert_eq!(codec.managed_children.len(), MAX_MANAGED_CHILDREN);

    for child in &pending {
        complete_child(&mut codec, child);
    }
    assert!(codec.pending_children.is_empty());
    assert_eq!(
        codec.pending_child_count(),
        1,
        "an over-budget child keeps the current Round gated"
    );

    // Once pending children drain, a fresh child can evict a non-pending entry.
    let fresh = "fresh-child".to_owned();
    assert_eq!(
        sync_children(&mut codec, std::slice::from_ref(&fresh), "running"),
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    assert!(codec.managed_children.contains(&fresh));
    assert_eq!(codec.managed_children.len(), MAX_MANAGED_CHILDREN);
    assert_eq!(codec.terminal_children.len(), MAX_MANAGED_CHILDREN - 1);

    codec.begin_round();
    assert!(codec.pending_children.is_empty());
    assert!(!codec.children_overflowed);
}

#[test]
fn oversized_child_ids_are_refused_and_fail_the_round_gate_closed() {
    let mut codec = opened();
    let oversized = "x".repeat(MAX_CHILD_ID_BYTES + 1);
    assert_eq!(
        sync_children(&mut codec, std::slice::from_ref(&oversized), "running"),
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    assert!(codec.managed_children.is_empty());
    assert!(codec.children_overflowed);

    codec.begin_round();
    let at_limit = "y".repeat(MAX_CHILD_ID_BYTES);
    assert!(
        sync_children(&mut codec, std::slice::from_ref(&at_limit), "running")
            .contains(&Native::ChildAgentsChanged { active: 1 })
    );
    assert!(codec.managed_children.contains(&at_limit));
    assert!(!codec.children_overflowed);
}

#[test]
fn recovery_state_preserves_the_bounded_child_sets_and_overflow_gate() {
    let mut codec = opened();
    let pending = (0..MAX_MANAGED_CHILDREN)
        .map(|index| format!("child-{index:03}"))
        .collect::<Vec<_>>();
    sync_children(&mut codec, &pending, "running");
    sync_children(&mut codec, &["overflow".to_owned()], "running");

    let state = codec.recovery_state();
    assert_eq!(state.managed_children.len(), MAX_MANAGED_CHILDREN);
    assert_eq!(state.pending_children.len(), MAX_MANAGED_CHILDREN);
    assert!(state.children_overflowed);

    let restored = Codec::from_recovery(state);
    assert_eq!(restored.managed_children.len(), MAX_MANAGED_CHILDREN);
    assert_eq!(restored.pending_children.len(), MAX_MANAGED_CHILDREN);
    assert!(restored.children_overflowed);
    assert_eq!(restored.pending_child_count(), MAX_MANAGED_CHILDREN);
}

fn restored_child_codec(
    managed: Vec<String>,
    pending: Vec<String>,
    terminal: Vec<String>,
) -> Codec {
    let mut state = serde_json::to_value(opened().recovery_state()).unwrap();
    state["managedChildren"] = json!(managed);
    state["pendingChildren"] = json!(pending);
    state["terminalChildren"] = json!(terminal);
    state["childrenOverflowed"] = json!(false);
    let state = serde_json::from_value(state).unwrap();
    Codec::from_recovery(state)
}

#[test]
fn recovery_rebounds_oversized_child_sets_and_sets_the_overflow_gate() {
    let ids = (0..MAX_MANAGED_CHILDREN + 4)
        .map(|index| format!("child-{index:03}"))
        .collect::<Vec<_>>();
    let restored = restored_child_codec(
        ids.clone(),
        ids[..MAX_MANAGED_CHILDREN + 2].to_vec(),
        ids[..MAX_MANAGED_CHILDREN].to_vec(),
    );

    assert_eq!(restored.managed_children.len(), MAX_MANAGED_CHILDREN);
    assert_eq!(restored.pending_children.len(), MAX_MANAGED_CHILDREN);
    assert!(
        restored.terminal_children.is_empty(),
        "pending ids cannot also remain terminal after recovery"
    );
    assert!(restored.children_overflowed);
    assert_eq!(restored.pending_child_count(), MAX_MANAGED_CHILDREN);
}

#[test]
fn recovery_discards_oversized_and_unmanaged_child_ids() {
    let oversized = "x".repeat(MAX_CHILD_ID_BYTES + 1);
    let unicode_at_limit = "é".repeat(MAX_CHILD_ID_BYTES / 2);
    let restored = restored_child_codec(
        vec!["known".into(), oversized.clone(), unicode_at_limit.clone()],
        vec![oversized.clone(), "unknown".into()],
        vec![oversized, "unknown".into(), "known".into()],
    );

    assert!(restored.managed_children.contains("known"));
    assert!(restored.managed_children.contains(&unicode_at_limit));
    assert_eq!(restored.managed_children.len(), 2);
    assert!(restored.pending_children.is_empty());
    assert_eq!(
        restored.terminal_children,
        HashSet::from(["known".to_owned()])
    );
    assert!(restored.children_overflowed);
}

#[test]
fn child_budget_evicts_terminal_ids_before_pending_and_accepts_duplicates() {
    let mut codec = opened();
    let pending = (0..40)
        .map(|index| format!("pending-{index:03}"))
        .collect::<Vec<_>>();
    let terminal = (40..MAX_MANAGED_CHILDREN)
        .map(|index| format!("terminal-{index:03}"))
        .collect::<Vec<_>>();
    assert_eq!(
        sync_children(&mut codec, &pending, "running"),
        vec![Native::ChildAgentsChanged { active: 40 }]
    );
    assert_eq!(
        sync_children(&mut codec, &terminal, "completed"),
        vec![Native::ChildAgentsChanged { active: 40 }]
    );
    assert_eq!(codec.managed_children.len(), MAX_MANAGED_CHILDREN);
    assert_eq!(codec.pending_children.len(), 40);
    assert_eq!(codec.terminal_children.len(), MAX_MANAGED_CHILDREN - 40);

    assert_eq!(
        sync_children(&mut codec, &pending[..1], "running"),
        vec![Native::ChildAgentsChanged { active: 40 }]
    );
    assert_eq!(codec.terminal_children.len(), MAX_MANAGED_CHILDREN - 40);
    assert!(!codec.children_overflowed);

    let fresh = "fresh-child".to_owned();
    assert_eq!(
        sync_children(&mut codec, std::slice::from_ref(&fresh), "running"),
        vec![Native::ChildAgentsChanged { active: 41 }]
    );
    assert!(codec.pending_children.contains(&fresh));
    assert_eq!(codec.pending_children.len(), 41);
    assert_eq!(codec.terminal_children.len(), MAX_MANAGED_CHILDREN - 41);
    assert_eq!(codec.managed_children.len(), MAX_MANAGED_CHILDREN);
    assert!(!codec.children_overflowed);

    assert_eq!(
        sync_children(&mut codec, &[String::new()], "running"),
        vec![Native::ChildAgentsChanged { active: 41 }]
    );
    assert!(codec.children_overflowed);
    assert_eq!(codec.managed_children.len(), MAX_MANAGED_CHILDREN);
}

#[test]
fn recovery_checkpoint_round_boundary_resets_the_round_child_gate() {
    let mut codec = opened();
    let pending = (0..MAX_MANAGED_CHILDREN)
        .map(|index| format!("child-{index:03}"))
        .collect::<Vec<_>>();
    sync_children(&mut codec, &pending, "running");
    sync_children(&mut codec, &["overflow".to_owned()], "running");
    assert!(codec.children_overflowed);

    let checkpoint = RecoveryCheckpoint::capture(
        4096,
        Some((true, true)),
        &crate::harness::codec::Codec::Codex(codec),
    );
    let mut replay = checkpoint.into_recovery();
    replay.begin_round(true);
    let crate::harness::codec::Codec::Codex(mut restored) =
        replay.into_codec().expect("opened Codex checkpoint")
    else {
        panic!("the checkpoint must restore the Codex codec");
    };

    let fresh = "fresh-child".to_owned();
    assert_eq!(
        sync_children(&mut restored, std::slice::from_ref(&fresh), "running"),
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    assert!(restored.pending_children.contains(&fresh));
    assert_eq!(restored.pending_children.len(), 1);
    assert_eq!(restored.managed_children.len(), MAX_MANAGED_CHILDREN);
    assert!(!restored.children_overflowed);
}
