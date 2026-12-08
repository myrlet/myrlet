//! Human rendering of a live Task append reply (`tasks append`).

use std::io::{self, Write};

use myrlet_protocol::{AppendDelivery, TaskControlReply};

/// `outcome` with its reason, as one phrase (`rejected (closing)`).
pub fn control_outcome(reply: &TaskControlReply) -> String {
    let outcome = serde_label(&reply.outcome);
    match &reply.reason {
        Some(reason) => format!("{outcome} ({})", serde_label(reason)),
        None => outcome,
    }
}

/// Print one append answer: outcome, delivery, and reason.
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
    Ok(())
}

/// The camelCase wire token of a closed enum.
fn serde_label<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}
