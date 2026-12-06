//! CLI credential selection and Hub binding (`authorization.md#admin-cli-credentials`).
//!
//! Lookup order is explicit `MYRLET_ADMIN_TOKEN`, then a readable root-level
//! `credentials.json`, then `worker/credentials.json` only when the root-level file is
//! absent or unreadable. A readable but rejected or Hub-mismatched Admin credential fails
//! closed; it never silently downgrades to Worker authority.

use std::path::Path;

use myrlet_client::probe_hub_identity;
use myrlet_protocol::{
    canonical_origin, load_admin_credentials, load_worker_credentials, AdminCredentialsError,
    MyrletHome,
};

use crate::CliError;

/// How the CLI will authenticate the next request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectedCredential {
    /// An Admin credential (explicit override or stored Admin file), already Hub-bound.
    Admin {
        token: String,
        origin: String,
        hub_id: Option<String>,
        credential_id: Option<String>,
    },
    /// The Worker's own Hub-issued credential.
    Worker { token: String },
}

/// A resolved environment slice relevant to credential selection.
pub struct CredentialSource<'a> {
    pub hub_url: &'a str,
    pub hub_ca_file: Option<&'a str>,
    pub admin_token: Option<&'a str>,
    pub home: Option<&'a str>,
}

/// Resolve the credential for one command, verifying Hub binding before any send.
///
/// `requires_admin` makes a Worker credential a usage error instead of a fallback, so an
/// Admin-only command never runs at Worker authority.
pub async fn select(
    source: &CredentialSource<'_>,
    requires_admin: bool,
) -> Result<SelectedCredential, CliError> {
    let configured_origin = canonical_origin(source.hub_url).ok_or_else(|| {
        CliError::Usage(format!(
            "MYRLET_HUB_URL must be an absolute http(s) Hub URL, got {:?}",
            source.hub_url
        ))
    })?;
    if let Some(token) = source.admin_token {
        return bind_admin(source, &configured_origin, token.to_string(), None, None).await;
    }
    let Some(home) = source.home else {
        if requires_admin {
            return Err(admin_required());
        }
        return Err(CliError::Usage(
            "a Worker or Owner command needs MYRLET_HOME (for worker/credentials.json) or \
             an Admin credential"
                .to_string(),
        ));
    };
    let home = resolve_home(home)?;
    match load_admin_credentials(&home.admin_credentials()) {
        Ok(admin) => {
            check_origin(source, &configured_origin, &admin.hub_origin)?;
            bind_admin(
                source,
                &configured_origin,
                admin.token,
                Some(admin.hub_id),
                Some(admin.credential_id),
            )
            .await
        }
        Err(error) if error.may_fall_back() && !requires_admin => {
            let worker = load_worker_credentials(&home.worker_credentials())
                .map_err(|error| CliError::Runtime(error.to_string()))?;
            Ok(SelectedCredential::Worker {
                token: worker.credential,
            })
        }
        Err(error) if error.may_fall_back() => {
            let _ = error;
            Err(admin_required())
        }
        // A readable Admin credential that is malformed, incomplete, or unsafe fails closed.
        Err(error) => Err(CliError::Runtime(describe_admin_error(&error))),
    }
}

/// Reject a stored Admin credential whose origin differs from the configured Hub.
fn check_origin(
    source: &CredentialSource<'_>,
    configured_origin: &str,
    stored_origin: &str,
) -> Result<(), CliError> {
    let _ = source;
    if canonical_origin(stored_origin).as_deref() != Some(configured_origin) {
        return Err(CliError::Runtime(format!(
            "the stored Admin credential is bound to {stored_origin}, not {configured_origin}; \
             refusing to send it. Re-run `myrlet auth login` for this Hub."
        )));
    }
    Ok(())
}

/// Verify the Hub identity without credentials, then package the Admin credential.
async fn bind_admin(
    source: &CredentialSource<'_>,
    configured_origin: &str,
    token: String,
    expected_hub_id: Option<String>,
    credential_id: Option<String>,
) -> Result<SelectedCredential, CliError> {
    let ca = source.hub_ca_file.map(Path::new);
    if let Some(expected) = &expected_hub_id {
        let health = probe_hub_identity(configured_origin, ca)
            .await
            .map_err(|error| CliError::Runtime(format!("Hub identity probe failed: {error}")))?;
        if &health.hub_id != expected {
            return Err(CliError::Runtime(format!(
                "the Hub at {configured_origin} reports hubId {}, but the stored credential is \
                 bound to {expected}; refusing to send it.",
                health.hub_id
            )));
        }
    }
    Ok(SelectedCredential::Admin {
        token,
        origin: configured_origin.to_string(),
        hub_id: expected_hub_id,
        credential_id,
    })
}

pub(super) fn resolve_home(home: &str) -> Result<MyrletHome, CliError> {
    MyrletHome::resolve(Some(Path::new(home))).map_err(|error| CliError::Runtime(error.to_string()))
}

fn admin_required() -> CliError {
    CliError::Usage(
        "this command requires an Admin credential: run `myrlet auth login`, set \
         MYRLET_ADMIN_TOKEN, or use `myrlet auth local ...` on the Hub host"
            .to_string(),
    )
}

/// Turn an Admin credential read failure into actionable text without leaking the token.
fn describe_admin_error(error: &AdminCredentialsError) -> String {
    match error {
        AdminCredentialsError::Missing(path) => {
            format!("no Admin credential at {path:?}; run `myrlet auth login` first")
        }
        AdminCredentialsError::Unsafe(path) => format!(
            "the Admin credential at {path:?} is a symlink or has an unsafe owner/mode; \
             refusing to use it"
        ),
        other => other.to_string(),
    }
}
