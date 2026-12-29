//! `whoami`: report the credential that would be selected without sending it.

use std::io::Write;

use protocol::{load_admin_credentials, load_worker_credentials, ApiCredentialTier};

use super::super::credential::{configured_origin, resolve_home, CredentialMode};
use super::super::{render, Env};
use crate::output;
use crate::CliError;

/// `whoami`: report the credential that would be selected, without sending it.
pub(super) fn whoami<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    if CredentialMode::parse(env.credential_mode)? == CredentialMode::Worker {
        return worker_status(env, json, stdout);
    }
    let origin = configured_origin(env.hub_url)?;
    if env.admin_token.is_some() {
        return render_status(
            stdout,
            &origin,
            "MYRLET_ADMIN_TOKEN",
            None,
            None,
            None,
            json,
        );
    }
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
                    return render_worker_status(stdout, &origin, worker.worker_id.as_str(), json);
                }
            }
            Err(_) => {}
        }
    }
    render_status(stdout, &origin, "none", None, None, None, json)
}

fn worker_status<W: Write>(env: &Env<'_>, json: bool, stdout: &mut W) -> Result<(), CliError> {
    let origin = configured_origin(env.hub_url)?;
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "MYRLET_CREDENTIAL_MODE=worker needs MYRLET_HOME (for worker/credentials.json)"
                .to_string(),
        )
    })?;
    let home = resolve_home(home)?;
    let worker = load_worker_credentials(&home.worker_credentials(), &origin)
        .map_err(|error| CliError::Runtime(format!("MYRLET_CREDENTIAL_MODE=worker: {error}")))?;
    render_worker_status(stdout, &origin, worker.worker_id.as_str(), json)
}

fn render_worker_status<W: Write>(
    stdout: &mut W,
    origin: &str,
    worker_id: &str,
    json: bool,
) -> Result<(), CliError> {
    render_status(
        stdout,
        origin,
        "worker/credentials.json",
        None,
        Some(worker_id),
        None,
        json,
    )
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
