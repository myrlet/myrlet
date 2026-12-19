//! Execution-local commands: requests sent to the Worker's private control socket, with no
//! Hub credential involved.

use std::io::Write;

use protocol::LocalCommand;

use super::{render, Env};
use crate::output;
use crate::CliError;

/// Execute one execution-local command through the Worker's private control socket.
pub(super) async fn execute<W: Write>(
    env: &Env<'_>,
    command: LocalCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let command = resolve_artifact_path(command)?;
    let is_context = matches!(command, LocalCommand::Context { .. });
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "MYRLET_HOME is required for execution-local commands; the Worker control socket is \
             under $MYRLET_HOME/worker"
                .to_string(),
        )
    })?;
    let socket = super::credential::resolve_home(home)?.worker_control_socket();
    let can_direct = matches!(
        command,
        LocalCommand::Progress { .. }
            | LocalCommand::ResultCheck { .. }
            | LocalCommand::ResultSync { .. }
            | LocalCommand::ResultStatus { .. }
            | LocalCommand::Attach { .. }
            | LocalCommand::Detach { .. }
            | LocalCommand::Link { .. }
            | LocalCommand::Unlink { .. }
    );
    if can_direct && !socket.exists() {
        return super::pull::execute_local_direct(env, command, json, stdout).await;
    }
    let reply = match protocol::send(&socket, &command) {
        Ok(reply) => reply,
        Err(protocol::LocalChannelError::Connect { .. }) if can_direct => {
            return super::pull::execute_local_direct(env, command, json, stdout).await;
        }
        Err(error) => return Err(CliError::Runtime(error.to_string())),
    };
    if is_context {
        return render_context(reply, json, stdout);
    }
    render(stdout, &reply, json, |out| output::local_reply(out, &reply))
}

/// Print the complete Context as Markdown, or the full `LocalReply` with `--json`.
///
/// A rejected reply or an accepted reply that lacks the Context prints nothing on `stdout`
/// and exits with the Worker's outcome as a runtime error.
fn render_context<W: Write>(
    reply: protocol::LocalReply,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let context = match reply.context.as_deref() {
        Some(context) if reply.local_receipt => context,
        _ => return Err(CliError::Runtime(reply.outcome)),
    };
    if json {
        output::to_json(stdout, &reply).map_err(|error| CliError::Runtime(error.to_string()))
    } else {
        stdout
            .write_all(context.to_markdown().as_bytes())
            .map_err(|error| CliError::Runtime(error.to_string()))
    }
}

/// Resolve an Artifact source path against the Harness's current working directory.
///
/// The Worker runs in a different directory, so a relative path is made absolute here,
/// without resolving symlinks: the Worker still validates the exact source file.
fn resolve_artifact_path(command: LocalCommand) -> Result<LocalCommand, CliError> {
    match command {
        LocalCommand::Attach { task_id, path } => {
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
            Ok(LocalCommand::Attach {
                task_id,
                path: absolute,
            })
        }
        other => Ok(other),
    }
}
