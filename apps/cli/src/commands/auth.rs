//! Device Authorization login, credential status/logout, and the Hub-local Root runner.
//!
//! The local family connects only to `$MYRLET_HOME/hub/admin.sock`, ignores
//! `MYRLET_HUB_URL` and `MYRLET_ADMIN_TOKEN`, and never falls back to HTTP.

use std::io::Write;

use client::{poll_device_token, start_device_authorization};
use protocol::{
    canonical_origin, clear_admin_credentials, load_admin_credentials, save_admin_credentials,
    send_local_admin, AdminCredentials, DeviceTokenResponse, LocalAdminCommand, MyrletHome,
};

use super::credential::resolve_home;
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
    stderr: &mut E,
) -> Result<(), CliError> {
    match command {
        AuthCommand::Login => login(env, json, stdout, stderr).await,
        AuthCommand::Whoami => whoami(env, json, stdout),
        AuthCommand::Logout => logout(env, json, stdout),
        _ => Err(CliError::Runtime(
            "internal error: command was not dispatched to the auth flow".into(),
        )),
    }
}

/// `login`: Device Authorization, then persist the one-time credential.
///
/// The device code stays in process memory only. The approval instructions are progress, not
/// a result: under `--json` they go to `stderr`, which also carries the later structured
/// error object, so `stdout` holds exactly one JSON object on success and nothing on failure.
async fn login<W: Write, E: Write>(
    env: &Env<'_>,
    json: bool,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    // A JSON-mode failure is reported on `stderr`, so the human instruction to run `login`
    // again must not land in the middle of a machine-readable stream either.
    let progress: &mut dyn Write = if json { stderr } else { stdout };
    let origin = canonical_origin(env.hub_url).ok_or_else(|| {
        CliError::Usage(format!(
            "MYRLET_HUB_URL must be an absolute http(s) Hub URL, got {:?}",
            env.hub_url
        ))
    })?;
    let ca = env.hub_ca_file.map(std::path::Path::new);
    if env.admin_token.is_some() {
        return Err(CliError::Usage(
            "MYRLET_ADMIN_TOKEN is already an Admin credential; unset it to run `myrlet login`"
                .to_string(),
        ));
    }
    let home = myrlet_home(env)?;
    let request = start_device_authorization(&origin, ca)
        .await
        .map_err(runtime)?;

    // Only the non-secret request ID, user code and verification URL are shown, so an
    // operator can approve the request elsewhere.
    render_result(output::login_started(
        progress,
        &origin,
        &request.request_id,
        &request.user_code,
        &request.verification_url,
    ))?;

    let mut interval = std::time::Duration::from_secs(request.poll_interval_seconds.max(1));
    loop {
        tokio::time::sleep(interval).await;
        match poll_device_token(&origin, ca, &request.device_code)
            .await
            .map_err(runtime)?
        {
            DeviceTokenResponse::Pending {
                poll_interval_seconds,
            } => {
                interval = std::time::Duration::from_secs(poll_interval_seconds.max(1));
            }
            DeviceTokenResponse::Approved {
                credential_id,
                credential,
            } => {
                let stored = AdminCredentials {
                    hub_origin: origin.clone(),
                    credential_id: credential_id.clone(),
                    token: credential,
                };
                save_admin_credentials(&home.admin_credentials(), &stored)
                    .map_err(|error| CliError::Runtime(error.to_string()))?;
                return render_result(output::login_complete(
                    stdout,
                    &origin,
                    &credential_id,
                    json,
                ));
            }
        }
    }
}

/// `whoami`: report the credential that would be selected, without sending it.
fn whoami<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    let (origin, source, credential_id) = match env.home {
        Some(home) => {
            let home = resolve_home(home)?;
            match load_admin_credentials(&home.admin_credentials()) {
                Ok(admin) => (
                    admin.hub_origin.clone(),
                    "credentials.json".to_string(),
                    Some(admin.credential_id),
                ),
                Err(_) => (env.hub_url.to_string(), "none".to_string(), None),
            }
        }
        None => (env.hub_url.to_string(), "none".to_string(), None),
    };
    let override_active = env.admin_token.is_some();
    let selected = if override_active {
        "MYRLET_ADMIN_TOKEN"
    } else {
        source.as_str()
    };
    render_status(stdout, &origin, selected, credential_id.as_deref(), json)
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
    let status = request_local(&home, &LocalAdminCommand::DevicesList)?;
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
