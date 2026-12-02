//! Execution-local commands: requests sent to the Worker's private control socket, with no
//! Hub credential involved.

use std::io::Write;

use myrlet_protocol::{LocalCommand, TaskId};

use super::{render, Env};
use crate::args::Command;
use crate::output;
use crate::CliError;

/// Whether a command is execution-local (Worker control socket only, no Hub credential).
pub(super) fn local_only(command: &Command) -> Option<&str> {
    match command {
        Command::ContextShow { task_id }
        | Command::ProgressSync { task_id }
        | Command::Done { task_id }
        | Command::ResultCheck { task_id }
        | Command::ResultSync { task_id }
        | Command::ResultStatus { task_id } => Some(task_id),
        _ => None,
    }
}

/// Execute one execution-local command through the Worker's private control socket.
pub(super) fn run_local<W: Write>(
    env: &Env<'_>,
    command: Command,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "MYRLET_HOME is required for execution-local commands; the Worker control socket is \
             under $MYRLET_HOME/worker"
                .to_string(),
        )
    })?;
    let request = to_local(command);
    let socket = super::resolve_home(home)?.worker_control_socket();
    let reply = myrlet_protocol::send(&socket, &request)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    render(output::local_reply(stdout, &reply, json))
}

fn to_local(command: Command) -> LocalCommand {
    let task_id =
        TaskId::new(local_only(&command).expect("only local commands reach the control socket"));
    match command {
        Command::ContextShow { .. } => LocalCommand::ContextShow { task_id },
        Command::ProgressSync { .. } => LocalCommand::ProgressSync { task_id },
        Command::Done { .. } => LocalCommand::Done { task_id },
        Command::ResultCheck { .. } => LocalCommand::ResultCheck { task_id },
        Command::ResultSync { .. } => LocalCommand::ResultSync { task_id },
        Command::ResultStatus { .. } => LocalCommand::ResultStatus { task_id },
        _ => unreachable!("only local commands reach the control socket"),
    }
}
