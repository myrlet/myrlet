//! Live Task control: append, replay-safe reply checks, and `append --wait` correlation.

use std::io::Write;

use client::{Client, ClientError};
use protocol::{ControlOutcome, TaskControlReply, TaskId};

use super::super::{parse_task_id, render, runtime};
use crate::output;
use crate::CliError;

pub(super) async fn append<W: Write>(
    client: &Client,
    id: String,
    request: protocol::TaskControlRequest,
    wait: bool,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let task_id = parse_task_id(&id)?;
    let reply = match super::super::control_retry::send_append(client, &task_id, &request).await {
        Ok(reply) => reply,
        Err(error) if wait => {
            let outcome = match &error {
                ClientError::Unauthorized(_)
                | ClientError::Http {
                    status: 400 | 403 | 404 | 409 | 413 | 422,
                    ..
                } => output::AppendOutcome::Rejected,
                _ if super::super::control_retry::retryable_error(&error) => {
                    output::AppendOutcome::Unavailable
                }
                _ => output::AppendOutcome::Uncertain,
            };
            let receipt = output::AppendWaitReceipt {
                task_id: task_id.to_string(),
                request_id: request.request_id().to_owned(),
                outcome,
                round: None,
                reason: Some(error.to_string()),
            };
            output::append_wait(stdout, &receipt, json)
                .map_err(|error| CliError::Runtime(error.to_string()))?;
            if outcome != output::AppendOutcome::Uncertain {
                return Err(runtime(error));
            }
            return Err(CliError::Runtime(format!(
                "the control request outcome is uncertain; repeat it with --request-id {}",
                receipt.request_id
            )));
        }
        Err(error) => return Err(runtime(error)),
    };
    validate_control_reply(&reply, &task_id, &request)?;
    if wait && reply.outcome == ControlOutcome::Accepted {
        return append_wait(client, &task_id, reply, timeout_seconds, json, stdout).await;
    }
    render(stdout, &reply, json, |out| {
        output::task_control(out, &reply)
    })?;
    control_exit(&reply, request.after_round(), &task_id)
}

pub(super) async fn send<W: Write>(
    client: &Client,
    id: String,
    request: protocol::TaskControlRequest,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let task_id = parse_task_id(&id)?;
    let reply = client
        .control_task(&task_id, &request)
        .await
        .map_err(runtime)?;
    validate_control_reply(&reply, &task_id, &request)?;
    render(stdout, &reply, json, |out| {
        output::task_control(out, &reply)
    })?;
    control_exit(&reply, None, &task_id)
}

/// `append --wait`: correlate the one accepted input with the Round it actually affects.
///
/// A single control call precedes this; the message is never replayed. The result is one
/// `AppendWaitReceipt` object (or human lines) on `stdout`, and a proven `settled` Round is the
/// only zero exit.
async fn append_wait<W: Write>(
    client: &Client,
    task_id: &TaskId,
    reply: TaskControlReply,
    timeout_seconds: Option<u64>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let TaskControlReply {
        request_id,
        round_number,
        starts_round,
        ..
    } = reply;
    let result = super::super::watch::wait_for_append(
        client,
        task_id,
        &request_id,
        round_number,
        starts_round,
        timeout_seconds,
    )
    .await?;
    let receipt = output::AppendWaitReceipt {
        task_id: task_id.to_string(),
        request_id,
        outcome: result.outcome,
        round: result.round_number,
        reason: result.reason,
    };
    output::append_wait(stdout, &receipt, json)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    if receipt.outcome.is_ok() {
        Ok(())
    } else if receipt.outcome == output::AppendOutcome::Timeout {
        // The decision line already carries the timeout; exit 8 without a duplicate error.
        Err(CliError::Timeout)
    } else {
        Err(CliError::Runtime(format!(
            "the accepted input was never correlated: {} ({})",
            receipt.outcome.as_str(),
            receipt.reason.as_deref().unwrap_or("no reason reported")
        )))
    }
}

/// Refuse a control answer that does not match the request and Task it answers.
fn validate_control_reply(
    reply: &TaskControlReply,
    task_id: &TaskId,
    request: &protocol::TaskControlRequest,
) -> Result<(), CliError> {
    if &reply.task_id != task_id
        || reply.request_id != request.request_id()
        || reply.operation != request.operation()
    {
        return Err(CliError::Runtime(
            "the Hub reply does not match the request and Task it answers".to_string(),
        ));
    }
    Ok(())
}

/// An append/close that was not `accepted` exits nonzero with a correlation-aware message.
///
/// A guarded append includes `--after-round`; a `roundMismatch` answer points the operator at
/// `rounds` rather than suggesting a blind retry. An accepted idle input's `roundNumber` and
/// `startsRound` are printed by `output::task_control`, so the actual start is correlated
/// through that Round's `requestId` and never from a previous Idle.
fn control_exit(
    reply: &TaskControlReply,
    after_round: Option<u32>,
    task_id: &TaskId,
) -> Result<(), CliError> {
    if reply.outcome == ControlOutcome::Accepted {
        return Ok(());
    }
    let mut message = format!(
        "{} was not accepted: {}",
        reply.operation.as_str(),
        output::control_outcome(reply)
    );
    if let Some(round) =
        after_round.filter(|_| reply.reason == Some(protocol::ControlReason::RoundMismatch))
    {
        message.push_str(&format!(
            "\nthe --after-round {round} guard did not match the current Round"
        ));
    }
    if reply.reason == Some(protocol::ControlReason::RoundMismatch) {
        message.push_str(&format!(
            "\ncheck the open or last settled Round with `myrlet rounds {task_id}` before re-sending"
        ));
        return Err(CliError::Runtime(message));
    }
    if reply.outcome == ControlOutcome::Uncertain {
        message.push_str(&format!(
            "\ndelivery is uncertain. Inspect the Task before retrying request {}",
            reply.request_id
        ));
    }
    Err(CliError::Runtime(message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{ControlOperation, TaskControlRequest};

    fn task_id() -> TaskId {
        TaskId::new("R1DX502S605EFK24").expect("canonical Task ID")
    }

    fn reply(operation: ControlOperation) -> TaskControlReply {
        TaskControlReply {
            task_id: task_id(),
            request_id: "req_1".into(),
            operation,
            outcome: ControlOutcome::Accepted,
            reason: None,
            round_number: None,
            starts_round: false,
        }
    }

    #[test]
    fn mismatched_control_replies_are_rejected() {
        let request = TaskControlRequest::Interrupt {
            request_id: "req_1".into(),
        };
        assert!(
            validate_control_reply(&reply(ControlOperation::Interrupt), &task_id(), &request)
                .is_ok()
        );

        let mismatched_operation = reply(ControlOperation::Close);
        assert!(validate_control_reply(&mismatched_operation, &task_id(), &request).is_err());

        let mut mismatched_request = reply(ControlOperation::Interrupt);
        mismatched_request.request_id = "req_other".into();
        assert!(validate_control_reply(&mismatched_request, &task_id(), &request).is_err());

        let other_task = TaskId::new("VDEF9MW1430B91M0").expect("canonical Task ID");
        assert!(
            validate_control_reply(&reply(ControlOperation::Interrupt), &other_task, &request)
                .is_err()
        );
    }
}
