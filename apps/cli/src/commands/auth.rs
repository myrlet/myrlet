//! Admin credential storage (`login`), credential status/logout, and the Hub-local Root runner.
//!
//! The local family connects only to `$MYRLET_HOME/hub/admin.sock`, ignores
//! `MYRLET_HUB_URL` and `MYRLET_ADMIN_TOKEN`, and never falls back to HTTP.

use std::io::{self, Read, Write};

use client::HubAdmin;
use protocol::{
    clear_admin_credentials, load_admin_credentials, save_admin_credentials, send_local_admin,
    AdminCredentials, LocalAdminCommand, MyrletHome,
};

use super::credential::{configured_origin, resolve_home};
use super::{render, render_result, runtime, Env};
use crate::args::AuthCommand;
use crate::output;
use crate::CliError;

/// Execute `login`, `logout`, or `whoami` against the configured Hub.
pub(super) async fn execute<W: Write, E: Write>(
    env: &Env<'_>,
    command: AuthCommand,
    json: bool,
    stdout: &mut W,
    _stderr: &mut E,
) -> Result<(), CliError> {
    match command {
        AuthCommand::Login {
            token,
            credential_id,
            local,
        } => login(env, token, credential_id, local, json, stdout).await,
        AuthCommand::Whoami => whoami(env, json, stdout),
        AuthCommand::Logout => logout(env, json, stdout),
        _ => Err(CliError::Runtime(
            "internal error: command was not dispatched to the auth flow".into(),
        )),
    }
}

/// `login`: store a per-device Admin CLI credential at `$MYRLET_HOME/credentials.json`.
///
/// The credential comes from `--token`, standard input (when not a terminal), or a
/// Hub-local Root issuance with `--local`. It is validated against the configured Hub
/// before being persisted `0600` bound to that origin. The secret is never printed.
async fn login<W: Write>(
    env: &Env<'_>,
    token: Option<String>,
    credential_id: Option<String>,
    local: bool,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let origin = configured_origin(env.hub_url)?;
    let ca = env.hub_ca_file.map(std::path::Path::new);
    let home = myrlet_home(env)?;
    let (credential_id, secret) = if local {
        let home = local_admin_home(env)?;
        let reply = request_local(&home, &LocalAdminCommand::CredentialIssue)?;
        let issued = reply.admin_credential.ok_or_else(|| {
            CliError::Runtime("Hub-local Root did not return an issued credential".to_string())
        })?;
        (issued.credential_id, issued.credential)
    } else {
        let secret = match token {
            Some(token) if !token.trim().is_empty() => token.trim().to_string(),
            Some(_) => return Err(CliError::Usage("--token must not be empty".to_string())),
            None => read_stdin_token()?,
        };
        let credential_id = credential_id.ok_or_else(|| {
            CliError::Usage(
                "pass --credential-id with --token so the stored credential is identifiable"
                    .to_string(),
            )
        })?;
        // Validate the credential against the configured Hub before storing it.
        let admin = HubAdmin::new(&origin, secret.clone(), ca).map_err(runtime)?;
        admin.list_credentials().await.map_err(runtime)?;
        (credential_id, secret)
    };
    let stored = AdminCredentials {
        hub_origin: origin.clone(),
        credential_id: credential_id.clone(),
        token: secret,
    };
    save_admin_credentials(&home.admin_credentials(), &stored)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    render_result(output::login_complete(
        stdout,
        &origin,
        &credential_id,
        json,
    ))
}

/// Read one Admin CLI credential from standard input (one line, trimmed).
fn read_stdin_token() -> Result<String, CliError> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| CliError::Runtime(format!("could not read the credential: {error}")))?;
    let token = input.trim().to_string();
    if token.is_empty() {
        return Err(CliError::Usage(
            "no Admin credential was provided; pass --token, pipe one on standard input, or use \
             --local"
                .to_string(),
        ));
    }
    Ok(token)
}

/// `whoami`: report the credential that would be selected, without sending it.
fn whoami<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    if env.admin_token.is_some() {
        return render_status(
            stdout,
            &configured_origin(env.hub_url)?,
            "MYRLET_ADMIN_TOKEN",
            None,
            json,
        );
    }
    if let Some(home) = env.home {
        let home = resolve_home(home)?;
        if let Ok(admin) = load_admin_credentials(&home.admin_credentials()) {
            return render_status(
                stdout,
                &admin.hub_origin,
                "credentials.json",
                Some(&admin.credential_id),
                json,
            );
        }
    }
    render_status(stdout, &configured_origin(env.hub_url)?, "none", None, json)
}

/// `logout`: clear the local Admin credential; server-side revocation is separate.
fn logout<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    let home = myrlet_home(env)?;
    let removed = clear_admin_credentials(&home.admin_credentials())
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    render_result(output::logout(stdout, removed, json))
}

fn myrlet_home(env: &Env<'_>) -> Result<MyrletHome, CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage("MYRLET_HOME is required to store the Admin credential".to_string())
    })?;
    resolve_home(home)
}

/// Run one Hub-local Root operation over `hub/admin.sock`, never HTTP.
pub(super) fn run_local_admin<W: Write>(
    env: &Env<'_>,
    command: LocalAdminCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let home = local_admin_home(env)?;
    send_local(&home, command, json, stdout)
}

/// Prompt for a Web login passphrase, derive its verifier, and dispatch the Local Root
/// command. The passphrase itself never leaves this process and is never rendered.
pub(super) fn run_web_password<W: Write>(
    env: &Env<'_>,
    create_only: bool,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    // Resolve the Hub data root and check the existing credential before prompting, so an
    // invalid create/rotate fails without asking for a secret that cannot be used.
    let home = local_admin_home(env)?;
    let status = request_local(&home, &LocalAdminCommand::CredentialsList)?;
    if create_only && status.web_credential_exists {
        return Err(CliError::Runtime(
            "a Web login credential already exists; use `myrlet rotate password --local` to \
             replace it"
                .to_string(),
        ));
    }
    if !create_only && !status.web_credential_exists {
        return Err(CliError::Runtime(
            "no Web login credential exists; use `myrlet create password --local` to create one"
                .to_string(),
        ));
    }
    let passphrase = super::password::read_confirmed_password().map_err(CliError::Runtime)?;
    let verifier = protocol::hash_password(&passphrase)
        .map_err(|error| CliError::Runtime(format!("{error}; the credential was not changed")))?;
    let command = if create_only {
        LocalAdminCommand::WebPasswordCreate { verifier }
    } else {
        LocalAdminCommand::WebPasswordRotate { verifier }
    };
    send_local(&home, command, json, stdout)
}

fn local_admin_home(env: &Env<'_>) -> Result<MyrletHome, CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "Hub-local Root operations need MYRLET_HOME set to the Hub's data root".to_string(),
        )
    })?;
    resolve_home(home)
}

fn send_local<W: Write>(
    home: &MyrletHome,
    command: LocalAdminCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let reply = request_local(home, &command)?;
    render(stdout, &LocalReplyView(&reply), json, |out| {
        output::local_admin_reply(out, &reply)
    })
}

/// Send one command and return its successful reply.
fn request_local(
    home: &MyrletHome,
    command: &LocalAdminCommand,
) -> Result<protocol::LocalAdminReply, CliError> {
    let socket = home.hub_admin_socket();
    let reply = send_local_admin(&socket, command).map_err(|error| {
        CliError::Runtime(format!(
            "{error}\nHub-local Root requires the Hub to be running on this host and the caller \
             to be the OS administrator (for example `sudo env MYRLET_HOME=… myrlet … --local`)."
        ))
    })?;
    if !reply.ok {
        return Err(CliError::Runtime(format!(
            "Hub-local Root refused the operation: {}",
            reply.message
        )));
    }
    Ok(reply)
}

/// The local (never sent) description of the credential `whoami` reports.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatusView<'a> {
    hub_origin: &'a str,
    credential_source: &'a str,
    credential_id: Option<&'a str>,
}

/// Render `whoami` without sending the credential anywhere.
fn render_status<W: Write>(
    stdout: &mut W,
    origin: &str,
    source: &str,
    credential_id: Option<&str>,
    json: bool,
) -> Result<(), CliError> {
    let view = AuthStatusView {
        hub_origin: origin,
        credential_source: source,
        credential_id,
    };
    render(stdout, &view, json, |out| {
        output::status(
            out,
            view.hub_origin,
            view.credential_source,
            view.credential_id,
        )
    })
}

/// Newtype so the borrowed local reply can be serialized without cloning the token field.
struct LocalReplyView<'a>(&'a protocol::LocalAdminReply);

impl serde::Serialize for LocalReplyView<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
