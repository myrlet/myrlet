use super::*;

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
