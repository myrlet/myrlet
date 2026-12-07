//! Parser for the live control commands: `pause`, `resume`, `append`, `control`.

use myrlet_protocol::{
    valid_control_request_id, AppendDelivery, ControlOperation, TaskControlRequest,
};

use crate::CliError;

use super::{flagsets, take_target, task_target, usage, RawArgs, Scanner, TasksCommand};

/// `control <task-id>`: the live status read.
pub(super) fn parse_status(scanner: &mut Scanner) -> Result<TasksCommand, CliError> {
    let target = take_target(scanner, "control requires a bare <task-id>")?;
    let id = task_target(&target)?;
    RawArgs::parse(scanner, "control", &[])?.finish("control")?;
    Ok(TasksCommand::Control { id, request: None })
}

/// `pause|resume|append <task-id>`: one live control request.
///
/// `--request-id` defaults to a fresh ID; repeating an ambiguous request with the same ID is
/// safe because the Worker answers a repeated ID instead of applying it twice.
pub(super) fn parse(
    scanner: &mut Scanner,
    name: &str,
    operation: ControlOperation,
) -> Result<TasksCommand, CliError> {
    let flags = match operation {
        ControlOperation::Resume => flagsets::RESUME,
        ControlOperation::Append => flagsets::APPEND,
        _ => flagsets::PAUSE,
    };
    let target = take_target(scanner, &format!("{name} requires a bare <task-id>"))?;
    let id = task_target(&target)?;
    let mut raw = RawArgs::parse(scanner, name, flags)?;
    let request_id = match raw.single("--request-id")? {
        Some(request_id) if !valid_control_request_id(&request_id) => {
            return Err(usage(
                "--request-id must be 1-64 characters of [A-Za-z0-9_-]",
            ))
        }
        Some(request_id) => request_id,
        None => format!("cli_{}", uuid::Uuid::new_v4().simple()),
    };
    let message = match operation {
        ControlOperation::Append => Some(raw.required("--message")?),
        ControlOperation::Resume => raw.single("--message")?,
        _ => None,
    };
    let delivery = (operation == ControlOperation::Append).then(|| {
        if raw.flag("--steer") {
            AppendDelivery::Steer
        } else {
            AppendDelivery::FollowUp
        }
    });
    raw.finish(name)?;
    let request = TaskControlRequest {
        request_id,
        operation,
        message,
        delivery,
    };
    request
        .validate()
        .map_err(|error| usage(format!("{name}: {error}")))?;
    Ok(TasksCommand::Control {
        id,
        request: Some(request),
    })
}
