//! Admin credential storage (`login`), credential status/logout, and the Hub-local Root runner.
//!
//! The local family connects only to `$MYRLET_HOME/hub/admin.sock`, ignores
//! `MYRLET_HUB_URL` and `MYRLET_ADMIN_TOKEN`, and never falls back to HTTP.

use std::io::Write;

use client::{ClientError, HubAdmin};
use protocol::{
    clear_admin_credentials, load_admin_credentials, load_worker_credentials,
    save_admin_credentials, send_local_admin, split_self_identifying_credential, AdminCredentials,
    ApiCredentialTier, LocalAdminCommand, MyrletHome,
};

use super::credential::{configured_origin, resolve_home, CredentialMode};
use super::{render, render_result, runtime, Env};
use crate::args::AuthCommand;
use crate::output;
use crate::CliError;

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
            login(
                env,
                hub_url.as_deref(),
                credential_id,
                stdin_line,
                json,
                stdout,
            )
            .await
        }
        AuthCommand::Whoami => whoami(env, json, stdout),
        AuthCommand::Logout => logout(env, json, stdout),
        _ => Err(CliError::Runtime(
            "internal error: command was not dispatched to the auth flow".into(),
        )),
    }
}

/// `login`: store a per-device Admin CLI credential at `$MYRLET_HOME/credentials.json`.
///
/// The credential comes from standard input (one line; never a command argument, so the
/// secret cannot appear in shell history or `ps`, and terminal echo is disabled on a TTY),
/// or a Hub-local Root issuance with `--local`. It is validated against the configured Hub
/// before being persisted `0600` bound to that origin. The secret is never printed.
async fn login<W: Write>(
    env: &Env<'_>,
    hub_url: Option<&str>,
    credential_id: Option<String>,
    stdin_line: Option<&str>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let origin = configured_origin(hub_url.unwrap_or(env.hub_url))?;
    let ca = env.hub_ca_file.map(std::path::Path::new);
    let home = myrlet_home(env)?;
    let mut secret = match stdin_line {
        Some(line) => {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return Err(CliError::Runtime(
                    "no credential was provided on standard input".to_string(),
                ));
            }
            trimmed.to_string()
        }
        None => read_stdin_token()?,
    };
    // A self-identifying `<credentialId>.<secret>` token infers its ID automatically;
    // bare secrets with --credential-id remain accepted.
    let inferred_id = split_self_identifying_credential(&secret)
        .and_then(|(id, _)| id.starts_with("adm_").then(|| id.to_string()));
    if let (Some(given), Some(inferred)) = (&credential_id, &inferred_id) {
        if given != inferred {
            return Err(CliError::Usage(format!(
                "the credential token identifies {inferred}, not the supplied --credential-id {given}"
            )));
        }
    }
    let self_identifying = inferred_id.is_some();
    let supplied_id = credential_id.or(inferred_id);

    // Validate the credential against the configured Hub before storing it. Admin
    // credentials use the credential list; a scoped owner/readonly API credential receives
    // a tier denial there, which identifies its tier. A Worker credential (including an
    // owner-tier Worker) must be refused: a bare Worker token is proved not to be an API
    // credential by retrying with a synthetic `<credentialId>.<secret>` form, which only an
    // admin_credentials row can authenticate.
    let first = list_with_bearer(&origin, &secret, ca).await;
    let mut listed = None;
    let mut scoped_tier = None;
    match first {
        Ok(response) => listed = Some(response),
        Err(ref error) if self_identifying && scoped_tier_of(error).is_some() => {
            scoped_tier = scoped_tier_of(error);
        }
        Err(ref error)
            if !self_identifying
                && supplied_id.is_some()
                && (matches!(error, ClientError::Unauthorized(_))
                    || scoped_tier_of(error).is_some()) =>
        {
            let constructed = format!("{}.{}", supplied_id.as_deref().unwrap(), secret);
            match list_with_bearer(&origin, &constructed, ca).await {
                Ok(response) => listed = Some(response),
                Err(error) => match scoped_tier_of(&error) {
                    Some(tier) => scoped_tier = Some(tier),
                    None => return Err(runtime(error)),
                },
            }
            // Only the qualified bearer was proved to authenticate as an API credential.
            secret = constructed;
        }
        Err(error) => return Err(runtime(error)),
    }

    let (credential_id, tier) = if let Some(listed) = listed {
        let credential_id = supplied_id
            .or(listed.current_credential_id)
            .ok_or_else(|| {
                CliError::Runtime(
                    "the Hub did not identify this credential; pass --credential-id <id>"
                        .to_string(),
                )
            })?;
        let tier = listed
            .credentials
            .iter()
            .find(|credential| credential.credential_id == credential_id)
            .map(|credential| credential.tier);
        (credential_id, tier)
    } else {
        let credential_id = supplied_id.ok_or_else(|| {
            CliError::Runtime(
                "the Hub did not identify this credential; pass --credential-id <id>".to_string(),
            )
        })?;
        (credential_id, scoped_tier)
    };
    let stored = AdminCredentials {
        hub_origin: origin.clone(),
        credential_id: credential_id.clone(),
        tier,
        token: secret,
    };
    protocol::ensure_root_dir(home.root()).map_err(|error| CliError::Runtime(error.to_string()))?;
    save_admin_credentials(&home.admin_credentials(), &stored)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    render_result(output::login_complete(
        stdout,
        &origin,
        &credential_id,
        tier.map(ApiCredentialTier::as_str),
        json,
    ))
}

async fn list_with_bearer(
    origin: &str,
    token: &str,
    ca: Option<&std::path::Path>,
) -> Result<protocol::AdminCredentialListResponse, ClientError> {
    HubAdmin::new(origin, token.to_string(), ca)?
        .list_credentials()
        .await
}

/// A 403 on the Admin-only credential listing identifies an owner/readonly API token; a
/// Worker credential must not be accepted as a CLI credential merely from that status.
fn scoped_tier_of(error: &ClientError) -> Option<ApiCredentialTier> {
    let ClientError::Http {
        status: 403,
        detail: Some(detail),
        ..
    } = error
    else {
        return None;
    };
    detail
        .current_tier
        .as_deref()
        .and_then(ApiCredentialTier::parse)
        .filter(|tier| matches!(tier, ApiCredentialTier::Owner | ApiCredentialTier::Readonly))
}

/// Read one Admin CLI credential from standard input (one line, trimmed). On a terminal
/// the read disables echo so the secret is not displayed; it is never accepted as a flag.
fn read_stdin_token() -> Result<String, CliError> {
    super::password::read_secret_line("Admin credential (input hidden): ")
        .map_err(CliError::Runtime)
}

/// `whoami`: report the credential that would be selected, without sending it.
fn whoami<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    if CredentialMode::parse(env.credential_mode)? == CredentialMode::Worker {
        let origin = configured_origin(env.hub_url)?;
        let home = env.home.ok_or_else(|| {
            CliError::Usage(
                "MYRLET_CREDENTIAL_MODE=worker needs MYRLET_HOME (for worker/credentials.json)"
                    .to_string(),
            )
        })?;
        let home = resolve_home(home)?;
        let worker =
            load_worker_credentials(&home.worker_credentials(), &origin).map_err(|error| {
                CliError::Runtime(format!("MYRLET_CREDENTIAL_MODE=worker: {error}"))
            })?;
        return render_status(
            stdout,
            &origin,
            "worker/credentials.json",
            None,
            Some(worker.worker_id.as_str()),
            None,
            json,
        );
    }
    if env.admin_token.is_some() {
        return render_status(
            stdout,
            &configured_origin(env.hub_url)?,
            "MYRLET_ADMIN_TOKEN",
            None,
            None,
            None,
            json,
        );
    }
    let origin = configured_origin(env.hub_url)?;
    if let Some(home) = env.home {
        let home = resolve_home(home)?;
        match load_admin_credentials(&home.admin_credentials()) {
            Ok(admin) => {
                return render_status(
                    stdout,
                    &admin.hub_origin,
                    "credentials.json",
                    Some(&admin.credential_id),
                    None,
                    admin.tier.map(ApiCredentialTier::as_str),
                    json,
                );
            }
            Err(error) if error.may_fall_back() => {
                if let Ok(worker) = load_worker_credentials(&home.worker_credentials(), &origin) {
                    return render_status(
                        stdout,
                        &origin,
                        "worker/credentials.json",
                        None,
                        Some(worker.worker_id.as_str()),
                        None,
                        json,
                    );
                }
            }
            Err(_) => {}
        }
    }
    render_status(stdout, &origin, "none", None, None, None, json)
}

/// `logout`: clear the local Admin credential; server-side revocation is separate.
fn logout<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    if CredentialMode::parse(env.credential_mode)? == CredentialMode::Worker {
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
    resolve_home(home)
}

/// Run one Hub-local Root operation over `hub/admin.sock`, never HTTP.
pub(super) fn run_local_admin<W: Write>(
    env: &Env<'_>,
    command: LocalAdminCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let command = resolve_backup_output(command)?;
    let home = local_admin_home(env)?;
    send_local(&home, command, json, env.hub_url, stdout)
}

/// Resolve a relative backup destination against the CLI's cwd before sending it to the Hub,
/// whose own working directory is unrelated to the caller's.
fn resolve_backup_output(command: LocalAdminCommand) -> Result<LocalAdminCommand, CliError> {
    match command {
        LocalAdminCommand::Backup { output } => {
            let path = std::path::Path::new(&output);
            let absolute = if path.is_absolute() {
                path.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|error| {
                        CliError::Runtime(format!("cannot resolve {output}: {error}"))
                    })?
                    .join(path)
            };
            let absolute = absolute.into_os_string().into_string().map_err(|_| {
                CliError::Usage("the backup output path is not valid UTF-8".to_string())
            })?;
            Ok(LocalAdminCommand::Backup { output: absolute })
        }
        other => Ok(other),
    }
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
    send_local(&home, command, json, env.hub_url, stdout)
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
    hub_url: &str,
    stdout: &mut W,
) -> Result<(), CliError> {
    let reply = request_local(home, &command)?;
    render(stdout, &LocalReplyView(&reply), json, |out| {
        output::local_admin_reply(out, &reply, hub_url)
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
    worker_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tier: Option<&'a str>,
}

/// Render `whoami` without sending the credential anywhere.
fn render_status<W: Write>(
    stdout: &mut W,
    origin: &str,
    source: &str,
    credential_id: Option<&str>,
    worker_id: Option<&str>,
    tier: Option<&str>,
    json: bool,
) -> Result<(), CliError> {
    let view = AuthStatusView {
        hub_origin: origin,
        credential_source: source,
        credential_id,
        worker_id,
        tier,
    };
    render(stdout, &view, json, |out| {
        output::status(
            out,
            view.hub_origin,
            view.credential_source,
            view.credential_id,
            view.worker_id,
            view.tier,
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
