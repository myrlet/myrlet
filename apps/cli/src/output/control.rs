//! Human rendering of a live Task append reply (`tasks append`).

use std::io::{self, Write};

use protocol::{AppendDelivery, TaskControlReply};

use super::label;

/// `outcome` with its reason, as one phrase (`rejected (closing)`).
pub fn control_outcome(reply: &TaskControlReply) -> String {
    let outcome = label(&reply.outcome);
    match &reply.reason {
        Some(reason) => format!("{outcome} ({})", label(reason)),
        None => outcome,
    }
}

/// Print one append answer: outcome, delivery, and reason.
pub fn task_control<W: Write>(out: &mut W, reply: &TaskControlReply) -> io::Result<()> {
    writeln!(out, "Task: {}", reply.task_id)?;
    writeln!(out, "Operation: {}", reply.operation.as_str())?;
    writeln!(out, "RequestId: {}", reply.request_id)?;
    writeln!(out, "Outcome: {}", label(&reply.outcome))?;
    if let Some(reason) = &reply.reason {
        writeln!(out, "Reason: {}", label(reason))?;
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
