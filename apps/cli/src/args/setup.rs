//! Parser for Worker-local setup commands.

use crate::CliError;

use super::{flagsets, unknown_choice, usage, Command, RawArgs, Scanner};

/// `check config` validates the Worker configuration in place.
pub(super) fn parse_check(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner, "check", &[])?;
    let target = raw.positional("check")?;
    if target != "config" {
        return Err(unknown_choice("check target", &target, &["config"]));
    }
    raw.finish("check config")?;
    Ok(Command::CheckConfig)
}

/// `pair [--hub-url <url>] [--worker-id <id>]` reads the enrollment code only from stdin.
pub(super) fn parse_pair(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner, "pair", flagsets::PAIR)?;
    if raw.present("--code") {
        return Err(usage(
            "pair reads the enrollment code from stdin, not --code",
        ));
    }
    let hub_url = raw.single("--hub-url")?;
    let worker_id = raw.single("--worker-id")?;
    raw.finish("pair")?;
    Ok(Command::Pair { hub_url, worker_id })
}
