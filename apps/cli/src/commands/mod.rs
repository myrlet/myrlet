//! Executes parsed commands against the Hub client and renders output.
//!
//! The entry point stays here; each command domain executes in its own submodule.

use std::fs;
use std::io::{self, Write};

use myrlet_client::{Client, ClientError, NativeTransport};
use myrlet_protocol::load_worker_credentials;

use crate::args::Command;
use crate::CliError;

mod local;
mod setup;
mod tasks;
mod watch;
mod workers;
mod workspaces;

use local::{local_only, run_local};

type NativeClient = Client<NativeTransport>;

/// Environment access shared by every command.
pub struct Env<'a> {
    pub hub_url: &'a str,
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
    if local_only(&command).is_some() {
        return run_local(env, command, json, stdout);
    }
    let client = authorize(env, &command)?;
    match command {
        Command::Help => Ok(()),
        command @ (Command::TasksList { .. }
        | Command::TasksShow { .. }
        | Command::TasksTree { .. }
        | Command::TasksActivity { .. }
        | Command::TasksEligibility { .. }
        | Command::TasksSubmit { .. }
        | Command::TasksRetry { .. }
        | Command::TasksImport { .. }
        | Command::TasksUpdate { .. }
        | Command::TasksCancel { .. }
        | Command::TasksFinish { .. }
        | Command::TasksTake { .. }) => tasks::execute(&client, command, json, stdout).await,
        command @ (Command::WorkersList
        | Command::WorkersShow { .. }
        | Command::WorkersEnroll { .. }
        | Command::WorkersRotate { .. }
        | Command::WorkersRevoke { .. }
        | Command::WorkersApprove { .. }
        | Command::WorkersUpdate { .. }) => workers::execute(&client, command, json, stdout).await,
        command @ (Command::PolicyShow
        | Command::PolicySet { .. }
        | Command::CapabilitiesList
        | Command::CapabilitiesAdd { .. }
        | Command::CapabilitiesRemove { .. }
        | Command::Stats
        | Command::EventsWatch { .. }) => setup::execute(&client, command, json, stdout).await,
        command @ (Command::WorkspacesList
        | Command::WorkspacesShow { .. }
        | Command::WorkspacesAdd { .. }
        | Command::WorkspacesUpdate { .. }
        | Command::WorkspacesRemove { .. }) => {
            workspaces::execute(&client, command, json, stdout).await
        }
        Command::ContextShow { .. }
        | Command::ProgressSync { .. }
        | Command::Done { .. }
        | Command::ResultCheck { .. }
        | Command::ResultSync { .. }
        | Command::ResultStatus { .. } => unreachable!("local commands are handled above"),
    }
}

/// Select the credential a command presents.
///
/// Admin commands use `MYRLET_ADMIN_TOKEN` and never fall back to a Worker credential.
/// Worker and Owner commands use the Hub-issued Worker credential from `MYRLET_HOME`,
/// unless an Admin token is present, in which case the Admin credential is preferred and
/// gains the full administration surface. The CLI never inspects or selects a permission
/// tier; the Hub decides.
fn authorize(env: &Env<'_>, command: &Command) -> Result<NativeClient, CliError> {
    let bearer = if command.requires_admin() {
        env.admin_token.map(str::to_string).ok_or_else(|| {
            CliError::Usage(format!(
                "{command_label} requires MYRLET_ADMIN_TOKEN (Admin credential)",
                command_label = command.label()
            ))
        })?
    } else if let Some(token) = env.admin_token {
        token.to_string()
    } else {
        worker_credential(env)?
    };
    Client::new(env.hub_url, bearer).map_err(|error| CliError::Runtime(error.to_string()))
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

impl Command {
    /// Whether this command is Admin-only (Worker and system administration).
    fn requires_admin(&self) -> bool {
        matches!(
            self,
            Command::WorkersEnroll { .. }
                | Command::WorkersRotate { .. }
                | Command::WorkersRevoke { .. }
                | Command::WorkersApprove { .. }
                | Command::WorkersUpdate { .. }
                | Command::CapabilitiesAdd { .. }
                | Command::CapabilitiesRemove { .. }
                | Command::WorkspacesAdd { .. }
                | Command::WorkspacesUpdate { .. }
                | Command::WorkspacesRemove { .. }
                // Security & Trust policy writes are Admin system configuration.
                | Command::PolicySet { .. }
        )
    }

    /// Short command name used in credential error messages.
    fn label(&self) -> &'static str {
        match self {
            Command::TasksList { .. } => "tasks list",
            Command::TasksShow { .. } => "tasks show",
            Command::TasksTree { .. } => "tasks tree",
            Command::TasksActivity { .. } => "tasks activity",
            Command::TasksEligibility { .. } => "tasks eligibility",
            Command::TasksSubmit { .. } => "tasks submit",
            Command::TasksRetry { .. } => "tasks retry",
            Command::TasksImport { .. } => "tasks import",
            Command::TasksUpdate { .. } => "tasks update",
            Command::TasksCancel { .. } => "tasks cancel",
            Command::TasksFinish { .. } => "tasks finish",
            Command::TasksTake { .. } => "tasks take",
            Command::WorkersList => "workers list",
            Command::WorkersShow { .. } => "workers show",
            Command::WorkersEnroll { .. } => "workers enroll",
            Command::WorkersRotate { .. } => "workers rotate",
            Command::WorkersRevoke { .. } => "workers revoke",
            Command::WorkersApprove { .. } => "workers approve",
            Command::WorkersUpdate { .. } => "workers update",
            Command::CapabilitiesList => "capabilities list",
            Command::WorkspacesList => "workspaces list",
            Command::WorkspacesShow { .. } => "workspaces show",
            Command::WorkspacesAdd { .. } => "workspaces add",
            Command::WorkspacesUpdate { .. } => "workspaces update",
            Command::WorkspacesRemove { .. } => "workspaces remove",
            Command::Stats => "stats",
            Command::CapabilitiesAdd { .. } => "capabilities add",
            Command::CapabilitiesRemove { .. } => "capabilities remove",
            Command::PolicyShow => "policy show",
            Command::PolicySet { .. } => "policy set",
            Command::EventsWatch { .. } => "events watch",
            Command::ContextShow { .. } => "context show",
            Command::ProgressSync { .. } => "progress sync",
            Command::Done { .. } => "done",
            Command::ResultCheck { .. } => "result check",
            Command::ResultSync { .. } => "result sync",
            Command::ResultStatus { .. } => "result status",
            Command::Help => "help",
        }
    }
}

pub(super) fn new_key() -> String {
    format!("myrlet-{}", uuid::Uuid::new_v4().simple())
}

pub(super) fn runtime(error: ClientError) -> CliError {
    CliError::Runtime(error.to_string())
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
            "{error}\nthe outcome is uncertain; retry with --idempotency-key {key}"
        ))
    } else {
        CliError::Runtime(error.to_string())
    }
}

fn error_may_have_committed(error: &ClientError) -> bool {
    match error {
        ClientError::Transport(_) | ClientError::Decode(_) => true,
        ClientError::Http { status, .. } => matches!(*status, 408 | 429) || *status >= 500,
        ClientError::InvalidUrl(_)
        | ClientError::CursorExpired
        | ClientError::Unauthorized
        | ClientError::StreamOverflow => false,
    }
}

pub(super) fn render(result: io::Result<()>) -> Result<(), CliError> {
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
            },
            ClientError::Http {
                status: 429,
                code: "TooManyRequests".to_string(),
                message: "slow down".to_string(),
            },
            ClientError::Http {
                status: 503,
                code: "Unavailable".to_string(),
                message: "draining".to_string(),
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
            });
            assert!(!message.contains("--idempotency-key"), "{message}");
        }
    }
}
