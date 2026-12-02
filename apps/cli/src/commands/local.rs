//! Execution-local commands: requests sent to the Worker's private control socket, with no
//! Hub credential involved.

use std::io::Write;

use myrlet_protocol::LocalCommand;

use super::{render, Env};
use crate::output;
use crate::CliError;

/// Execute one execution-local command through the Worker's private control socket.
pub(super) fn run_local<W: Write>(
    env: &Env<'_>,
    command: LocalCommand,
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
    let socket = super::resolve_home(home)?.worker_control_socket();
    let reply = myrlet_protocol::send(&socket, &command)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    render(stdout, &reply, json, |out| output::local_reply(out, &reply))
}
