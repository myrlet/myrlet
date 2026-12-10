//! Parser for the live `append` command.

use protocol::{valid_control_request_id, AppendDelivery, ControlOperation, TaskControlRequest};

use crate::CliError;

use super::{flagsets, take_target, task_target, usage, Command, RawArgs, Scanner, TasksCommand};

/// `append <task-id>`: one live append request.
///
/// `--request-id` defaults to a fresh ID; repeating an ambiguous request with the same ID is
/// safe because the Worker answers a repeated ID instead of applying it twice.
pub(super) fn parse(scanner: &mut Scanner) -> Result<Command, CliError> {
    let name = "append";
    let target = take_target(scanner, "append requires a bare <task-id>")?;
    let id = task_target(&target)?;
    let mut raw = RawArgs::parse(scanner, name, flagsets::APPEND)?;
    let request_id = match raw.single("--request-id")? {
        Some(request_id) if !valid_control_request_id(&request_id) => {
            return Err(usage(
                "--request-id must be 1-64 characters of [A-Za-z0-9_-]",
            ))
        }
        Some(request_id) => request_id,
        None => format!("cli_{}", uuid::Uuid::new_v4().simple()),
    };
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
        message,
        delivery,
    };
    request
        .validate()
        .map_err(|error| usage(format!("{name}: {error}")))?;
    Ok(Command::Tasks(TasksCommand::Append { id, request }))
}
