//! Selected-credential identity, permission-tier, and read-only Hub validation.

use std::path::Path;

use client::{Client, ClientError, HubAdmin};
use protocol::{load_worker_credentials, ApiCredentialTier};

use super::super::credential::{CredentialMode, SelectedCredential};
use super::super::Env;
use super::cli_message;
use super::paths::path_exists;
use crate::output::doctor::{AuthCheck, CheckStatus, DoctorCheck};

/// Validate the selected credential with one read-only owner-gated Hub request.
///
/// A `200` proves an Admin or Owner credential, while `403` carries the server-confirmed
/// `currentTier` for a valid Worker credential; `401` means the credential was rejected.
pub(crate) async fn auth_check(env: &Env<'_>) -> DoctorCheck {
    let mode = match CredentialMode::parse(env.credential_mode) {
        Ok(mode) => mode,
        Err(error) => {
            return DoctorCheck::auth(
                CheckStatus::Fail,
                cli_message(error),
                AuthCheck {
                    source: "invalid".to_string(),
                    ..AuthCheck::default()
                },
            );
        }
    };
    let origin = match super::super::credential::configured_origin(env.hub_url) {
        Ok(origin) => origin,
        Err(error) => {
            return DoctorCheck::auth(
                CheckStatus::Fail,
                cli_message(error),
                AuthCheck {
                    source: credential_source_hint(env, mode),
                    ..AuthCheck::default()
                },
            );
        }
    };
    let selected = match super::super::credential::select(&env.source(), false).await {
        Ok(selected) => selected,
        Err(error) => {
            let source = credential_source_hint(env, mode);
            let message = cli_message(error);
            let (status, detail) = if source == "none" {
                (
                    CheckStatus::Warn,
                    format!("no credential configured: {message}"),
                )
            } else {
                (CheckStatus::Fail, message)
            };
            return DoctorCheck::auth(
                status,
                detail,
                AuthCheck {
                    source,
                    hub_origin: Some(origin),
                    ..AuthCheck::default()
                },
            );
        }
    };

    let (token, source, kind, credential_id, worker_id, known_tier) = match selected {
        SelectedCredential::Admin {
            token,
            credential_id,
            tier,
            ..
        } => {
            let source = if credential_id.is_some() {
                "credentials.json"
            } else {
                "MYRLET_ADMIN_TOKEN"
            };
            (token, source, "admin", credential_id, None, tier)
        }
        SelectedCredential::Worker { token } => {
            let worker_id = env.home.and_then(|home| {
                let home = super::super::credential::resolve_home(home).ok()?;
                load_worker_credentials(&home.worker_credentials(), &origin)
                    .ok()
                    .map(|worker| worker.worker_id.as_str().to_string())
            });
            (
                token,
                "worker/credentials.json",
                "worker",
                None,
                worker_id,
                None,
            )
        }
    };

    let (status, detail, permission_tier, valid) =
        match probe_credential(&origin, &token, env.hub_ca_file, kind, known_tier).await {
            CredentialProbe::Valid { tier: None } => (
                CheckStatus::Warn,
                "API credential is valid but its permission tier could not be verified".to_string(),
                None,
                Some(true),
            ),
            CredentialProbe::Valid { tier: Some(tier) } => (
                CheckStatus::Ok,
                format!("{kind} credential is valid (tier {tier})"),
                Some(tier),
                Some(true),
            ),
            CredentialProbe::Invalid(message) => (CheckStatus::Fail, message, None, Some(false)),
            CredentialProbe::Unverified(message) => (
                CheckStatus::Warn,
                format!("could not verify credential with the Hub: {message}"),
                None,
                None,
            ),
        };
    DoctorCheck::auth(
        status,
        detail,
        AuthCheck {
            source: source.to_string(),
            hub_origin: Some(origin),
            credential_kind: Some(kind.to_string()),
            credential_id,
            worker_id,
            permission_tier,
            valid,
        },
    )
}

enum CredentialProbe {
    Valid { tier: Option<String> },
    Invalid(String),
    Unverified(String),
}

async fn probe_credential(
    origin: &str,
    token: &str,
    ca_file: Option<&str>,
    kind: &str,
    known_tier: Option<ApiCredentialTier>,
) -> CredentialProbe {
    let client = match Client::new_with_ca(origin, token, ca_file.map(Path::new)) {
        Ok(client) => client,
        Err(error) => {
            return CredentialProbe::Unverified(super::super::client_error_message(&error))
        }
    };
    match client.stats().await {
        Ok(_) => CredentialProbe::Valid {
            tier: if kind == "admin" {
                probe_api_tier(origin, token, ca_file, known_tier).await
            } else {
                Some("owner".to_string())
            },
        },
        Err(ClientError::Unauthorized(_)) => CredentialProbe::Invalid(
            "the Hub rejected the credential as missing, unknown, or revoked".to_string(),
        ),
        Err(ClientError::Http {
            status: 403,
            detail,
            ..
        }) => {
            if kind != "worker" {
                return CredentialProbe::Unverified(
                    "the Hub returned 403 Forbidden for an Admin credential".to_string(),
                );
            }
            let tier = detail.and_then(|detail| detail.current_tier.as_deref().map(str::to_owned));
            match tier.as_deref() {
                Some("worker") => CredentialProbe::Valid {
                    tier: Some("worker".to_string()),
                },
                _ => CredentialProbe::Unverified(
                    "the Hub returned 403 Forbidden without a worker-tier credential confirmation"
                        .to_string(),
                ),
            }
        }
        Err(error) => CredentialProbe::Unverified(super::super::client_error_message(&error)),
    }
}

/// Resolve the effective tier of a valid API/CLI credential. Stored credentials carry the
/// tier learned at login; an override token is probed against the read-only admin credential
/// listing, where a 403 names the caller's current tier.
async fn probe_api_tier(
    origin: &str,
    token: &str,
    ca_file: Option<&str>,
    known: Option<ApiCredentialTier>,
) -> Option<String> {
    if let Some(tier) = known {
        return Some(tier.as_str().to_owned());
    }
    let admin = HubAdmin::new(origin, token, ca_file.map(Path::new)).ok()?;
    match admin.list_credentials().await {
        // A successful list is itself proof of admin authority.
        Ok(_) => Some("admin".to_owned()),
        Err(ClientError::Http {
            status: 403,
            detail: Some(detail),
            ..
        }) => detail
            .current_tier
            .filter(|tier| matches!(tier.as_ref(), "admin" | "owner" | "readonly"))
            .map(|tier| tier.to_string()),
        Err(_) => None,
    }
}

fn credential_source_hint(env: &Env<'_>, mode: CredentialMode) -> String {
    if mode == CredentialMode::Worker {
        return "worker/credentials.json".to_string();
    }
    if env.admin_token.is_some() {
        return "MYRLET_ADMIN_TOKEN".to_string();
    }
    if let Some(home) = env.home {
        if let Ok(home) = super::super::credential::resolve_home(home) {
            if path_exists(&home.admin_credentials()) {
                return "credentials.json".to_string();
            }
            if path_exists(&home.worker_credentials()) {
                return "worker/credentials.json".to_string();
            }
        }
    }
    "none".to_string()
}
