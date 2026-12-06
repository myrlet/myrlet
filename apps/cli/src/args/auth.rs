//! Parser for the `auth` command family: remote Admin onboarding and Hub-local Root.

use myrlet_protocol::LocalAdminCommand;

use super::{unknown_subcommand, usage, RawArgs, Scanner};
use crate::CliError;

const AUTH_COMMANDS: &[&str] = &["login", "status", "logout", "devices", "web-token", "local"];
const DEVICE_COMMANDS: &[&str] = &["list", "approve", "deny", "revoke"];
const WEB_TOKEN_COMMANDS: &[&str] = &["rotate"];
const LOCAL_COMMANDS: &[&str] = &["devices", "web-token"];
const LOCAL_DEVICE_COMMANDS: &[&str] = &["list", "approve", "deny", "revoke", "revoke-all"];
const LOCAL_WEB_TOKEN_COMMANDS: &[&str] = &["create", "rotate"];

pub(super) fn parse(scanner: &mut Scanner) -> Result<super::AuthCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("login") => {
            RawArgs::parse(scanner, "auth login", &[])?.finish("auth login")?;
            Ok(super::AuthCommand::Login)
        }
        Some("status") => {
            RawArgs::parse(scanner, "auth status", &[])?.finish("auth status")?;
            Ok(super::AuthCommand::Status)
        }
        Some("logout") => {
            RawArgs::parse(scanner, "auth logout", &[])?.finish("auth logout")?;
            Ok(super::AuthCommand::Logout)
        }
        Some("devices") => parse_devices(scanner),
        Some("web-token") => match scanner.take_token().as_deref() {
            Some("rotate") => {
                RawArgs::parse(scanner, "auth web-token rotate", &[])?
                    .finish("auth web-token rotate")?;
                Ok(super::AuthCommand::WebTokenRotate)
            }
            Some(other) => Err(unknown_subcommand(
                "auth web-token",
                other,
                WEB_TOKEN_COMMANDS,
            )),
            None => Err(usage("auth web-token requires rotate")),
        },
        Some("local") => parse_local(scanner),
        Some(other) => Err(unknown_subcommand("auth", other, AUTH_COMMANDS)),
        None => Err(usage(
            "auth requires login, status, logout, devices, web-token, or local",
        )),
    }
}

fn parse_devices(scanner: &mut Scanner) -> Result<super::AuthCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner, "auth devices list", &[])?.finish("auth devices list")?;
            Ok(super::AuthCommand::DevicesList)
        }
        Some("approve") => {
            let mut raw = RawArgs::parse(scanner, "auth devices approve", &[])?;
            let request_id = raw.positional("auth devices approve <request-id>")?;
            raw.finish("auth devices approve")?;
            Ok(super::AuthCommand::DevicesApprove { request_id })
        }
        Some("deny") => {
            let mut raw = RawArgs::parse(scanner, "auth devices deny", &[])?;
            let request_id = raw.positional("auth devices deny <request-id>")?;
            raw.finish("auth devices deny")?;
            Ok(super::AuthCommand::DevicesDeny { request_id })
        }
        Some("revoke") => {
            let mut raw = RawArgs::parse(scanner, "auth devices revoke", &[])?;
            let credential_id = raw.positional("auth devices revoke <credential-id>")?;
            raw.finish("auth devices revoke")?;
            Ok(super::AuthCommand::DevicesRevoke { credential_id })
        }
        Some(other) => Err(unknown_subcommand("auth devices", other, DEVICE_COMMANDS)),
        None => Err(usage(
            "auth devices requires list, approve, deny, or revoke",
        )),
    }
}

/// The parsed local Root command family. `parse_local` decides the selection; this is the
/// only marker the executor needs, and it never builds an HTTP client.
fn parse_local(scanner: &mut Scanner) -> Result<super::AuthCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("devices") => parse_local_devices(scanner),
        Some("web-token") => match scanner.take_token().as_deref() {
            Some("create") => {
                RawArgs::parse(scanner, "auth local web-token create", &[])?
                    .finish("auth local web-token create")?;
                Ok(local_command(LocalAdminCommand::WebTokenCreate))
            }
            Some("rotate") => {
                RawArgs::parse(scanner, "auth local web-token rotate", &[])?
                    .finish("auth local web-token rotate")?;
                Ok(local_command(LocalAdminCommand::WebTokenRotate))
            }
            Some(other) => Err(unknown_subcommand(
                "auth local web-token",
                other,
                LOCAL_WEB_TOKEN_COMMANDS,
            )),
            None => Err(usage("auth local web-token requires create or rotate")),
        },
        Some(other) => Err(unknown_subcommand("auth local", other, LOCAL_COMMANDS)),
        None => Err(usage("auth local requires devices or web-token")),
    }
}

fn parse_local_devices(scanner: &mut Scanner) -> Result<super::AuthCommand, CliError> {
    match scanner.take_token().as_deref() {
        Some("list") => {
            RawArgs::parse(scanner, "auth local devices list", &[])?
                .finish("auth local devices list")?;
            Ok(local_command(LocalAdminCommand::DeviceRequestsList))
        }
        Some("revoke-all") => {
            RawArgs::parse(scanner, "auth local devices revoke-all", &[])?
                .finish("auth local devices revoke-all")?;
            Ok(local_command(LocalAdminCommand::RevokeAll))
        }
        Some("approve") => {
            let mut raw = RawArgs::parse(scanner, "auth local devices approve", &[])?;
            let request_id = raw.positional("auth local devices approve <request-id>")?;
            raw.finish("auth local devices approve")?;
            Ok(local_command(LocalAdminCommand::DeviceRequestApprove {
                request_id,
            }))
        }
        Some("deny") => {
            let mut raw = RawArgs::parse(scanner, "auth local devices deny", &[])?;
            let request_id = raw.positional("auth local devices deny <request-id>")?;
            raw.finish("auth local devices deny")?;
            Ok(local_command(LocalAdminCommand::DeviceRequestDeny {
                request_id,
            }))
        }
        Some("revoke") => {
            let mut raw = RawArgs::parse(scanner, "auth local devices revoke", &[])?;
            let credential_id = raw.positional("auth local devices revoke <credential-id>")?;
            raw.finish("auth local devices revoke")?;
            Ok(local_command(LocalAdminCommand::CredentialRevoke {
                credential_id,
            }))
        }
        Some(other) => Err(unknown_subcommand(
            "auth local devices",
            other,
            LOCAL_DEVICE_COMMANDS,
        )),
        None => Err(usage(
            "auth local devices requires list, approve, deny, revoke, or revoke-all",
        )),
    }
}

fn local_command(command: LocalAdminCommand) -> super::AuthCommand {
    super::AuthCommand::Local(super::LocalAuthCommand { command })
}
