//! Parser for the live `append` and graceful `close` commands.

use protocol::{valid_control_request_id, AppendDelivery, ControlOperation, TaskControlRequest};

use crate::CliError;

use super::{flagsets, take_target, task_target, usage, Command, RawArgs, Scanner, TasksCommand};

/// Generate a fresh correlation ID when the caller does not supply one.
fn request_id(raw: &mut RawArgs) -> Result<String, CliError> {
    match raw.single("--request-id")? {
        Some(request_id) if !valid_control_request_id(&request_id) => Err(usage(
            "--request-id must be 1-64 characters of [A-Za-z0-9_-]",
        )),
        Some(request_id) => Ok(request_id),
        None => Ok(format!("cli_{}", uuid::Uuid::new_v4().simple())),
    }
}

/// `append <task-id>`: one live append request.
///
/// `--request-id` defaults to a fresh ID; repeating an ambiguous request with the same ID is
/// safe because the Worker answers a repeated ID instead of applying it twice.
pub(super) fn parse(scanner: &mut Scanner) -> Result<Command, CliError> {
    let name = "append";
    let target = take_target(scanner, "append requires a bare <task-id>")?;
    let id = task_target(&target)?;
    let mut raw = RawArgs::parse(scanner, name, flagsets::APPEND)?;
    let request_id = request_id(&mut raw)?;
    let message = raw.required("--message")?;
    let delivery = Some(if raw.flag("--steer") {
        AppendDelivery::Steer
    } else {
        AppendDelivery::FollowUp
    });
    raw.finish(name)?;
    let request = TaskControlRequest {
        request_id,
        operation: ControlOperation::Append,
        message: Some(message),
        delivery,
    };
    request
        .validate()
        .map_err(|error| usage(format!("{name}: {error}")))?;
    Ok(Command::Tasks(TasksCommand::Append { id, request }))
}

/// `close <task-id>`: latch a graceful drain of the live execution.
///
/// The reply acknowledges the request, never Finish. Accepted means the Worker will finish
/// the current turn and any accepted follow-ups before closing.
pub(super) fn parse_close(scanner: &mut Scanner) -> Result<Command, CliError> {
    let name = "close";
    let target = take_target(scanner, "close requires a bare <task-id>")?;
    let id = task_target(&target)?;
    let mut raw = RawArgs::parse(scanner, name, flagsets::CLOSE)?;
    let request_id = request_id(&mut raw)?;
    raw.finish(name)?;
    let request = TaskControlRequest {
        request_id,
        operation: ControlOperation::Close,
        message: None,
        delivery: None,
    };
    request
        .validate()
        .map_err(|error| usage(format!("{name}: {error}")))?;
    Ok(Command::Tasks(TasksCommand::Close { id, request }))
}
