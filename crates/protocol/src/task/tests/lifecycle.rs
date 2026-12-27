use super::*;

#[test]
fn statuses_and_transitions_follow_the_contract() {
    let json = serde_json::to_string(&TaskStatus::Running).unwrap();
    assert_eq!(json, "\"running\"");
    assert_eq!(TaskStatus::Draft.as_str(), "draft");
    assert_eq!(TaskStatus::Held.as_str(), "held");
    assert_eq!(TaskStatus::Queued.as_str(), "queued");
    assert_eq!(TaskStatus::Starting.as_str(), "starting");
    assert_eq!(TaskStatus::Running.as_str(), "running");
    assert_eq!(TaskStatus::Idle.as_str(), "idle");
    assert_eq!(TaskStatus::Closing.as_str(), "closing");
    assert_eq!(TaskStatus::Finished.as_str(), "finished");
    assert_eq!(TaskStatus::Failed.as_str(), "failed");
    assert_eq!(TaskStatus::Cancelled.as_str(), "cancelled");
    assert!(TaskStatus::Finished.is_terminal());
    assert!(TaskStatus::Failed.is_terminal());
    assert!(TaskStatus::Cancelled.is_terminal());
    assert!(!TaskStatus::Draft.is_terminal());
    assert!(!TaskStatus::Held.is_terminal());
    assert!(TaskStatus::Draft.can_transition_to(TaskStatus::Queued));
    assert!(TaskStatus::Draft.can_transition_to(TaskStatus::Held));
    assert!(TaskStatus::Draft.can_transition_to(TaskStatus::Cancelled));
    assert!(!TaskStatus::Draft.can_transition_to(TaskStatus::Starting));
    assert!(!TaskStatus::Draft.can_transition_to(TaskStatus::Finished));
    assert!(!TaskStatus::Held.can_transition_to(TaskStatus::Draft));
    assert!(TaskStatus::Held.can_transition_to(TaskStatus::Queued));
    assert!(!TaskStatus::Held.can_transition_to(TaskStatus::Starting));
    assert!(!TaskStatus::Held.can_transition_to(TaskStatus::Finished));
    assert!(TaskStatus::Queued.can_transition_to(TaskStatus::Held));
    assert!(!TaskStatus::Queued.can_transition_to(TaskStatus::Finished));
    assert!(TaskStatus::Queued.can_transition_to(TaskStatus::Starting));
    assert!(!TaskStatus::Queued.can_transition_to(TaskStatus::Running));
    assert!(TaskStatus::Starting.can_transition_to(TaskStatus::Running));
    assert!(TaskStatus::Starting.can_transition_to(TaskStatus::Idle));
    assert!(TaskStatus::Starting.can_transition_to(TaskStatus::Closing));
    assert!(TaskStatus::Starting.can_transition_to(TaskStatus::Failed));
    assert!(TaskStatus::Running.can_transition_to(TaskStatus::Idle));
    assert!(TaskStatus::Running.can_transition_to(TaskStatus::Closing));
    assert!(TaskStatus::Running.can_transition_to(TaskStatus::Failed));
    assert!(!TaskStatus::Running.can_transition_to(TaskStatus::Starting));
    assert!(
        !TaskStatus::Running.can_transition_to(TaskStatus::Finished),
        "an open Round must settle to idle or closing before Finish"
    );
    assert!(!TaskStatus::Idle.can_transition_to(TaskStatus::Starting));
    assert!(TaskStatus::Idle.can_transition_to(TaskStatus::Closing));
    assert!(TaskStatus::Idle.can_transition_to(TaskStatus::Running));
    assert!(TaskStatus::Idle.can_transition_to(TaskStatus::Failed));
    assert!(TaskStatus::Closing.can_transition_to(TaskStatus::Finished));
    assert!(TaskStatus::Closing.can_transition_to(TaskStatus::Failed));
    assert!(!TaskStatus::Closing.can_transition_to(TaskStatus::Idle));
    assert!(TaskStatus::Closing.can_transition_to(TaskStatus::Cancelled));
    assert!(!TaskStatus::Finished.can_transition_to(TaskStatus::Cancelled));
    assert!(!TaskStatus::Failed.can_transition_to(TaskStatus::Queued));
    assert!(!TaskStatus::Cancelled.can_transition_to(TaskStatus::Queued));
}

#[test]
fn the_full_transition_matrix_matches_the_contract() {
    use TaskStatus::*;
    let statuses = [
        Draft, Held, Queued, Starting, Running, Idle, Closing, Finished, Failed, Cancelled,
    ];
    // The complete legal set: cancellation is allowed from every non-terminal state,
    // `queued -> held` covers an edit that reintroduces an unfinished dependency, and
    // Finish is reachable once the Worker proves the execution gone or that no launch
    // happened. A `running` Task cannot skip settlement and jump to Finish.
    let legal = [
        (Draft, Held),
        (Draft, Queued),
        (Draft, Cancelled),
        (Held, Queued),
        (Held, Cancelled),
        (Queued, Held),
        (Queued, Starting),
        (Queued, Cancelled),
        (Starting, Running),
        (Starting, Idle),
        (Starting, Closing),
        (Starting, Finished),
        (Starting, Failed),
        (Starting, Cancelled),
        (Running, Idle),
        (Running, Closing),
        (Running, Failed),
        (Running, Cancelled),
        (Idle, Running),
        (Idle, Closing),
        (Idle, Finished),
        (Idle, Failed),
        (Idle, Cancelled),
        (Closing, Finished),
        (Closing, Failed),
        (Closing, Cancelled),
    ];
    for from in statuses {
        for to in statuses {
            assert_eq!(
                from.can_transition_to(to),
                legal.contains(&(from, to)),
                "{from:?} -> {to:?}"
            );
        }
    }
    // Terminal states are immutable in both directions.
    for terminal in [Finished, Failed, Cancelled] {
        for to in statuses {
            assert!(!terminal.can_transition_to(to), "{terminal:?} -> {to:?}");
        }
    }
}

#[test]
fn claim_lifecycle_states_are_exactly_starting_running_idle_closing() {
    use TaskStatus::*;
    for status in [
        Draft, Held, Queued, Starting, Running, Idle, Closing, Finished, Failed, Cancelled,
    ] {
        assert_eq!(
            status.is_claimed(),
            matches!(status, Starting | Running | Idle | Closing),
            "{status:?}"
        );
    }
}

#[test]
fn status_and_cancel_state_tokens_round_trip() {
    for status in [
        TaskStatus::Draft,
        TaskStatus::Held,
        TaskStatus::Queued,
        TaskStatus::Starting,
        TaskStatus::Running,
        TaskStatus::Idle,
        TaskStatus::Closing,
        TaskStatus::Finished,
        TaskStatus::Failed,
        TaskStatus::Cancelled,
    ] {
        assert_eq!(TaskStatus::parse(status.as_str()), Some(status));
    }
    assert_eq!(TaskStatus::parse("dispatched"), None);
    for state in [
        CancelState::Confirmed,
        CancelState::Failed,
        CancelState::Uncertain,
        CancelState::Unsupported,
    ] {
        assert_eq!(CancelState::parse(state.as_str()), Some(state));
    }
    assert_eq!(CancelState::parse("running"), None);
}

#[test]
fn cancel_states_are_snake_case() {
    assert_eq!(
        serde_json::to_string(&CancelState::Unsupported).unwrap(),
        "\"unsupported\""
    );
    assert!(serde_json::from_str::<CancelState>("\"running\"").is_err());
}
