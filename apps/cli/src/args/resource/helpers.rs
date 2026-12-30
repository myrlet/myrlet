//! Shared flag-rejection and required-value helpers for typed-locator verbs.

use super::super::locator::Target;
use super::super::usage;
use crate::CliError;

pub(crate) fn validate_webhook_header_name(raw: &str) -> Result<(), CliError> {
    if !protocol::is_webhook_header_name(raw) || protocol::is_reserved_webhook_header_name(raw) {
        return Err(usage(format!(
            "a custom webhook header name must match [A-Za-z0-9-]+ and not be reserved, got {raw:?}"
        )));
    }
    Ok(())
}

pub(crate) fn reject(form: &str, flags: &[(&str, bool)]) -> Result<(), CliError> {
    reject_except(form, flags, &[])
}

/// Report the first inapplicable flag in declaration order.
pub(super) fn reject_except(
    form: &str,
    flags: &[(&str, bool)],
    allowed: &[&str],
) -> Result<(), CliError> {
    match flags
        .iter()
        .find(|(flag, given)| *given && !allowed.contains(flag))
    {
        Some((flag, _)) => Err(usage(format!("{flag} does not apply to `{form}`"))),
        None => Ok(()),
    }
}

pub(crate) fn required<T>(value: Option<T>, form: &str, flag: &str) -> Result<T, CliError> {
    value.ok_or_else(|| usage(format!("`{form}` requires {flag}")))
}

pub(crate) fn unsupported(command: &str, target: &Target, accepted: &str) -> CliError {
    usage(format!(
        "`{command}` does not accept a {} target; expected {accepted}",
        target.label()
    ))
}

pub(crate) fn require_local(form: &str) -> CliError {
    usage(format!(
        "{form} is a Hub-local Root operation and requires --local; run it on the Hub host as \
         the OS administrator"
    ))
}
