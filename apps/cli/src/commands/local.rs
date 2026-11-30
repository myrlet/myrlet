//! Execution-local commands: requests sent to the Worker's private control socket, with no
//! Hub credential involved.

use std::io::Write;

use myrlet_protocol::{LocalCommand, LocalReply};

use super::{render, Env};
use crate::args::Command;
use crate::output;
use crate::CliError;

/// Whether a command is execution-local (Worker control socket only, no Hub credential).
pub(super) fn local_only(command: &Command) -> Option<&str> {
    match command {
        Command::ProgressSync { task_id }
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
    let socket = env.worker_socket.ok_or_else(|| {
        CliError::Usage(
            "MYRLET_HOME is required for execution-local commands; the Worker control socket is \
             under $MYRLET_HOME/worker"
                .to_string(),
        )
    })?;
    let request = to_local(command);
    let reply = send_local(socket, &request)?;
    render(output::local_reply(stdout, &reply, json))
}

/// Resolve the control-socket path from `MYRLET_HOME`, outside any Hub HTTP call.
pub fn control_socket(home: &str) -> std::path::PathBuf {
    std::path::Path::new(home)
        .join("worker")
        .join("control.sock")
}

fn to_local(command: Command) -> LocalCommand {
    let task_id = local_only(&command)
        .expect("only local commands reach the control socket")
        .to_string();
    match command {
        Command::ProgressSync { .. } => LocalCommand::ProgressSync { task_id },
        Command::Done { .. } => LocalCommand::Done { task_id },
        Command::ResultCheck { .. } => LocalCommand::ResultCheck { task_id },
        Command::ResultSync { .. } => LocalCommand::ResultSync { task_id },
        Command::ResultStatus { .. } => LocalCommand::ResultStatus { task_id },
        _ => unreachable!("only local commands reach the control socket"),
    }
}

fn send_local(socket: &str, request: &LocalCommand) -> Result<LocalReply, CliError> {
    myrlet_protocol::send(std::path::Path::new(socket), request)
        .map_err(|error| CliError::Runtime(error.to_string()))
}
