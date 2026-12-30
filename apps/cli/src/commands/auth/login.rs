//! `login`: validate and store a per-device Admin CLI credential.

use std::io::Write;
use std::path::Path;

use client::{ClientError, HubAdmin};
use protocol::{
    save_admin_credentials, split_self_identifying_credential, AdminCredentialListResponse,
    AdminCredentials, ApiCredentialTier,
};

use super::super::credential::configured_origin;
use super::super::{render_result, runtime, Env};
use super::myrlet_home;
use crate::output;
use crate::CliError;

/// `login`: store a per-device Admin CLI credential at `$MYRLET_HOME/credentials.json`.
///
/// The credential comes from standard input (one line; never a command argument, so the
/// secret cannot appear in shell history or `ps`, and terminal echo is disabled on a TTY),
/// or a Hub-local Root issuance with `--local`. It is validated against the configured Hub
/// before being persisted `0600` bound to that origin. The secret is never printed.
pub(super) async fn login<W: Write>(
    env: &Env<'_>,
    hub_url: Option<&str>,
    credential_id: Option<String>,
    stdin_line: Option<&str>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let origin = configured_origin(hub_url.unwrap_or(env.hub_url))?;
    let ca = env.hub_ca_file.map(Path::new);
    let home = myrlet_home(env)?;
    let (mut secret, supplied_id, self_identifying) = read_credential(credential_id, stdin_line)?;

    // Validate the credential against the configured Hub before storing it. Admin
    // credentials use the credential list; a scoped owner/readonly API credential receives
    // a tier denial there, which identifies its tier. A Worker credential (including an
    // owner-tier Worker) must be refused: a bare Worker token is proved not to be an API
    // credential by retrying with a synthetic `<credentialId>.<secret>` form, which only an
    // admin_credentials row can authenticate.
    let (listed, scoped_tier) = validate_credential(
        &origin,
        &mut secret,
        supplied_id.as_deref(),
        self_identifying,
        ca,
    )
    .await?;
    let (credential_id, tier) = resolve_identity(supplied_id, listed, scoped_tier)?;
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

/// Read the secret and normalize its optional self-identifying credential ID.
fn read_credential(
    credential_id: Option<String>,
    stdin_line: Option<&str>,
) -> Result<(String, Option<String>, bool), CliError> {
    let secret = match stdin_line {
        Some(line) => {
            let line = crate::input::read_bounded_text(
                line.as_bytes(),
                protocol::MAX_PASSWORD_BYTES,
                "credential",
            )?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return Err(CliError::Runtime(
                    "no credential was provided on standard input".to_string(),
                ));
            }
            trimmed.to_string()
        }
        None => super::super::password::read_secret_line("Admin credential (input hidden): ")
            .map_err(CliError::Runtime)?,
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
    Ok((secret, credential_id.or(inferred_id), self_identifying))
}

async fn validate_credential(
    origin: &str,
    secret: &mut String,
    supplied_id: Option<&str>,
    self_identifying: bool,
    ca: Option<&Path>,
) -> Result<
    (
        Option<AdminCredentialListResponse>,
        Option<ApiCredentialTier>,
    ),
    CliError,
> {
    let first = list_with_bearer(origin, secret, ca).await;
    let error = match first {
        Ok(response) => return Ok((Some(response), None)),
        Err(error) => error,
    };
    if self_identifying {
        if let Some(tier) = scoped_tier_of(&error) {
            return Ok((None, Some(tier)));
        }
    }
    let retry_qualified = !self_identifying
        && supplied_id.is_some()
        && (matches!(error, ClientError::Unauthorized(_)) || scoped_tier_of(&error).is_some());
    if !retry_qualified {
        return Err(runtime(error));
    }
    let constructed = format!("{}.{}", supplied_id.unwrap_or_default(), secret);
    match list_with_bearer(origin, &constructed, ca).await {
        Ok(response) => {
            *secret = constructed;
            Ok((Some(response), None))
        }
        Err(error) => match scoped_tier_of(&error) {
            Some(tier) => {
                *secret = constructed;
                Ok((None, Some(tier)))
            }
            None => Err(runtime(error)),
        },
    }
}

fn resolve_identity(
    supplied_id: Option<String>,
    listed: Option<AdminCredentialListResponse>,
    scoped_tier: Option<ApiCredentialTier>,
) -> Result<(String, Option<ApiCredentialTier>), CliError> {
    if let Some(listed) = listed {
        let credential_id = supplied_id
            .or(listed.current_credential_id)
            .ok_or_else(missing_credential_id)?;
        let tier = listed
            .credentials
            .iter()
            .find(|credential| credential.credential_id == credential_id)
            .map(|credential| credential.tier);
        return Ok((credential_id, tier));
    }
    let credential_id = supplied_id.ok_or_else(missing_credential_id)?;
    Ok((credential_id, scoped_tier))
}

fn missing_credential_id() -> CliError {
    CliError::Runtime(
        "the Hub did not identify this credential; pass --credential-id <id>".to_string(),
    )
}

async fn list_with_bearer(
    origin: &str,
    token: &str,
    ca: Option<&Path>,
) -> Result<AdminCredentialListResponse, ClientError> {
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
