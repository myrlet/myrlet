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
    let command = resolve_artifact_path(command)?;
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "MYRLET_HOME is required for execution-local commands; the Worker control socket is \
             under $MYRLET_HOME/worker"
                .to_string(),
        )
    })?;
    let socket = super::credential::resolve_home(home)?.worker_control_socket();
    let reply = myrlet_protocol::send(&socket, &command)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    render(stdout, &reply, json, |out| output::local_reply(out, &reply))
}

/// Resolve an Artifact source path against the Harness's current working directory.
///
/// The Worker runs in a different directory, so a relative path is made absolute here,
/// without resolving symlinks: the Worker still validates the exact source file.
fn resolve_artifact_path(command: LocalCommand) -> Result<LocalCommand, CliError> {
    match command {
        LocalCommand::DeliverableArtifactAdd { task_id, path } => {
            let source = std::path::Path::new(&path);
            let absolute = if source.is_absolute() {
                source.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|error| CliError::Runtime(format!("cannot resolve {path}: {error}")))?
                    .join(source)
            };
            let absolute = absolute
                .into_os_string()
                .into_string()
                .map_err(|_| CliError::Usage("the Artifact path is not valid UTF-8".to_string()))?;
            Ok(LocalCommand::DeliverableArtifactAdd {
                task_id,
                path: absolute,
            })
        }
        other => Ok(other),
    }
}
