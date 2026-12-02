//! Parser for Hub setup/administration commands (`stats`, `policy`, `capabilities`,
//! `workspaces`, `events`).

use myrlet_protocol::is_workspace_id;

use super::{usage, Command, RawArgs, Scanner};
use crate::CliError;

pub(super) fn parse_workspaces(scanner: &mut Scanner) -> Result<Command, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner)?.finish("workspaces list")?;
            Ok(Command::WorkspacesList)
        }
        Some("show") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = raw.positional("workspaces show <id>")?;
            raw.finish("workspaces show")?;
            Ok(Command::WorkspacesShow { id })
        }
        Some("add") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = validate_id(raw.positional("workspaces add <id>")?)?;
            let name = raw.required("--name")?;
            let prompt = raw.single("--prompt");
            raw.finish("workspaces add")?;
            Ok(Command::WorkspacesAdd { id, name, prompt })
        }
        Some("update") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = validate_id(raw.positional("workspaces update <id>")?)?;
            let name = raw.single("--name");
            let clear_prompt = raw.flag("--clear-prompt");
            let prompt = match (raw.single("--prompt"), clear_prompt) {
                (Some(_), true) => {
                    return Err(usage("--prompt and --clear-prompt cannot be combined"))
                }
                (Some(prompt), false) => Some(Some(prompt)),
                (None, true) => Some(None),
                (None, false) => None,
            };
            raw.finish("workspaces update")?;
            if name.is_none() && prompt.is_none() {
                return Err(usage(
                    "workspaces update requires --name, --prompt, or --clear-prompt",
                ));
            }
            Ok(Command::WorkspacesUpdate { id, name, prompt })
        }
        Some("remove") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = validate_id(raw.positional("workspaces remove <id>")?)?;
            raw.finish("workspaces remove")?;
            Ok(Command::WorkspacesRemove { id })
        }
        Some(other) => Err(usage(format!("unknown workspaces command {other:?}"))),
        None => Err(usage(
            "workspaces requires list, show, add, update, or remove".to_string(),
        )),
    }
}

fn validate_id(id: String) -> Result<String, CliError> {
    if !is_workspace_id(&id) {
        return Err(usage(format!(
            "workspace id must be an ASCII token of at most 64 characters, got {id:?}"
        )));
    }
    Ok(id)
}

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
