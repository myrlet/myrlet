//! `approve`, `rotate`, and `revoke` resolution over typed locators.

use super::super::locator::Target;
use super::super::{usage, AuthCommand};
use super::helpers::{require_local, unsupported};
use crate::CliError;

pub(crate) fn approve(target: Target, local: bool) -> Result<AuthCommand, CliError> {
    match target {
        Target::Worker(_) if local => Err(usage(
            "`--local` is not valid with approve; Worker approval uses the Hub API",
        )),
        Target::Worker(id) => Ok(AuthCommand::ApproveWorker { id }),
        other => Err(unsupported("approve", &other, "worker:<id>")),
    }
}

pub(crate) fn rotate(target: Target, local: bool) -> Result<AuthCommand, CliError> {
    match target {
        Target::Worker(_) if local => Err(usage(
            "`--local` is only valid with rotate webtoken or rotate password; Worker rotation \
             uses the Hub API",
        )),
        Target::Worker(id) => Ok(AuthCommand::RotateWorker { id }),
        Target::WebToken => Ok(AuthCommand::RotateWebToken { local }),
        Target::Password if local => Ok(AuthCommand::RotateWebPassword),
        Target::Password => Err(require_local("rotate password")),
        other => Err(unsupported(
            "rotate",
            &other,
            "worker:<id>, webtoken, or password",
        )),
    }
}

/// `revoke <target>` or `revoke --all --local`; clap guarantees exactly one of the two.
pub(crate) fn revoke(target: Option<Target>, local: bool) -> Result<AuthCommand, CliError> {
    match target {
        None if local => Ok(AuthCommand::RevokeAll),
        None => Err(require_local("revoke --all")),
        Some(Target::Worker(_)) if local => Err(usage(
            "`--local` is only valid with revoke credential:<id> or revoke --all; Worker \
             revocation uses the Hub API",
        )),
        Some(Target::Worker(id)) => Ok(AuthCommand::RevokeWorker { id }),
        Some(Target::Credential(credential_id)) => Ok(AuthCommand::RevokeCredential {
            credential_id,
            local,
        }),
        Some(other) => Err(unsupported(
            "revoke",
            &other,
            "worker:<id>, credential:<id>, or --all --local",
        )),
    }
}
