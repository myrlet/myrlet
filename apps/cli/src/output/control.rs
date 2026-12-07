//! Human rendering of a live Task control reply (`tasks pause|resume|append|control`).

use std::io::{self, Write};

use myrlet_protocol::{
    AppendDelivery, ExecutionCondition, ExecutionControlState, TaskControlReply,
};

/// `outcome` with its reason, as one phrase (`rejected (notPaused)`).
pub fn control_outcome(reply: &TaskControlReply) -> String {
    let outcome = serde_label(&reply.outcome);
    match &reply.reason {
        Some(reason) => format!("{outcome} ({})", serde_label(reason)),
        None => outcome,
    }
}

/// Print one control answer: outcome, delivery, reason, and the live state when observed.
pub fn task_control<W: Write>(out: &mut W, reply: &TaskControlReply) -> io::Result<()> {
    writeln!(out, "Task: {}", reply.task_id)?;
    writeln!(out, "Operation: {}", reply.operation.as_str())?;
    writeln!(out, "RequestId: {}", reply.request_id)?;
    writeln!(out, "Outcome: {}", serde_label(&reply.outcome))?;
    if let Some(reason) = &reply.reason {
        writeln!(out, "Reason: {}", serde_label(reason))?;
    }
    if let Some(delivery) = reply.delivery {
        let delivery = match delivery {
            AppendDelivery::Steer => "steer",
            AppendDelivery::FollowUp => "followUp",
        };
        writeln!(out, "Delivery: {delivery}")?;
    }
    match &reply.state {
        Some(state) => live_state(out, state),
        None => writeln!(out, "State: not observed"),
    }
}

fn live_state<W: Write>(out: &mut W, state: &ExecutionControlState) -> io::Result<()> {
    let condition = match state.condition {
        ExecutionCondition::Running => "running",
        ExecutionCondition::Pausing => "pausing",
        ExecutionCondition::Paused => "paused",
        ExecutionCondition::Closing => "closing",
    };
    writeln!(out, "Condition: {condition}")?;
    writeln!(out, "TurnActive: {}", state.turn_active)?;
    if let Some(remaining) = state.wait_remaining_ms {
        writeln!(out, "WaitRemaining: {}s", remaining.max(0) / 1000)?;
    }
    writeln!(
        out,
        "Messages: {} queued in the Harness, {} held by the Worker",
        state.queued_messages, state.held_messages
    )?;
    let capabilities = &state.capabilities;
    let offered: Vec<&str> = [
        (capabilities.pause, "pause"),
        (capabilities.resume, "resume"),
        (capabilities.steer, "steer"),
        (capabilities.follow_up, "followUp"),
    ]
    .into_iter()
    .filter_map(|(offered, name)| offered.then_some(name))
    .collect();
    writeln!(out, "Capabilities: {}", offered.join(", "))?;
    if capabilities.pause && !capabilities.pause_stops_tools {
        writeln!(
            out,
            "Note: Pause stops the agent turn; tool processes may continue"
        )?;
    }
    Ok(())
}

/// The camelCase wire token of a closed enum.
fn serde_label<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}
