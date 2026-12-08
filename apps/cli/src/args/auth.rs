//! Parser for the administration commands: `login`/`logout`/`whoami`, `enroll`,
//! `approve`, `deny`, `rotate`, and `revoke`.
//!
//! Commands that can run as Hub-local Root accept `--local`; the executor then connects only
//! to `$MYRLET_HOME/hub/admin.sock` and never builds an HTTP client.

use super::{
    classify, flagsets, short_token, usage, worker_id, AuthCommand, Command, RawArgs, Resource,
    Scanner,
};
use crate::CliError;

/// `login`, `logout`, or `whoami`: no target and no flags.
pub(super) fn parse_simple(
    scanner: &mut Scanner,
    command: AuthCommand,
    label: &str,
) -> Result<Command, CliError> {
    RawArgs::parse(scanner, label, &[])?.finish(label)?;
    Ok(Command::Auth(command))
}

pub(super) fn parse_enroll(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner, "enroll", flagsets::ENROLL)?;
    let ttl_seconds = raw.number::<u64>("--ttl-seconds")?;
    let suggested_worker_id = raw.single("--suggested-worker-id")?;
    raw.finish("enroll")?;
    Ok(Command::Auth(AuthCommand::Enroll {
        ttl_seconds,
        suggested_worker_id,
    }))
}

pub(super) fn parse_approve(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner, "approve", flagsets::LOCAL_SWITCH)?;
    let local = raw.flag("--local");
    let target = raw.positional("approve worker:<id> or device:<request-id>")?;
    raw.finish("approve")?;
    match classify(&target) {
        Resource::Worker(id) => {
            if local {
                return Err(usage(
                    "`--local` is only valid with approve device:<request-id>; Worker approval \
                     uses the Hub API",
                ));
            }
            Ok(Command::Auth(AuthCommand::ApproveWorker {
                id: worker_id(id)?,
            }))
        }
        Resource::Device(request_id) => Ok(Command::Auth(AuthCommand::ApproveDevice {
            request_id: short_token("device request ID", request_id)?,
            local,
        })),
        other => Err(unsupported(
            "approve",
            other.label(),
            "worker:<id> or device:<request-id>",
        )),
    }
}

pub(super) fn parse_deny(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner, "deny", flagsets::LOCAL_SWITCH)?;
    let local = raw.flag("--local");
    let target = raw.positional("deny device:<request-id>")?;
    raw.finish("deny")?;
    match classify(&target) {
        Resource::Device(request_id) => Ok(Command::Auth(AuthCommand::DenyDevice {
            request_id: short_token("device request ID", request_id)?,
            local,
        })),
        other => Err(unsupported("deny", other.label(), "device:<request-id>")),
    }
}

pub(super) fn parse_rotate(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner, "rotate", flagsets::LOCAL_SWITCH)?;
    let local = raw.flag("--local");
    let target = raw.positional("rotate worker:<id>, web-token, or password")?;
    raw.finish("rotate")?;
    match classify(&target) {
        Resource::Worker(id) => {
            if local {
                return Err(usage(
                    "`--local` is only valid with rotate web-token or rotate password; Worker \
                     rotation uses the Hub API",
                ));
            }
            Ok(Command::Auth(AuthCommand::RotateWorker {
                id: worker_id(id)?,
            }))
        }
        Resource::WebToken => Ok(Command::Auth(AuthCommand::RotateWebToken { local })),
        Resource::Password => {
            if !local {
                return Err(usage(
                    "rotate password is a Hub-local Root operation and requires --local; run it \
                     on the Hub host as the OS administrator",
                ));
            }
            Ok(Command::Auth(AuthCommand::RotateWebPassword))
        }
        other => Err(unsupported(
            "rotate",
            other.label(),
            "worker:<id>, web-token, or password",
        )),
    }
}

pub(super) fn parse_revoke(scanner: &mut Scanner) -> Result<Command, CliError> {
    let mut raw = RawArgs::parse(scanner, "revoke", flagsets::REVOKE)?;
    let local = raw.flag("--local");
    let all = raw.flag("--all");
    let target = raw.optional_positional();
    raw.finish("revoke")?;
    match (all, target) {
        (true, Some(target)) => Err(usage(format!(
            "revoke --all takes no target, got {target:?}"
        ))),
        (true, None) => {
            if !local {
                return Err(usage(
                    "revoke --all is a Hub-local Root operation and requires --local; run it on \
                     the Hub host as the OS administrator",
                ));
            }
            Ok(Command::Auth(AuthCommand::RevokeAll))
        }
        (false, None) => Err(usage(
            "revoke requires worker:<id>, credential:<id>, or --all --local",
        )),
        (false, Some(target)) => match classify(&target) {
            Resource::Worker(id) => {
                if local {
                    return Err(usage(
                        "`--local` is only valid with revoke credential:<id> or revoke --all; \
                         Worker revocation uses the Hub API",
                    ));
                }
                Ok(Command::Auth(AuthCommand::RevokeWorker {
                    id: worker_id(id)?,
                }))
            }
            Resource::Credential(credential_id) => {
                Ok(Command::Auth(AuthCommand::RevokeCredential {
                    credential_id: short_token("credential ID", credential_id)?,
                    local,
                }))
            }
            other => Err(unsupported(
                "revoke",
                other.label(),
                "worker:<id>, credential:<id>, or --all --local",
            )),
        },
    }
}

/// A typed command/target pair that does not exist.
fn unsupported(command: &str, target: &str, accepted: &str) -> CliError {
    usage(format!(
        "`{command}` does not accept a {target} target; expected {accepted}"
    ))
}
