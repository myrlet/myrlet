//! Executes parsed commands against the Hub client and renders output.
//!
//! Execution-local commands never build a client. A Hub-local Root command is dispatched
//! over `hub/admin.sock` before any HTTP client is created. The dispatch table is grouped
//! by command domain under [`dispatch`].

use std::io::Write;

use crate::args::Command;
use crate::CliError;

mod admin;
mod auth;
mod brief;
mod bundle;
mod chat;
mod completions;
mod control_retry;
mod credential;
mod dispatch;
mod doctor;
mod documents;
mod download;
mod export;
mod inbox;
mod local;
mod mcp;
mod owner;
mod password;
mod prompts;
mod pull;
mod restore;
mod roles;
mod schedules;
mod setup;
mod spaces;
mod tasks;
mod version;
mod watch;
mod webhooks;
mod worker_config;
mod worker_setup;
mod workers;

use credential::CredentialSource;

/// Environment access shared by every command.
pub struct Env<'a> {
    pub hub_url: &'a str,
    pub hub_ca_file: Option<&'a str>,
    pub admin_token: Option<&'a str>,
    pub home: Option<&'a str>,
    pub credential_mode: Option<&'a str>,
}

impl Env<'_> {
    /// The credential-selection view of this environment.
    pub(super) fn source(&self) -> CredentialSource<'_> {
        CredentialSource {
            hub_url: self.hub_url,
            admin_token: self.admin_token,
            home: self.home,
            credential_mode: self.credential_mode,
        }
    }
}

/// Execute one command, writing structured output to `stdout`.
///
/// `stderr` carries human progress and diagnostics. Under `--json`, most commands write a
/// single JSON result object to `stdout` (and a structured error object to `stderr` on
/// failure); `watch` streams NDJSON lines instead.
pub async fn execute<W: Write, E: Write>(
    env: &Env<'_>,
    command: Command,
    json: bool,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    execute_with_stdin(env, command, json, None, stdout, stderr).await
}

/// Execute one command with an optional injected standard-input line (tests only; the
/// binary always passes `None` and reads the process stdin).
pub async fn execute_with_stdin<W: Write, E: Write>(
    env: &Env<'_>,
    command: Command,
    json: bool,
    stdin_line: Option<&str>,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    dispatch::execute(env, command, json, stdin_line, stdout, stderr).await
}

pub(super) use dispatch::{
    authorize, authorize_admin, client_error_message, new_key, parse_schedule_id, parse_task_id,
    parse_worker_id, read_json, render, render_result, runtime, runtime_idempotent,
};
