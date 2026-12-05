//! Executes parsed commands against the Hub client and renders output.
//!
//! The entry point stays here; each command domain executes in its own submodule.

use std::fs;
use std::io::{self, Write};

use myrlet_client::{Client, ClientError};
use myrlet_protocol::load_worker_credentials;

use crate::args::Command;
use crate::CliError;

mod context;
mod local;
mod setup;
mod tasks;
mod watch;
mod workers;
mod workspaces;

use local::run_local;

/// Environment access shared by every command.
pub struct Env<'a> {
    pub hub_url: &'a str,
    pub hub_ca_file: Option<&'a str>,
    pub admin_token: Option<&'a str>,
    pub home: Option<&'a str>,
}

/// Execute one command, writing structured output to `stdout`.
pub async fn execute<W: Write>(
    env: &Env<'_>,
    command: Command,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        Command::Help => Ok(()),
        Command::Local(command) => run_local(env, command, json, stdout),
        Command::Tasks(command) => {
            let client = authorize(env, command.requires_admin(), command.label())?;
            tasks::execute(&client, command, json, stdout).await
        }
        Command::Workers(command) => {
            let client = authorize(env, command.requires_admin(), command.label())?;
            workers::execute(&client, command, json, stdout).await
        }
        Command::Setup(command) => {
            let client = authorize(env, command.requires_admin(), command.label())?;
            setup::execute(&client, command, json, stdout).await
        }
    }
}

/// Select the credential a command presents.
///
/// Admin commands use `MYRLET_ADMIN_TOKEN` and never fall back to a Worker credential.
/// Worker and Owner commands use the Hub-issued Worker credential from `MYRLET_HOME`,
/// unless an Admin token is present, in which case the Admin credential is preferred and
/// gains the full administration surface. The CLI never inspects or selects a permission
/// tier; the Hub decides.
fn authorize(env: &Env<'_>, requires_admin: bool, label: &str) -> Result<Client, CliError> {
    let bearer = if requires_admin {
        env.admin_token.map(str::to_string).ok_or_else(|| {
            CliError::Usage(format!(
                "{label} requires MYRLET_ADMIN_TOKEN (Admin credential)"
            ))
        })?
    } else if let Some(token) = env.admin_token {
        token.to_string()
    } else {
        worker_credential(env)?
    };
    Client::new_with_ca(
        env.hub_url,
        bearer,
        env.hub_ca_file.map(std::path::Path::new),
    )
    .map_err(|error| CliError::Runtime(error.to_string()))
}

/// Read the Worker's own Hub-issued credential from `MYRLET_HOME`, failing closed.
fn worker_credential(env: &Env<'_>) -> Result<String, CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "a Worker or Owner command needs MYRLET_HOME (for worker/credentials.json) or \
             MYRLET_ADMIN_TOKEN"
                .to_string(),
        )
    })?;
    let home = resolve_home(home)?;
    load_worker_credentials(&home.worker_credentials())
        .map(|credentials| credentials.credential)
        .map_err(|error| CliError::Runtime(error.to_string()))
}

fn resolve_home(home: &str) -> Result<myrlet_protocol::MyrletHome, CliError> {
    myrlet_protocol::MyrletHome::resolve(Some(std::path::Path::new(home)))
        .map_err(|error| CliError::Runtime(error.to_string()))
}

pub(super) fn new_key() -> String {
    format!("myrlet-{}", uuid::Uuid::new_v4().simple())
}

pub(super) fn runtime(error: ClientError) -> CliError {
    CliError::Runtime(client_error_message(&error))
}

/// Render one client failure, appending the Hub's structured remediation fields.
fn client_error_message(error: &ClientError) -> String {
    let mut message = error.to_string();
    if let ClientError::Http {
        hint, field, param, ..
    } = error
    {
        for (label, value) in [("hint", hint), ("field", field), ("param", param)] {
            if let Some(value) = value {
                message.push_str(&format!(
                    "\n{label}: {}",
                    crate::output::sanitize_terminal(value)
                ));
            }
        }
    }
    message
}

/// Map a submit/retry/import failure whose outcome may be unknown.
///
/// Re-running such a request can create a duplicate Task, so the exact key used is
/// always reported for the operator to retry with. Ambiguous outcomes are transport
/// failures, an undecodable success response, request timeouts, rate limits, and
/// server-side failures; a definitive rejection (4xx) needs no hint. No automatic
/// retry happens here.
pub(super) fn runtime_idempotent(error: ClientError, key: &str) -> CliError {
    if error_may_have_committed(&error) {
        CliError::Runtime(format!(
            "{}\nthe outcome is uncertain; retry with --idempotency-key {key}",
            client_error_message(&error)
        ))
    } else {
        CliError::Runtime(client_error_message(&error))
    }
}

fn error_may_have_committed(error: &ClientError) -> bool {
    match error {
        ClientError::Transport(_) | ClientError::Decode(_) => true,
        ClientError::Http { status, .. } => matches!(*status, 408 | 429) || *status >= 500,
        ClientError::InvalidUrl(_)
        | ClientError::InvalidArgument(_)
        | ClientError::CursorExpired
        | ClientError::Unauthorized
        | ClientError::StreamOverflow => false,
    }
}

/// Render either the serialized JSON value or the domain's human text.
pub(super) fn render<W: Write, T: serde::Serialize>(
    out: &mut W,
    value: &T,
    json: bool,
    text: impl FnOnce(&mut W) -> io::Result<()>,
) -> Result<(), CliError> {
    let result = if json {
        crate::output::to_json(out, value)
    } else {
        text(out)
    };
    result.map_err(|error| CliError::Runtime(error.to_string()))
}

pub(super) fn render_result(result: io::Result<()>) -> Result<(), CliError> {
    result.map_err(|error| CliError::Runtime(error.to_string()))
}

pub(super) fn read_json<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, CliError> {
    let text = fs::read_to_string(path)
        .map_err(|error| CliError::Runtime(format!("failed to read {path}: {error}")))?;
    serde_json::from_str(&text)
        .map_err(|error| CliError::Runtime(format!("failed to decode {path}: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(error: ClientError) -> String {
        match runtime_idempotent(error, "fixed-key-1") {
            CliError::Runtime(message) => message,
            CliError::Usage(message) => panic!("unexpected usage error: {message}"),
        }
    }

    #[test]
    fn only_ambiguous_outcomes_keep_the_idempotency_key_hint() {
        let ambiguous = [
            ClientError::Transport("connection reset".to_string()),
            ClientError::Decode("bad response body".to_string()),
            ClientError::Http {
                status: 408,
                code: "RequestTimeout".to_string(),
                message: "timed out".to_string(),
                hint: None,
                field: None,
                param: None,
                current_tier: None,
            },
            ClientError::Http {
                status: 429,
                code: "TooManyRequests".to_string(),
                message: "slow down".to_string(),
                hint: None,
                field: None,
                param: None,
                current_tier: None,
            },
            ClientError::Http {
                status: 503,
                code: "Unavailable".to_string(),
                message: "draining".to_string(),
                hint: None,
                field: None,
                param: None,
                current_tier: None,
            },
        ];
        for error in ambiguous {
            let message = message(error);
            assert!(
                message.contains("retry with --idempotency-key fixed-key-1"),
                "{message}"
            );
        }

        for status in [400, 403, 404, 409, 413] {
            let message = message(ClientError::Http {
                status,
                code: "Rejected".to_string(),
                message: "rejected".to_string(),
                hint: None,
                field: None,
                param: None,
                current_tier: None,
            });
            assert!(!message.contains("--idempotency-key"), "{message}");
        }
    }
}
