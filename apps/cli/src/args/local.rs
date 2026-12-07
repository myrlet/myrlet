//! Parser for the execution-local commands: `context`, `progress`, `result`, `attach`,
//! `detach`, `link`, `unlink`, and `done`.
//!
//! These never reach the Hub: each writes one request to the Worker control socket, so
//! their grammar is kept apart from Hub reads and administration.

use myrlet_protocol::{LocalCommand, TaskId};

use super::{flagsets, take_target, task_target, usage, RawArgs, Scanner};
use crate::CliError;

/// Parse one execution-local command word plus its target and flags.
pub(super) fn parse(word: &str, scanner: &mut Scanner) -> Result<LocalCommand, CliError> {
    match word {
        "context" => {
            let task_id = task_positional(scanner, "context <task-id>")?;
            RawArgs::parse(scanner, "context", &[])?.finish("context")?;
            Ok(LocalCommand::Context { task_id })
        }
        "progress" => {
            let task_id = task_positional(scanner, "progress <task-id>")?;
            RawArgs::parse(scanner, "progress", &[])?.finish("progress")?;
            Ok(LocalCommand::Progress { task_id })
        }
        "result" => parse_result(scanner),
        "done" => {
            let task_id = task_positional(scanner, "done <task-id>")?;
            RawArgs::parse(scanner, "done", &[])?.finish("done")?;
            Ok(LocalCommand::Done { task_id })
        }
        "attach" => {
            let task_id = task_positional(scanner, "attach <task-id> <path>")?;
            let mut raw = RawArgs::parse(scanner, "attach", &[])?;
            let path = raw.positional("attach <task-id> <path>")?;
            raw.finish("attach")?;
            Ok(LocalCommand::Attach { task_id, path })
        }
        "detach" => {
            let task_id = task_positional(scanner, "detach <task-id> <artifact-id>")?;
            let mut raw = RawArgs::parse(scanner, "detach", &[])?;
            let artifact_id = raw.positional("detach <task-id> <artifact-id>")?;
            raw.finish("detach")?;
            Ok(LocalCommand::Detach {
                task_id,
                artifact_id,
            })
        }
        "link" => {
            let task_id = task_positional(scanner, "link <task-id> <url>")?;
            let mut raw = RawArgs::parse(scanner, "link", flagsets::LINK)?;
            let url = raw.positional("link <task-id> <url>")?;
            let title = raw.single("--title")?;
            raw.finish("link")?;
            Ok(LocalCommand::Link {
                task_id,
                url,
                title,
            })
        }
        "unlink" => {
            let task_id = task_positional(scanner, "unlink <task-id> <link-id>")?;
            let mut raw = RawArgs::parse(scanner, "unlink", &[])?;
            let link_id = raw.positional("unlink <task-id> <link-id>")?;
            raw.finish("unlink")?;
            Ok(LocalCommand::Unlink { task_id, link_id })
        }
        other => Err(usage(format!("unknown execution command {other:?}"))),
    }
}

/// `result <task-id>` (sync) with mutually exclusive `--check` / `--status`.
fn parse_result(scanner: &mut Scanner) -> Result<LocalCommand, CliError> {
    let task_id = task_positional(scanner, "result <task-id>")?;
    let mut raw = RawArgs::parse(scanner, "result", flagsets::RESULT)?;
    let check = raw.flag("--check");
    let status = raw.flag("--status");
    raw.finish("result")?;
    match (check, status) {
        (true, true) => Err(usage("--check and --status cannot be combined")),
        (true, false) => Ok(LocalCommand::ResultCheck { task_id }),
        (false, true) => Ok(LocalCommand::ResultStatus { task_id }),
        (false, false) => Ok(LocalCommand::ResultSync { task_id }),
    }
}

fn task_positional(scanner: &mut Scanner, missing: &str) -> Result<TaskId, CliError> {
    let raw = take_target(scanner, missing)?;
    Ok(TaskId::new(task_target(&raw)?))
}
