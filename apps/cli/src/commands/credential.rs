//! CLI credential selection and Hub origin binding (`authorization.md#admin-cli-credentials`).
//!
//! Without `MYRLET_CREDENTIAL_MODE`, lookup order is explicit `MYRLET_ADMIN_TOKEN`, then a
//! readable root-level `credentials.json`, then `worker/credentials.json` only when the
//! root-level file is absent or unreadable. With `MYRLET_CREDENTIAL_MODE=worker` (set by
//! the Worker for launched Harnesses), only the Worker credential bound to the configured
//! Hub is eligible; Admin overrides and root-level credentials are never read.

use std::path::Path;

use protocol::{
    canonical_origin, load_admin_credentials, load_worker_credentials, AdminCredentialsError,
    ApiCredentialTier, MyrletHome,
};

use crate::CliError;

/// How the CLI will authenticate the next request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectedCredential {
    /// An Admin credential (explicit override or stored Admin file), origin-bound.
    Admin {
        token: String,
        origin: String,
        credential_id: Option<String>,
        tier: Option<ApiCredentialTier>,
    },
    /// The Worker's own Hub-issued credential.
    Worker { token: String },
}

/// The identity-selection mode owned by the launching Worker environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialMode {
    /// Preserve ordinary operator and standalone Worker credential lookup.
    Operator,
    /// Use only the launching Worker credential for the configured Hub.
    Worker,
}

impl CredentialMode {
    pub fn parse(raw: Option<&str>) -> Result<Self, CliError> {
        match raw {
            None | Some("") => Ok(Self::Operator),
            Some("worker") => Ok(Self::Worker),
            Some(other) => Err(CliError::Usage(format!(
                "MYRLET_CREDENTIAL_MODE must be `worker` when set, not {other:?}"
            ))),
        }
    }
}

/// A resolved environment slice relevant to credential selection.
pub struct CredentialSource<'a> {
    pub hub_url: &'a str,
    pub admin_token: Option<&'a str>,
    pub home: Option<&'a str>,
    pub credential_mode: Option<&'a str>,
}

pub(super) fn configured_origin(url: &str) -> Result<String, CliError> {
    canonical_origin(url).ok_or_else(|| {
        CliError::Usage(
            "the Hub URL (MYRLET_HUB_URL or --hub-url) must be an absolute http(s) Hub URL"
                .to_owned(),
        )
    })
}

/// Resolve the credential for one command, verifying Hub binding before any send.
///
/// `requires_admin` makes a Worker credential a usage error instead of a fallback, so an
/// Admin-only command never runs at Worker authority.
pub async fn select(
    source: &CredentialSource<'_>,
    requires_admin: bool,
) -> Result<SelectedCredential, CliError> {
    let configured_origin = configured_origin(source.hub_url)?;
    if CredentialMode::parse(source.credential_mode)? == CredentialMode::Worker {
        return select_worker(source, &configured_origin, requires_admin);
    }
    if let Some(token) = source.admin_token {
        return Ok(bind_admin(
            &configured_origin,
            token.to_string(),
            None,
            None,
        ));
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
            check_origin(&configured_origin, &admin.hub_origin)?;
            Ok(bind_admin(
                &configured_origin,
                admin.token,
                Some(admin.credential_id),
                admin.tier,
            ))
        }
        Err(error) if error.may_fall_back() && !requires_admin => {
            let worker = load_worker_credentials(&home.worker_credentials(), &configured_origin)
                .map_err(|error| CliError::Runtime(error.to_string()))?;
            Ok(SelectedCredential::Worker {
                token: worker.credential,
            })
        }
        Err(error) if error.may_fall_back() => {
            let _ = error;
            Err(admin_required())
        }
        // A readable Admin credential that is malformed or incomplete fails closed.
        Err(error) => Err(CliError::Runtime(describe_admin_error(&error))),
    }
}

/// Resolve the launching Worker's own credential, never consulting Admin sources.
fn select_worker(
    source: &CredentialSource<'_>,
    configured_origin: &str,
    requires_admin: bool,
) -> Result<SelectedCredential, CliError> {
    if requires_admin {
        return Err(CliError::Usage(
            "this command requires an Admin credential; MYRLET_CREDENTIAL_MODE=worker allows \
             only the launching Worker credential and never falls back to Admin"
                .to_string(),
        ));
    }
    let Some(home) = source.home else {
        return Err(CliError::Usage(
            "MYRLET_CREDENTIAL_MODE=worker needs MYRLET_HOME (for worker/credentials.json)"
                .to_string(),
        ));
    };
    let home = resolve_home(home)?;
    let worker = load_worker_credentials(&home.worker_credentials(), configured_origin)
        .map_err(|error| CliError::Runtime(format!("MYRLET_CREDENTIAL_MODE=worker: {error}")))?;
    Ok(SelectedCredential::Worker {
        token: worker.credential,
    })
}

/// Reject a stored Admin credential whose origin differs from the configured Hub.
fn check_origin(configured_origin: &str, stored_origin: &str) -> Result<(), CliError> {
    if canonical_origin(stored_origin).as_deref() != Some(configured_origin) {
        return Err(CliError::Runtime(format!(
            "the stored Admin credential is bound to {stored_origin}, not {configured_origin}; \
             refusing to send it. Re-run `myrlet login` for this Hub."
        )));
    }
    Ok(())
}

/// Package an Admin credential for the configured origin.
fn bind_admin(
    configured_origin: &str,
    token: String,
    credential_id: Option<String>,
    tier: Option<ApiCredentialTier>,
) -> SelectedCredential {
    SelectedCredential::Admin {
        token,
        origin: configured_origin.to_string(),
        credential_id,
        tier,
    }
}

pub(super) fn resolve_home(home: &str) -> Result<MyrletHome, CliError> {
    MyrletHome::resolve(Some(Path::new(home))).map_err(|error| CliError::Runtime(error.to_string()))
}

fn admin_required() -> CliError {
    CliError::Usage(
        "this command requires an Admin credential: run `myrlet login`, set \
         MYRLET_ADMIN_TOKEN, or use a Hub-local Root operation with `--local` on the Hub host"
            .to_string(),
    )
}

/// Turn an Admin credential read failure into actionable text without leaking the token.
fn describe_admin_error(error: &AdminCredentialsError) -> String {
    match error {
        AdminCredentialsError::Missing(path) => {
            format!("no Admin credential at {path:?}; run `myrlet login` first")
        }
        AdminCredentialsError::Unsafe(path) => format!(
            "the Admin credential at {path:?} is a symlink or has an unsafe owner/mode; \
             refusing to use it"
        ),
        other => other.to_string(),
    }
}
