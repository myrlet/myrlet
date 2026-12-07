//! Parser for Hub setup/administration commands (`stats`, `policy`, `capabilities`,
//! `spaces`, `events`).

use myrlet_protocol::is_space_id;

use super::{
    flagsets, unknown_subcommand, usage, BindingsCommand, PromptsCommand, RawArgs, Scanner,
    SetupCommand, SkillsCommand, SpacesCommand,
};
use crate::CliError;

const SPACES_COMMANDS: &[&str] = &["list", "show", "add", "update", "remove"];
const CAPABILITIES_COMMANDS: &[&str] = &["list", "add", "remove"];
const POLICY_COMMANDS: &[&str] = &["show", "set"];
const EVENTS_COMMANDS: &[&str] = &["watch"];
const PROMPTS_COMMANDS: &[&str] = &["list", "read", "put"];
const SKILLS_COMMANDS: &[&str] = &["list", "read", "put"];
const BINDINGS_COMMANDS: &[&str] = &["show", "set"];

pub(super) fn parse_spaces(scanner: &mut Scanner) -> Result<SpacesCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner, "spaces list", &[])?.finish("spaces list")?;
            Ok(SpacesCommand::List)
        }
        Some("show") => {
            let mut raw = RawArgs::parse(scanner, "spaces show", &[])?;
            let id = raw.positional("spaces show <id>")?;
            raw.finish("spaces show")?;
            Ok(SpacesCommand::Show { id })
        }
        Some("add") => {
            let mut raw = RawArgs::parse(scanner, "spaces add", flagsets::SPACES_NAME)?;
            let id = validate_id(raw.positional("spaces add <id>")?)?;
            let name = raw.required("--name")?;
            raw.finish("spaces add")?;
            Ok(SpacesCommand::Add { id, name })
        }
        Some("update") => {
            let mut raw = RawArgs::parse(scanner, "spaces update", flagsets::SPACES_NAME)?;
            let id = validate_id(raw.positional("spaces update <id>")?)?;
            let name = raw.single("--name")?;
            raw.finish("spaces update")?;
            if name.is_none() {
                return Err(usage("spaces update requires --name"));
            }
            Ok(SpacesCommand::Update { id, name })
        }
        Some("remove") => {
            let mut raw = RawArgs::parse(scanner, "spaces remove", &[])?;
            let id = validate_id(raw.positional("spaces remove <id>")?)?;
            raw.finish("spaces remove")?;
            Ok(SpacesCommand::Remove { id })
        }
        Some(other) => Err(unknown_subcommand("spaces", other, SPACES_COMMANDS)),
        None => Err(usage(
            "spaces requires list, show, add, update, or remove".to_string(),
        )),
    }
}

fn validate_id(id: String) -> Result<String, CliError> {
    if !is_space_id(&id) {
        return Err(usage(format!(
            "space id must be an ASCII token of at most 64 characters, got {id:?}"
        )));
    }
    Ok(id)
}

pub(super) fn parse_stats(scanner: &mut Scanner) -> Result<SetupCommand, CliError> {
    RawArgs::parse(scanner, "stats", &[])?.finish("stats")?;
    Ok(SetupCommand::Stats)
}

/// `capabilities list` or `capabilities add|remove`.
pub(super) fn parse_capabilities(scanner: &mut Scanner) -> Result<SetupCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner, "capabilities list", &[])?.finish("capabilities list")?;
            Ok(SetupCommand::CapabilitiesList)
        }
        Some("add") => {
            let mut raw = RawArgs::parse(scanner, "capabilities add", flagsets::CAPABILITIES_ADD)?;
            let name = raw.positional("capabilities add <name>")?;
            let description = raw.required("--description")?;
            raw.finish("capabilities add")?;
            Ok(SetupCommand::CapabilitiesAdd { name, description })
        }
        Some("remove") => {
            let mut raw = RawArgs::parse(scanner, "capabilities remove", &[])?;
            let name = raw.positional("capabilities remove <name>")?;
            raw.finish("capabilities remove")?;
            Ok(SetupCommand::CapabilitiesRemove { name })
        }
        Some(other) => Err(unknown_subcommand(
            "capabilities",
            other,
            CAPABILITIES_COMMANDS,
        )),
        None => Err(CliError::Usage(
            "capabilities requires list, add, or remove".to_string(),
        )),
    }
}

/// `policy show` or `policy set [--auto-approve <bool>]`.
pub(super) fn parse_policy(scanner: &mut Scanner) -> Result<SetupCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("show") => {
            RawArgs::parse(scanner, "policy show", &[])?.finish("policy show")?;
            Ok(SetupCommand::PolicyShow)
        }
        Some("set") => {
            let mut raw = RawArgs::parse(scanner, "policy set", flagsets::POLICY_SET)?;
            let auto_approve = raw.boolean("--auto-approve")?;
            raw.finish("policy set")?;
            let auto_approve =
                auto_approve.ok_or_else(|| usage("policy set requires --auto-approve"))?;
            Ok(SetupCommand::PolicySet { auto_approve })
        }
        Some(other) => Err(unknown_subcommand("policy", other, POLICY_COMMANDS)),
        None => Err(CliError::Usage("policy requires show or set".to_string())),
    }
}

pub(super) fn parse_events(scanner: &mut Scanner) -> Result<SetupCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("watch") => {
            let mut raw = RawArgs::parse(scanner, "events watch", flagsets::EVENTS_WATCH)?;
            let cursor = raw.number::<u64>("--cursor")?;
            let limit = raw.number::<usize>("--limit")?;
            raw.finish("events watch")?;
            Ok(SetupCommand::EventsWatch { cursor, limit })
        }
        Some(other) => Err(unknown_subcommand("events", other, EVENTS_COMMANDS)),
        None => Err(CliError::Usage("events requires a command".to_string())),
    }
}

pub(super) fn parse_prompts(scanner: &mut Scanner) -> Result<PromptsCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner, "prompts list", &[])?.finish("prompts list")?;
            Ok(PromptsCommand::List)
        }
        Some("read") => {
            let mut raw = RawArgs::parse(scanner, "prompts read", &[])?;
            let name = raw.positional("prompts read <name>")?;
            raw.finish("prompts read")?;
            Ok(PromptsCommand::Read { name })
        }
        Some("put") => {
            let mut raw = RawArgs::parse(scanner, "prompts put", flagsets::PROMPTS_PUT)?;
            let name = raw.positional("prompts put <name> --file <path>")?;
            let file = raw.required("--file")?;
            raw.finish("prompts put")?;
            Ok(PromptsCommand::Put { name, file })
        }
        Some(other) => Err(unknown_subcommand("prompts", other, PROMPTS_COMMANDS)),
        None => Err(usage("prompts requires list, read, or put")),
    }
}

pub(super) fn parse_skills(scanner: &mut Scanner) -> Result<SkillsCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner, "skills list", &[])?.finish("skills list")?;
            Ok(SkillsCommand::List)
        }
        Some("read") => {
            let mut raw = RawArgs::parse(scanner, "skills read", &[])?;
            let name = raw.positional("skills read <name>")?;
            raw.finish("skills read")?;
            Ok(SkillsCommand::Read { name })
        }
        Some("put") => {
            let mut raw = RawArgs::parse(scanner, "skills put", &[])?;
            let name = raw.positional("skills put <name> <directory>")?;
            let directory = raw.positional("skills put <name> <directory>")?;
            raw.finish("skills put")?;
            Ok(SkillsCommand::Put { name, directory })
        }
        Some(other) => Err(unknown_subcommand("skills", other, SKILLS_COMMANDS)),
        None => Err(usage("skills requires list, read, or put")),
    }
}

pub(super) fn parse_bindings(scanner: &mut Scanner) -> Result<BindingsCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("show") => {
            let mut raw = RawArgs::parse(scanner, "bindings show", &[])?;
            let scope = raw.positional("bindings show <scope>")?;
            raw.finish("bindings show")?;
            Ok(BindingsCommand::Show { scope })
        }
        Some("set") => {
            let mut raw = RawArgs::parse(scanner, "bindings set", flagsets::BINDINGS_SET)?;
            let scope = raw.positional("bindings set <scope>")?;
            let prompts = raw.list("--prompt");
            let skills = raw.list("--skill");
            raw.finish("bindings set")?;
            Ok(BindingsCommand::Set {
                scope,
                prompts,
                skills,
            })
        }
        Some(other) => Err(unknown_subcommand("bindings", other, BINDINGS_COMMANDS)),
        None => Err(usage("bindings requires show or set")),
    }
}
