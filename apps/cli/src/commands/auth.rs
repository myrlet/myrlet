//! `myrlet auth ...`: remote Admin login/status/logout/device management and the Hub-local
//! Root command family (`authorization.md#admin-credential-lifecycle`).
//!
//! The remote family talks to the configured Hub over HTTP. The local family selects Local
//! Root only through `auth local ...`, connects to `$MYRLET_HOME/hub/admin.sock`, ignores
//! `MYRLET_HUB_URL` and `MYRLET_ADMIN_TOKEN`, and never falls back to HTTP.

use std::io::Write;

use myrlet_client::{poll_device_token, probe_hub_identity, start_device_authorization, HubAdmin};
use myrlet_protocol::{
    canonical_origin, clear_admin_credentials, load_admin_credentials, save_admin_credentials,
    send_local_admin, AdminCredentials, DeviceTokenResponse, MyrletHome,
};

use super::{render, render_result, runtime, Env};
use crate::args::{AuthCommand, LocalAuthCommand};
use crate::output;
use crate::CliError;

/// Execute one `auth` subcommand against the configured Hub.
pub(super) async fn execute<W: Write>(
    env: &Env<'_>,
    command: AuthCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        AuthCommand::Local(command) => run_local(env, command, json, stdout),
        other => run_remote(env, other, json, stdout).await,
    }
}

async fn run_remote<W: Write>(
    env: &Env<'_>,
    command: AuthCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        AuthCommand::Login => login(env, json, stdout).await,
        AuthCommand::Status => status(env, json, stdout).await,
        AuthCommand::Logout => logout(env, json, stdout),
        AuthCommand::DevicesList => {
            let admin = admin(env).await?;
            let requests = admin.list_device_requests().await.map_err(runtime)?;
            let credentials = admin.list_credentials().await.map_err(runtime)?;
            let view = DevicesListView {
                requests: requests.requests,
                credentials: credentials.credentials,
            };
            render(stdout, &view, json, |out| {
                super::super::output::auth::devices_list(out, &view)
            })
        }
        AuthCommand::DevicesApprove { request_id } => {
            let admin = admin(env).await?;
            admin
                .approve_device_request(&request_id)
                .await
                .map_err(runtime)?;
            render_result(output::approved_device(stdout, &request_id, json))
        }
        AuthCommand::DevicesDeny { request_id } => {
            let admin = admin(env).await?;
            admin
                .deny_device_request(&request_id)
                .await
                .map_err(runtime)?;
            render_result(output::denied_device(stdout, &request_id, json))
        }
        AuthCommand::DevicesRevoke { credential_id } => {
            let admin = admin(env).await?;
            admin
                .revoke_credential(&credential_id)
                .await
                .map_err(runtime)?;
            render_result(output::revoked_credential(stdout, &credential_id, json))
        }
        AuthCommand::WebTokenRotate => {
            let admin = admin(env).await?;
            let response = admin.rotate_web_token().await.map_err(runtime)?;
            render(stdout, &response, json, |out| {
                output::rotated_web_token(out, &response)
            })
        }
        AuthCommand::Local(_) => unreachable!("local commands are dispatched before this call"),
    }
}

/// Both device-side reads `auth devices list` shows: pending requests and issued
/// credentials. An issued credential no longer appears as a pending request, so the
/// operator needs the credential IDs to revoke one with Web disabled.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DevicesListView {
    pub(crate) requests: Vec<myrlet_protocol::AdminDeviceRequestSummary>,
    pub(crate) credentials: Vec<myrlet_protocol::AdminCredentialSummary>,
}

/// Build an Admin-authenticated remote client, verifying Hub binding first.
async fn admin(env: &Env<'_>) -> Result<HubAdmin, CliError> {
    let credential = super::credential::select(&env.source(), true).await?;
    let super::credential::SelectedCredential::Admin { token, origin, .. } = credential else {
        return Err(CliError::Usage(
            "this command requires an Admin credential".to_string(),
        ));
    };
    HubAdmin::new(&origin, token, env.hub_ca_file.map(std::path::Path::new)).map_err(runtime)
}

/// `auth login`: Device Authorization, then persist the one-time credential.
async fn login<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    let origin = canonical_origin(env.hub_url).ok_or_else(|| {
        CliError::Usage(format!(
            "MYRLET_HUB_URL must be an absolute http(s) Hub URL, got {:?}",
            env.hub_url
        ))
    })?;
    let ca = env.hub_ca_file.map(std::path::Path::new);
    if env.admin_token.is_some() {
        return Err(CliError::Usage(
            "MYRLET_ADMIN_TOKEN is already an Admin credential; unset it to run \
             `myrlet auth login`"
                .to_string(),
        ));
    }
    let home = login_home(env)?;
    let health = probe_hub_identity(&origin, ca).await.map_err(runtime)?;
    let request = start_device_authorization(&origin, ca)
        .await
        .map_err(runtime)?;

    // The device code stays in process memory only; only the user code and request ID are
    // displayed so an operator can approve the request elsewhere.
    render_result(output::login_started(
        stdout,
        &origin,
        &request.request_id,
        &request.user_code,
        &request.verification_url,
    ))?;

    let mut interval = std::time::Duration::from_secs(request.poll_interval_seconds.max(1));
    loop {
        let next_interval = tokio::time::sleep(interval);
        next_interval.await;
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
                hub_id,
                credential_id,
                credential,
            } => {
                if hub_id != health.hub_id {
                    return Err(CliError::Runtime(format!(
                        "the Hub issued a credential for hubId {hub_id}, but /v1/health \
                         reported {}; refusing to store it",
                        health.hub_id
                    )));
                }
                let stored = AdminCredentials {
                    hub_id,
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

/// `auth status`: report the credential that would be selected, without sending it.
async fn status<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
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

/// `auth logout`: clear the local Admin credential; server-side revocation is separate.
fn logout<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    let home = login_home(env)?;
    let removed = clear_admin_credentials(&home.admin_credentials())
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    render_result(output::logout(stdout, removed, json))
}

fn login_home(env: &Env<'_>) -> Result<MyrletHome, CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage("MYRLET_HOME is required to store the Admin credential".to_string())
    })?;
    resolve_home(home)
}

fn resolve_home(home: &str) -> Result<MyrletHome, CliError> {
    MyrletHome::resolve(Some(std::path::Path::new(home)))
        .map_err(|error| CliError::Runtime(error.to_string()))
}

/// `auth local ...`: Local Root over the Hub-local socket, never HTTP.
fn run_local<W: Write>(
    env: &Env<'_>,
    command: LocalAuthCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "`myrlet auth local ...` needs MYRLET_HOME set to the Hub's data root".to_string(),
        )
    })?;
    let home = resolve_home(home)?;
    let socket = home.hub_admin_socket();
    let command = command.command;
    let reply = send_local_admin(&socket, &command).map_err(|error| {
        CliError::Runtime(format!(
            "{error}\nLocal Root requires the Hub to be running on this host and the caller to \
             be the OS administrator (for example `sudo env MYRLET_HOME=… myrlet auth local …`)."
        ))
    })?;
    if !reply.ok {
        return Err(CliError::Runtime(format!(
            "Local Root refused the operation: {}",
            reply.message
        )));
    }
    render(stdout, &LocalReplyView(&reply), json, |out| {
        output::local_admin_reply(out, &reply)
    })
}

/// The local (never sent) description of the credential `auth status` reports.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatusView<'a> {
    hub_origin: &'a str,
    credential_source: &'a str,
    credential_id: Option<&'a str>,
}

/// Render `auth status` without sending the credential anywhere.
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
struct LocalReplyView<'a>(&'a myrlet_protocol::LocalAdminReply);

impl serde::Serialize for LocalReplyView<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}
