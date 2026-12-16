//! Human rendering of a live Task append reply (`tasks append`).

use std::io::{self, Write};

use protocol::{AppendDelivery, TaskControlReply};
use serde::Serialize;

use super::label;

/// One machine-readable outcome of `append --wait` correlation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AppendOutcome {
    /// The correlated Round durably settled.
    Settled,
    /// The input was durably rejected without starting work, or a different request started
    /// the anticipated Round.
    Rejected,
    /// The Task became terminal without settling the requested Round.
    Terminal,
    /// The correlation could not be proven.
    Unavailable,
    /// The control request itself may or may not have taken effect.
    Uncertain,
    /// The bounded wait elapsed before the Round was observed settled.
    Timeout,
}

impl AppendOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Settled => "settled",
            Self::Rejected => "rejected",
            Self::Terminal => "terminal",
            Self::Unavailable => "unavailable",
            Self::Uncertain => "uncertain",
            Self::Timeout => "timeout",
        }
    }

    /// Whether the wait proved the requested Round happened and settled.
    pub fn is_ok(self) -> bool {
        self == Self::Settled
    }
}

/// The compact `append --wait` object printed on `stdout`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppendWaitReceipt {
    pub task_id: String,
    pub request_id: String,
    pub outcome: AppendOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `outcome` with its reason, as one phrase (`rejected (closing)`).
pub fn control_outcome(reply: &TaskControlReply) -> String {
    let outcome = label(&reply.outcome);
    match &reply.reason {
        Some(reason) => format!("{outcome} ({})", label(reason)),
        None => outcome,
    }
}

/// Print one append/close answer: outcome, delivery, Round correlation, and reason.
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
    if let Some(round) = reply.round_number {
        writeln!(
            out,
            "Round: {round} ({})",
            if reply.starts_round {
                "anticipated new Round; correlate by requestId"
            } else {
                "already open"
            }
        )?;
    }
    Ok(())
}

/// Print the `append --wait` correlation as one JSON object or human lines.
pub fn append_wait<W: Write>(
    out: &mut W,
    receipt: &AppendWaitReceipt,
    as_json: bool,
) -> io::Result<()> {
    if as_json {
        return super::to_json(out, receipt);
    }
    writeln!(out, "Task: {}", receipt.task_id)?;
    writeln!(out, "RequestId: {}", receipt.request_id)?;
    writeln!(out, "Outcome: {}", receipt.outcome.as_str())?;
    if let Some(round) = receipt.round {
        writeln!(out, "Round: {round}")?;
    }
    if let Some(reason) = receipt.reason.as_deref() {
        writeln!(out, "Reason: {}", super::sanitize_terminal(reason))?;
    }
    Ok(())
}

/// Print one Task input list row per input.
pub fn task_input_list<W: Write>(
    out: &mut W,
    response: &protocol::TaskInputListResponse,
) -> io::Result<()> {
    for input in &response.inputs {
        writeln!(out, "Input: {}", input.id)?;
        writeln!(out, "Task: {}", input.task_id)?;
        writeln!(out, "RequestId: {}", input.request_id)?;
        writeln!(out, "Status: {}", input.status.as_str())?;
        if let Some(batch) = &input.batch_id {
            writeln!(out, "Batch: {batch}")?;
        }
        if let Some(round) = input.target_round_number {
            writeln!(out, "TargetRound: {round}")?;
        }
        if let Some(source) = &input.source_task_id {
            writeln!(out, "SourceTask: {source}")?;
        }
        if let Some(round) = input.source_round_number {
            writeln!(out, "SourceRound: {round}")?;
        }
        if let Some(reason) = &input.reason {
            writeln!(out, "Reason: {}", super::sanitize_terminal(reason))?;
        }
        if let Some(resolution) = input.resolution {
            writeln!(out, "Resolution: {}", resolution.as_str())?;
        }
        writeln!(out, "Message: {}", super::sanitize_terminal(&input.message))?;
    }
    Ok(())
}

/// Print one explicit exceptional-batch resolution result.
pub fn task_input_resolution<W: Write>(
    out: &mut W,
    response: &protocol::ResolveTaskInputBatchResponse,
) -> io::Result<()> {
    writeln!(out, "Task: {}", response.task_id)?;
    writeln!(out, "Batch: {}", response.batch_id)?;
    writeln!(out, "Resolution: {}", response.resolution.as_str())?;
    for input in &response.inputs {
        writeln!(out, "Input: {} ({})", input.id, input.status.as_str())?;
    }
    Ok(())
}
