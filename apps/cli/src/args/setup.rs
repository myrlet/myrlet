//! Parser for Hub setup/administration commands (`stats`, `policy`, `capabilities`,
//! `events`).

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
