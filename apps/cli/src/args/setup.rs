//! Parser for Hub setup/administration commands (`stats`, `policy`, `capabilities`,
//! `events`) and the execution-local commands (`progress`, `done`, `result`).

use super::{usage, Command, RawArgs, Scanner};
use crate::CliError;

pub(super) fn parse_stats(scanner: &mut Scanner) -> Result<Command, CliError> {
    RawArgs::parse(scanner)?.finish("stats")?;
    Ok(Command::Stats)
}

/// `capabilities list` or `capabilities add|remove`.
pub(super) fn parse_capabilities(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner)?.finish("capabilities list")?;
            Ok(Command::CapabilitiesList)
        }
        Some("add") => {
            let mut raw = RawArgs::parse(scanner)?;
            let name = raw.positional("capabilities add <name>")?;
            let description = raw.required("--description")?;
            raw.finish("capabilities add")?;
            Ok(Command::CapabilitiesAdd { name, description })
        }
        Some("remove") => {
            let mut raw = RawArgs::parse(scanner)?;
            let name = raw.positional("capabilities remove <name>")?;
            raw.finish("capabilities remove")?;
            Ok(Command::CapabilitiesRemove { name })
        }
        Some(other) => Err(CliError::Usage(format!(
            "unknown capabilities command {other:?}"
        ))),
        None => Err(CliError::Usage(
            "capabilities requires list, add, or remove".to_string(),
        )),
    }
}

/// `policy show` or `policy set [--auto-approve <bool>]`.
pub(super) fn parse_policy(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("show") => {
            RawArgs::parse(scanner)?.finish("policy show")?;
            Ok(Command::PolicyShow)
        }
        Some("set") => {
            let mut raw = RawArgs::parse(scanner)?;
            let auto_approve = raw.boolean("--auto-approve")?;
            raw.finish("policy set")?;
            if auto_approve.is_none() {
                return Err(usage("policy set requires --auto-approve"));
            }
            Ok(Command::PolicySet { auto_approve })
        }
        Some(other) => Err(CliError::Usage(format!("unknown policy command {other:?}"))),
        None => Err(CliError::Usage("policy requires show or set".to_string())),
    }
}

pub(super) fn parse_events(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("watch") => {
            let mut raw = RawArgs::parse(scanner)?;
            let cursor = raw.number::<u64>("--cursor")?;
            let limit = raw.number::<usize>("--limit")?;
            raw.finish("events watch")?;
            Ok(Command::EventsWatch { cursor, limit })
        }
        Some(other) => Err(CliError::Usage(format!("unknown events command {other:?}"))),
        None => Err(CliError::Usage("events requires a command".to_string())),
    }
}

/// `progress sync <task-id>`; the CLI supplies neither a path nor a report body.
pub(super) fn parse_progress(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("sync") => {
            let mut raw = RawArgs::parse(scanner)?;
            let task_id = raw.positional("progress sync <task-id>")?;
            raw.finish("progress sync")?;
            Ok(Command::ProgressSync { task_id })
        }
        Some(other) => Err(usage(format!("unknown progress command {other:?}"))),
        None => Err(usage("progress requires a command")),
    }
}

/// `done <task-id>`.
pub(super) fn parse_done(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner)?;
    let task_id = raw.positional("done <task-id>")?;
    raw.finish("done")?;
    Ok(Command::Done { task_id })
}

/// `result check|sync|status <task-id>`; every operation names its Task.
pub(super) fn parse_result(scanner: &mut Scanner) -> Result<Command, CliError> {
    let operation = scanner
        .take_token()
        .ok_or_else(|| usage("result requires check, sync, or status"))?;
    let mut raw = RawArgs::parse(scanner)?;
    let task_id = raw.positional("result <operation> <task-id>")?;
    raw.finish(&format!("result {operation}"))?;
    match operation.as_str() {
        "check" => Ok(Command::ResultCheck { task_id }),
        "sync" => Ok(Command::ResultSync { task_id }),
        "status" => Ok(Command::ResultStatus { task_id }),
        other => Err(usage(format!("unknown result command {other:?}"))),
    }
}
