//! Parser for the execution-local commands (`progress`, `done`, `result`).
//!
//! These commands never reach the Hub: they write one request to the Worker control socket,
//! so their grammar is kept apart from the Hub setup and administration commands.

use myrlet_protocol::{LocalCommand, TaskId};

use super::{usage, RawArgs, Scanner};
use crate::CliError;

/// `context show`, `context prompts read`, or `context skills read`.
pub(super) fn parse_context(scanner: &mut Scanner) -> Result<LocalCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("show") => {
            let mut raw = RawArgs::parse(scanner)?;
            let task_id = raw.positional("context show <task-id>")?;
            raw.finish("context show")?;
            Ok(LocalCommand::ContextShow {
                task_id: TaskId::new(task_id),
            })
        }
        Some("prompts") => {
            if scanner.take_token().as_deref() != Some("read") {
                return Err(usage("context prompts requires read"));
            }
            let mut raw = RawArgs::parse(scanner)?;
            let task_id = raw.positional("context prompts read <task-id> [name]")?;
            let name = raw.optional_positional();
            let cursor = raw.single("--cursor")?;
            raw.finish("context prompts read")?;
            Ok(LocalCommand::ContextPromptsRead {
                task_id: TaskId::new(task_id),
                name,
                cursor,
            })
        }
        Some("skills") => {
            if scanner.take_token().as_deref() != Some("read") {
                return Err(usage("context skills requires read"));
            }
            let mut raw = RawArgs::parse(scanner)?;
            let task_id = raw.positional("context skills read <task-id> <name> [path]")?;
            let name = raw.positional("context skills read <task-id> <name> [path]")?;
            let path = raw.optional_positional();
            let cursor = raw.single("--cursor")?;
            raw.finish("context skills read")?;
            Ok(LocalCommand::ContextSkillsRead {
                task_id: TaskId::new(task_id),
                name,
                path,
                cursor,
            })
        }
        Some(other) => Err(usage(format!("unknown context command {other:?}"))),
        None => Err(usage("context requires show, prompts read, or skills read")),
    }
}

/// `progress sync <task-id>`; the CLI supplies neither a path nor a report body.
pub(super) fn parse_progress(scanner: &mut Scanner) -> Result<LocalCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("sync") => {
            let mut raw = RawArgs::parse(scanner)?;
            let task_id = raw.positional("progress sync <task-id>")?;
            raw.finish("progress sync")?;
            Ok(LocalCommand::ProgressSync {
                task_id: TaskId::new(task_id),
            })
        }
        Some(other) => Err(usage(format!("unknown progress command {other:?}"))),
        None => Err(usage("progress requires a command")),
    }
}

/// `done <task-id>`.
pub(super) fn parse_done(scanner: &mut Scanner) -> Result<LocalCommand, CliError> {
    let mut raw = RawArgs::parse(scanner)?;
    let task_id = raw.positional("done <task-id>")?;
    raw.finish("done")?;
    Ok(LocalCommand::Done {
        task_id: TaskId::new(task_id),
    })
}

/// `result check|sync|status <task-id>`; every operation names its Task.
pub(super) fn parse_result(scanner: &mut Scanner) -> Result<LocalCommand, CliError> {
    let operation = scanner
        .take_token()
        .ok_or_else(|| usage("result requires check, sync, or status"))?;
    let mut raw = RawArgs::parse(scanner)?;
    let task_id = raw.positional("result <operation> <task-id>")?;
    raw.finish(&format!("result {operation}"))?;
    match operation.as_str() {
        "check" => Ok(LocalCommand::ResultCheck {
            task_id: TaskId::new(task_id),
        }),
        "sync" => Ok(LocalCommand::ResultSync {
            task_id: TaskId::new(task_id),
        }),
        "status" => Ok(LocalCommand::ResultStatus {
            task_id: TaskId::new(task_id),
        }),
        other => Err(usage(format!("unknown result command {other:?}"))),
    }
}

/// `deliverable artifact add|remove` or `deliverable link add|remove`.
pub(super) fn parse_deliverable(scanner: &mut Scanner) -> Result<LocalCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("artifact") => match scanner.take_token().as_deref() {
            Some("add") => {
                let mut raw = RawArgs::parse(scanner)?;
                let task_id = raw.positional("deliverable artifact add <task-id> <path>")?;
                let path = raw.positional("deliverable artifact add <task-id> <path>")?;
                raw.finish("deliverable artifact add")?;
                Ok(LocalCommand::DeliverableArtifactAdd {
                    task_id: TaskId::new(task_id),
                    path,
                })
            }
            Some("remove") => {
                let mut raw = RawArgs::parse(scanner)?;
                let task_id =
                    raw.positional("deliverable artifact remove <task-id> <artifact-id>")?;
                let artifact_id =
                    raw.positional("deliverable artifact remove <task-id> <artifact-id>")?;
                raw.finish("deliverable artifact remove")?;
                Ok(LocalCommand::DeliverableArtifactRemove {
                    task_id: TaskId::new(task_id),
                    artifact_id,
                })
            }
            Some(other) => Err(usage(format!(
                "unknown deliverable artifact command {other:?}"
            ))),
            None => Err(usage("deliverable artifact requires add or remove")),
        },
        Some("link") => match scanner.take_token().as_deref() {
            Some("add") => {
                let mut raw = RawArgs::parse(scanner)?;
                let task_id = raw.positional("deliverable link add <task-id> <url> [--title]")?;
                let url = raw.positional("deliverable link add <task-id> <url> [--title]")?;
                let title = raw.single("--title")?;
                raw.finish("deliverable link add")?;
                Ok(LocalCommand::DeliverableLinkAdd {
                    task_id: TaskId::new(task_id),
                    url,
                    title,
                })
            }
            Some("remove") => {
                let mut raw = RawArgs::parse(scanner)?;
                let task_id = raw.positional("deliverable link remove <task-id> <link-id>")?;
                let link_id = raw.positional("deliverable link remove <task-id> <link-id>")?;
                raw.finish("deliverable link remove")?;
                Ok(LocalCommand::DeliverableLinkRemove {
                    task_id: TaskId::new(task_id),
                    link_id,
                })
            }
            Some(other) => Err(usage(format!("unknown deliverable link command {other:?}"))),
            None => Err(usage("deliverable link requires add or remove")),
        },
        Some(other) => Err(usage(format!("unknown deliverable command {other:?}"))),
        None => Err(usage("deliverable requires artifact or link")),
    }
}
