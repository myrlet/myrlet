//! Constant-time Admin / Worker authentication and permission-tier checks
//! (`authorization.md`).
//!
//! Admin has two remote credential forms — a per-device Admin CLI bearer and a browser
//! session cookie issued after the shared Web login credential (random token or chosen
//! passphrase) is verified — plus the Hub-local OS capability, which never reaches HTTP. The
//! Admin CLI verifier is checked before the Worker verifier, so a colliding token can only
//! ever authenticate as Admin and never as a Worker.

use axum::http::{header::AUTHORIZATION, HeaderMap};
use myrlet_protocol::{PermissionTier, WorkerId, WEB_ADMIN_COOKIE};
use myrlet_store::{AuthenticatedAdmin, AuthenticatedWorker, StoreError};

use crate::error::ApiError;
use crate::state::HubState;

const BEARER_PREFIX: &str = "Bearer ";
const DEVICE_PREFIX: &str = "Device ";

/// One authenticated caller and the authority the Hub grants it.
///
/// The tier always comes from server-controlled state: a remote Admin cannot become a
/// Worker principal, and a Worker credential cannot choose its own tier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// A remote Admin: a per-device CLI credential, or a browser session cookie.
    Admin(AdminCredential),
    Worker {
        worker_id: WorkerId,
        tier: PermissionTier,
    },
}

/// How a remote Admin request authenticated, retained for self-revocation and SSE
/// revalidation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminCredential {
    /// `Authorization: Bearer <token>` for a per-device Admin CLI credential.
    Cli {
        credential_id: String,
        token: String,
    },
    /// The shared `myrlet_admin` cookie carrying an opaque browser session credential.
    Web { session: String },
}

impl AdminCredential {
    /// The credential ID a CLI bearer authenticated, when this is a CLI credential.
    pub fn credential_id(&self) -> Option<&str> {
        match self {
            Self::Cli { credential_id, .. } => Some(credential_id),
            Self::Web { .. } => None,
        }
    }
}

impl Caller {
    /// The Worker identity of a Worker principal, or `None` for the Admin principal.
    pub fn worker_id(&self) -> Option<&WorkerId> {
        match self {
            Self::Admin(_) => None,
            Self::Worker { worker_id, .. } => Some(worker_id),
        }
    }

    /// Whether the caller may read global Tasks, Workers, and the event stream.
    pub fn is_global(&self) -> bool {
        match self {
            Self::Admin(_) => true,
            Self::Worker { tier, .. } => tier.is_global(),
        }
    }

    /// The `worker` / `owner` / `admin` label used in authorization errors.
    pub fn tier_label(&self) -> &'static str {
        match self {
            Self::Admin(_) => "admin",
            Self::Worker { tier, .. } => tier.as_str(),
        }
    }

    /// The Worker identity of a Worker principal, or an internal error for a global caller.
    ///
    /// Worker-scoped handlers never receive a global caller, so `None` here is a
    /// programming error rather than a caller-supplied condition.
    pub fn worker_scope(&self) -> Result<WorkerId, ApiError> {
        self.worker_id().cloned().ok_or_else(ApiError::internal)
    }

    /// The remote Admin credential, when this caller is the Admin principal.
    pub fn admin_credential(&self) -> Option<&AdminCredential> {
        match self {
            Self::Admin(credential) => Some(credential),
            Self::Worker { .. } => None,
        }
    }
}

/// Read one `Authorization: Bearer <token>` header; empty tokens never authenticate.
pub fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let token = value.strip_prefix(BEARER_PREFIX)?;
    if token.is_empty() || token.contains(char::is_whitespace) {
        return None;
    }
    Some(token)
}

/// Read the `Authorization: Device <deviceCode>` header of a Device Authorization poll.
///
/// The device code is never a bearer credential and is accepted on no other route.
pub fn extract_device(headers: &HeaderMap) -> Result<&str, ApiError> {
    let value = headers
        .get(AUTHORIZATION)
        .ok_or_else(ApiError::missing_authorization)?;
    let value = value
        .to_str()
        .map_err(|_| ApiError::malformed_authorization())?;
    let token = value
        .strip_prefix(DEVICE_PREFIX)
        .ok_or_else(ApiError::malformed_authorization)?;
    if token.is_empty() || token.contains(char::is_whitespace) {
        return Err(ApiError::malformed_authorization());
    }
    Ok(token)
}

/// Read the bearer token, distinguishing a missing header, a malformed scheme, and an
/// unusable token so a caller can correct the request without trial and error.
fn bearer_token(headers: &HeaderMap) -> Result<&str, ApiError> {
    let value = headers
        .get(AUTHORIZATION)
        .ok_or_else(ApiError::missing_authorization)?;
    let value = value
        .to_str()
        .map_err(|_| ApiError::malformed_authorization())?;
    let token = value
        .strip_prefix(BEARER_PREFIX)
        .ok_or_else(ApiError::malformed_authorization)?;
    if token.is_empty() || token.contains(char::is_whitespace) {
        return Err(ApiError::malformed_authorization());
    }
    Ok(token)
}

/// Read one `myrlet_admin` cookie value, if present and non-empty.
pub(crate) fn web_cookie_token(headers: &HeaderMap) -> Option<&str> {
    for header in headers.get_all(axum::http::header::COOKIE) {
        let Ok(value) = header.to_str() else {
            continue;
        };
        for pair in value.split(';') {
            let pair = pair.trim();
            let Some((name, token)) = pair.split_once('=') else {
                continue;
            };
            if name.trim() == WEB_ADMIN_COOKIE && !token.is_empty() {
                return Some(token);
            }
        }
    }
    None
}

/// Resolve the remote Admin principal from a CLI bearer token.
async fn cli_admin(state: &HubState, token: &str) -> Result<Option<AdminCredential>, ApiError> {
    let found = state
        .store
        .authenticate_admin_bearer(token.to_string())
        .await
        .map_err(ApiError::from)?;
    Ok(found.map(|admin| AdminCredential::Cli {
        credential_id: admin.credential_id.unwrap_or_default(),
        token: token.to_owned(),
    }))
}

/// Resolve the remote Admin principal from the Web cookie's browser session.
async fn web_admin(state: &HubState, session: &str) -> Result<Option<AdminCredential>, ApiError> {
    // With the Web UI disabled, the browser surface does not authenticate at all, even with
    // a previously issued cookie or the still-provisioned Web credential.
    if !state.config.ui_enabled {
        return Ok(None);
    }
    let found = state
        .store
        .authenticate_web_session(session.to_string())
        .await
        .map_err(ApiError::from)?;
    Ok(found.map(|_| AdminCredential::Web {
        session: session.to_owned(),
    }))
}

/// Resolve the Worker principal from its stored SHA-256 verifier in constant time.
///
/// The Admin principal is a distinct identity, so an Admin token is never accepted here
/// even if an operator misconfigured it to equal a stored Worker verifier. This keeps WSS,
/// claims, Progress, Result, and Finish strictly Worker-originated.
pub async fn require_worker(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<AuthenticatedWorker, ApiError> {
    let token = bearer_token(headers)?;
    if cli_admin(state, token).await?.is_some() {
        return Err(ApiError::unauthorized());
    }
    authenticate_worker(state, token).await
}

/// Check the Worker verifier for a token already rejected as the Admin principal.
async fn authenticate_worker(
    state: &HubState,
    token: &str,
) -> Result<AuthenticatedWorker, ApiError> {
    match state.store.authenticate_worker(token.to_string()).await {
        Ok(worker) => Ok(worker),
        Err(StoreError::Unauthorized) => Err(ApiError::unauthorized()),
        Err(error) => Err(ApiError::from(error)),
    }
}

/// Resolve either principal. Authentication always runs before any body is read.
///
/// A CLI bearer is checked before the Worker verifier; the same-origin Web Admin cookie is
/// accepted last, so a browser session reaches the read and coordination routes exactly as
/// an Admin CLI credential does. The cookie is accepted here and in [`require_admin`];
/// [`require_admin_cli`] is the one route family that refuses it.
pub async fn authenticate(state: &HubState, headers: &HeaderMap) -> Result<Caller, ApiError> {
    match bearer_token(headers) {
        Ok(token) => {
            if let Some(credential) = cli_admin(state, token).await? {
                return Ok(Caller::Admin(credential));
            }
            let worker = authenticate_worker(state, token).await?;
            Ok(Caller::Worker {
                worker_id: worker.worker_id,
                tier: worker.permission_tier,
            })
        }
        // A missing or malformed bearer may still be a browser session.
        Err(bearer_error) => match web_cookie_token(headers) {
            Some(token) => match web_admin(state, token).await? {
                Some(credential) => Ok(Caller::Admin(credential)),
                None => Err(ApiError::unauthorized()),
            },
            None => Err(bearer_error),
        },
    }
}

/// Resolve an Admin caller from either the CLI bearer or the same-origin Web cookie.
///
/// The Web cookie is accepted only for same-origin browser requests; its `SameSite=Strict`
/// attribute plus the state-changing `Origin` check enforce that on the transport.
pub async fn authenticate_admin(state: &HubState, headers: &HeaderMap) -> Result<Caller, ApiError> {
    if let Some(token) = extract_bearer(headers) {
        if let Some(credential) = cli_admin(state, token).await? {
            return Ok(Caller::Admin(credential));
        }
        // A bearer that is not an Admin credential falls through to the Worker check so a
        // valid Worker credential receives `403`, not `401`.
        return worker_or_forbidden(state, token).await;
    }
    if let Some(token) = web_cookie_token(headers) {
        if let Some(credential) = web_admin(state, token).await? {
            return Ok(Caller::Admin(credential));
        }
        return Err(ApiError::unauthorized());
    }
    Err(ApiError::missing_authorization())
}

/// Map a non-Admin bearer to its tier denial, or `401` when it authenticates nothing.
async fn worker_or_forbidden(state: &HubState, token: &str) -> Result<Caller, ApiError> {
    match state.store.authenticate_worker(token.to_string()).await {
        Ok(worker) => Err(ApiError::forbidden(
            "the admin tier is required",
            worker.permission_tier.as_str(),
            "admin",
        )),
        Err(StoreError::Unauthorized) => Err(ApiError::unauthorized()),
        Err(error) => Err(ApiError::from(error)),
    }
}

/// Require the Admin principal (CLI bearer or Web cookie) for system administration.
pub async fn require_admin(state: &HubState, headers: &HeaderMap) -> Result<Caller, ApiError> {
    authenticate_admin(state, headers).await
}

/// Require the Admin principal authenticated by a CLI bearer only.
///
/// The Web cookie is refused so the shared Web Admin Token is never returned to frontend
/// JavaScript by the rotation route.
pub async fn require_admin_cli(state: &HubState, headers: &HeaderMap) -> Result<Caller, ApiError> {
    let caller = authenticate_admin(state, headers).await?;
    match caller.admin_credential() {
        Some(AdminCredential::Cli { .. }) => Ok(caller),
        _ => Err(ApiError::forbidden(
            "this route requires an Admin CLI credential",
            "admin",
            "admin",
        )),
    }
}

/// Require a global reader: the Admin principal or an `owner`-tier Worker.
pub async fn require_global_reader(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<Caller, ApiError> {
    let caller = authenticate(state, headers).await?;
    if caller.is_global() {
        return Ok(caller);
    }
    Err(ApiError::forbidden(
        "the owner or admin tier is required for global reads",
        caller.tier_label(),
        "owner",
    ))
}

/// Revalidate a retained remote Admin credential, returning its identity when it still
/// authenticates. Used by long-lived Admin SSE streams.
pub async fn revalidate_admin(
    state: &HubState,
    credential: &AdminCredential,
) -> Option<AuthenticatedAdmin> {
    match credential {
        AdminCredential::Cli { token, .. } => state
            .store
            .authenticate_admin_bearer(token.clone())
            .await
            .ok()
            .flatten(),
        AdminCredential::Web { session } => state
            .store
            .authenticate_web_session(session.clone())
            .await
            .ok()
            .flatten(),
    }
}

#[cfg(test)]
mod cookie_tests {
    use super::web_cookie_token;
    use axum::http::{HeaderMap, HeaderValue};

    #[test]
    fn reads_the_admin_cookie_pair_among_other_cookies() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_static("theme=dark; myrlet_admin=abc123; other=x"),
        );
        assert_eq!(web_cookie_token(&headers), Some("abc123"));
    }

    #[test]
    fn ignores_a_cookie_header_without_the_admin_pair() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_static("theme=dark"),
        );
        assert_eq!(web_cookie_token(&headers), None);
        assert_eq!(web_cookie_token(&HeaderMap::new()), None);
    }
}
