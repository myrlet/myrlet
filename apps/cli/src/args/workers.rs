//! Parser for `workers` administration subcommands.

use super::{parse_permission_tier, usage, RawArgs, Scanner, WorkersCommand};
use crate::CliError;

pub(super) fn parse(scanner: &mut Scanner) -> Result<WorkersCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner)?.finish("workers list")?;
            Ok(WorkersCommand::List)
        }
        Some("show") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = raw.positional("workers show <id>")?;
            raw.finish("workers show")?;
            Ok(WorkersCommand::Show { id })
        }
        Some("enroll") => {
            let mut raw = RawArgs::parse(scanner)?;
            let ttl_seconds = raw.number::<u64>("--ttl-seconds")?;
            let suggested_worker_id = raw.single("--suggested-worker-id")?;
            raw.finish("workers enroll")?;
            Ok(WorkersCommand::Enroll {
                ttl_seconds,
                suggested_worker_id,
            })
        }
        Some("rotate") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = raw.positional("workers rotate <id>")?;
            raw.finish("workers rotate")?;
            Ok(WorkersCommand::Rotate { id })
        }
        Some("revoke") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = raw.positional("workers revoke <id>")?;
            raw.finish("workers revoke")?;
            Ok(WorkersCommand::Revoke { id })
        }
        Some("approve") => {
            let mut raw = RawArgs::parse(scanner)?;
            let id = raw.positional("workers approve <id>")?;
            raw.finish("workers approve")?;
            Ok(WorkersCommand::Approve { id })
        }
        Some("update") => parse_update(scanner),
        Some(other) => Err(CliError::Usage(format!(
            "unknown workers command {other:?}"
        ))),
        None => Err(CliError::Usage("workers requires a command".to_string())),
    }
}

/// `workers update <id> [--permission-tier worker|owner] [--name <n>] [--role <r>]...`.
///
/// Any present attribute is written; an omitted one keeps its stored value.
fn parse_update(scanner: &mut Scanner) -> Result<WorkersCommand, CliError> {
    let mut raw = RawArgs::parse(scanner)?;
    let id = raw.positional("workers update <id>")?;
    let permission_tier = raw
        .single("--permission-tier")?
        .map(|tier| parse_permission_tier(&tier))
        .transpose()?;
    let name = raw.single("--name")?;
    let roles = raw.present("--role").then(|| raw.list("--role"));
    raw.finish("workers update")?;
    if permission_tier.is_none() && name.is_none() && roles.is_none() {
        return Err(usage(
            "workers update requires --permission-tier, --name, and/or --role",
        ));
    }
    Ok(WorkersCommand::Update {
        id,
        permission_tier,
        name,
        roles,
    })
}
