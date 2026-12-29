//! Admin credential storage (`login`), credential status/logout, and the Hub-local Root runner.
//!
//! The local family connects only to `$MYRLET_HOME/hub/admin.sock`, ignores
//! `MYRLET_HUB_URL` and `MYRLET_ADMIN_TOKEN`, and never falls back to HTTP.

use std::io::Write;

use protocol::{clear_admin_credentials, MyrletHome};

use super::{render_result, Env};
use crate::args::AuthCommand;
use crate::output;
use crate::CliError;

mod local;
mod login;
mod status;

pub(super) use local::{run_local_admin, run_web_password};

/// Execute `login`, `logout`, or `whoami` against the configured Hub.
pub(super) async fn execute<W: Write, E: Write>(
    env: &Env<'_>,
    command: AuthCommand,
    json: bool,
    stdin_line: Option<&str>,
    stdout: &mut W,
    _stderr: &mut E,
) -> Result<(), CliError> {
    match command {
        AuthCommand::Login {
            hub_url,
            credential_id,
        } => {
            login::login(
                env,
                hub_url.as_deref(),
                credential_id,
                stdin_line,
                json,
                stdout,
            )
            .await
        }
        AuthCommand::Whoami => status::whoami(env, json, stdout),
        AuthCommand::Logout => logout(env, json, stdout),
        _ => Err(CliError::Runtime(
            "internal error: command was not dispatched to the auth flow".into(),
        )),
    }
}

/// `logout`: clear the local Admin credential; server-side revocation is separate.
fn logout<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    if super::credential::CredentialMode::parse(env.credential_mode)?
        == super::credential::CredentialMode::Worker
    {
        return Err(CliError::Usage(
            "`logout` is unavailable with MYRLET_CREDENTIAL_MODE=worker; it would clear the \
             operator's stored Admin credential"
                .to_string(),
        ));
    }
    let home = myrlet_home(env)?;
    let removed = clear_admin_credentials(&home.admin_credentials())
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    render_result(output::logout(stdout, removed, json))
}

fn myrlet_home(env: &Env<'_>) -> Result<MyrletHome, CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage("MYRLET_HOME is required to store the Admin credential".to_string())
    })?;
    super::credential::resolve_home(home)
}
