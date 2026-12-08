//! Admin credential surfaces: Device Authorization wire DTOs, the per-device CLI
//! credential document, the shared Web login credential (a randomly generated token or an
//! operator-chosen passphrase), and its browser sessions
//! (`authorization.md#admin-credential-lifecycle`).
//!
//! Every secret this module issues is high entropy and is stored only as a verifier on the
//! Hub. A passphrase verifier is salted and costed in [`crate::password`]; the plaintext
//! exists only in the trusted operator's terminal and process memory. Nothing here is
//! logged.

use std::fmt;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths::{open_root_private_read, write_root_private_file_atomic, PathError};

/// Device Authorization request lifetime, from creation to expiry.
pub const DEVICE_REQUEST_LIFETIME_MS: i64 = 10 * 60 * 1_000;
/// Minimum interval a polling CLI waits between requests.
pub const DEVICE_POLL_INTERVAL_SECONDS: u64 = 5;
/// Maximum successful creations per rolling minute per Hub.
pub const DEVICE_CREATION_RATE_PER_MINUTE: usize = 30;
/// A terminal request row is kept this long after its original expiry.
pub const DEVICE_TERMINAL_RETENTION_MS: i64 = 10 * 60 * 1_000;
/// Random bytes behind one Admin CLI credential.
pub const ADMIN_CREDENTIAL_BYTES: usize = 32;
/// Random bytes behind one Device Authorization device code.
pub const ADMIN_DEVICE_CODE_BYTES: usize = 32;
/// Characters in one display user code.
pub const ADMIN_USER_CODE_CHARS: usize = 8;
/// Random bytes behind the shared Web Admin Token.
pub const WEB_ADMIN_TOKEN_BYTES: usize = 32;
/// Browser cookie carrying the Web Admin Token.
pub const WEB_ADMIN_COOKIE: &str = "myrlet_admin";
/// Browser persistence of that cookie: 365 days.
pub const WEB_ADMIN_COOKIE_MAX_AGE_SECONDS: u64 = 365 * 24 * 60 * 60;
/// Crockford Base32 alphabet without the ambiguous `I`, `L`, `O`, and `U`.
const USER_CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// `POST /v1/auth/device-requests` response.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAuthorizationResponse {
    /// Non-secret identifier the approving operator matches.
    pub request_id: String,
    /// High-entropy polling secret, held only in CLI process memory.
    pub device_code: String,
    /// Short display code for the approving operator.
    pub user_code: String,
    pub verification_url: String,
    pub expires_at_ms: i64,
    pub poll_interval_seconds: u64,
}

impl fmt::Debug for DeviceAuthorizationResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DeviceAuthorizationResponse")
            .field("request_id", &self.request_id)
            .field("device_code", &"<redacted>")
            .field("user_code", &self.user_code)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("poll_interval_seconds", &self.poll_interval_seconds)
            .finish_non_exhaustive()
    }
}

/// `POST /v1/auth/device-token` success body, tagged by `status`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DeviceTokenResponse {
    /// `202`: the request exists and is still awaiting approval.
    Pending { poll_interval_seconds: u64 },
    /// `200`: one-time redemption of the newly issued Admin CLI credential.
    Approved {
        hub_id: String,
        credential_id: String,
        credential: String,
    },
}

impl fmt::Debug for DeviceTokenResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pending {
                poll_interval_seconds,
            } => formatter
                .debug_struct("Pending")
                .field("poll_interval_seconds", poll_interval_seconds)
                .finish(),
            Self::Approved {
                hub_id,
                credential_id,
                ..
            } => formatter
                .debug_struct("Approved")
                .field("hub_id", hub_id)
                .field("credential_id", credential_id)
                .field("credential", &"<redacted>")
                .finish(),
        }
    }
}

/// One pending Device Authorization request, without its device code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminDeviceRequestSummary {
    pub request_id: String,
    pub user_code: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
}

/// `GET /v1/admin/device-requests` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminDeviceRequestListResponse {
    pub requests: Vec<AdminDeviceRequestSummary>,
}

/// One issued Admin CLI credential; never carries token material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminCredentialSummary {
    pub credential_id: String,
    pub created_at_ms: i64,
}

/// `GET /v1/admin/credentials` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminCredentialListResponse {
    pub credentials: Vec<AdminCredentialSummary>,
}

/// `POST /v1/admin/web-token/rotate` response: displayed once, never persisted.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RotateWebAdminTokenResponse {
    pub web_admin_token: String,
}

impl fmt::Debug for RotateWebAdminTokenResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RotateWebAdminTokenResponse")
            .field("web_admin_token", &"<redacted>")
            .finish()
    }
}

/// Durable binding stored at `$MYRLET_HOME/credentials.json` (`0600`).
///
/// One `MYRLET_HOME` is one Hub context; the record binds the token to the issuing
/// `hubId` and canonical `hubOrigin` so it is never sent to a different Hub.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdminCredentials {
    pub hub_id: String,
    /// `scheme://host[:port]`, as the Hub origin that issued the credential.
    pub hub_origin: String,
    pub credential_id: String,
    pub token: String,
}

impl fmt::Debug for AdminCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AdminCredentials")
            .field("hub_id", &self.hub_id)
            .field("hub_origin", &self.hub_origin)
            .field("credential_id", &self.credential_id)
            .field("token", &"<redacted>")
            .finish()
    }
}

#[cfg(test)]
fn make_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

impl AdminCredentials {
    /// A complete binding names a Hub, its canonical origin, an identity, and a token.
    pub fn is_complete(&self) -> bool {
        !self.hub_id.is_empty()
            && !self.hub_origin.is_empty()
            && !self.credential_id.is_empty()
            && !self.token.is_empty()
    }
}

/// Failure to load the Admin credential document.
#[derive(Debug, thiserror::Error)]
pub enum AdminCredentialsError {
    #[error("no Admin credential at {0:?}; run `myrlet login` first")]
    Missing(PathBuf),
    #[error("Admin credential at {path:?} is unreadable: {source}")]
    Unreadable {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Admin credential path {0:?} is unsafe to read")]
    Unsafe(PathBuf),
    #[error("Admin credential at {path:?} is not a valid credential document")]
    Document {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("Admin credential at {0:?} is incomplete")]
    Incomplete(PathBuf),
}

impl AdminCredentialsError {
    /// Whether the Worker credential file may be tried instead.
    ///
    /// Only an absent or unreadable Admin file falls back. A file that exists and is
    /// readable but malformed, incomplete, or unsafe fails closed: silently downgrading
    /// would run an Admin command under Worker authority.
    pub fn may_fall_back(&self) -> bool {
        // An unsafe path (symlink, foreign owner, or a widened mode) is not readable as a
        // credential, so only a readable-but-invalid document fails closed.
        matches!(
            self,
            Self::Missing(_) | Self::Unreadable { .. } | Self::Unsafe(_)
        )
    }
}

/// Load the stored binding from the root-level credential file.
pub fn load_admin_credentials(path: &Path) -> Result<AdminCredentials, AdminCredentialsError> {
    let mut file = match open_root_private_read(path) {
        Ok(file) => file,
        Err(PathError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
            return Err(AdminCredentialsError::Missing(path.to_path_buf()))
        }
        Err(PathError::Io { source, .. }) => {
            return Err(AdminCredentialsError::Unreadable {
                path: path.to_path_buf(),
                source,
            })
        }
        Err(_) => return Err(AdminCredentialsError::Unsafe(path.to_path_buf())),
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|source| AdminCredentialsError::Unreadable {
            path: path.to_path_buf(),
            source,
        })?;
    let credentials: AdminCredentials =
        serde_json::from_slice(&bytes).map_err(|source| AdminCredentialsError::Document {
            path: path.to_path_buf(),
            source,
        })?;
    if !credentials.is_complete() {
        return Err(AdminCredentialsError::Incomplete(path.to_path_buf()));
    }
    Ok(credentials)
}

/// Atomically persist the binding as a `0600` file.
pub fn save_admin_credentials(
    path: &Path,
    credentials: &AdminCredentials,
) -> Result<(), PathError> {
    let bytes = serde_json::to_vec_pretty(credentials).unwrap_or_default();
    write_root_private_file_atomic(path, &bytes)
}

/// Remove the stored Admin credential; absent is success.
pub fn clear_admin_credentials(path: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Canonical `scheme://host[:port]` origin of an absolute HTTP(S) Hub URL.
///
/// Default ports are omitted, the scheme and host are lowercase, and any path, query, or
/// fragment is dropped, so two spellings of the same origin compare equal.
pub fn canonical_origin(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        return None;
    }
    let origin = parsed.origin();
    Some(origin.ascii_serialization())
}

/// One high-entropy lowercase-hex secret of `bytes` random bytes.
pub fn random_secret(bytes: usize) -> String {
    use rand::RngCore;
    let mut buffer = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buffer);
    hex(&buffer)
}

/// One short display user code, e.g. `7K3M9QZX`.
pub fn random_user_code() -> String {
    use rand::RngCore;
    let mut buffer = [0u8; 5];
    rand::thread_rng().fill_bytes(&mut buffer);
    let mut bits: u64 = 0;
    for byte in buffer {
        bits = (bits << 8) | u64::from(byte);
    }
    let mut code = String::with_capacity(ADMIN_USER_CODE_CHARS);
    for shift in (0..ADMIN_USER_CODE_CHARS).rev() {
        let index = ((bits >> (shift * 5)) & 0x1f) as usize;
        code.push(USER_CODE_ALPHABET[index] as char);
    }
    code
}

/// One high-entropy non-secret request identifier.
pub fn random_request_id() -> String {
    format!("req_{}", random_secret(16))
}

/// One opaque credential identity, stable for the credential's lifetime.
pub fn random_credential_id() -> String {
    format!("adm_{}", random_secret(16))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_hex_and_user_codes_use_the_unambiguous_alphabet() {
        let secret = random_secret(32);
        assert_eq!(secret.len(), 64);
        assert!(secret.bytes().all(|byte| byte.is_ascii_hexdigit()));
        for _ in 0..64 {
            let code = random_user_code();
            assert_eq!(code.len(), ADMIN_USER_CODE_CHARS);
            assert!(code.bytes().all(|byte| USER_CODE_ALPHABET.contains(&byte)));
            assert!(!code.contains(['I', 'L', 'O', 'U']));
        }
        assert!(random_request_id().starts_with("req_"));
        assert!(random_credential_id().starts_with("adm_"));
    }

    #[test]
    fn origins_are_canonical_and_http_s_only() {
        assert_eq!(
            canonical_origin("https://Hub.Example").unwrap(),
            "https://hub.example"
        );
        assert_eq!(
            canonical_origin("https://hub.example:443/path?q=1").unwrap(),
            "https://hub.example"
        );
        assert_eq!(
            canonical_origin("http://127.0.0.1:4140").unwrap(),
            "http://127.0.0.1:4140"
        );
        assert!(canonical_origin("ws://hub.example").is_none());
        assert!(canonical_origin("not a url").is_none());
    }

    #[test]
    fn wire_shapes_are_camel_case_and_never_debug_the_token() {
        let pending = DeviceTokenResponse::Pending {
            poll_interval_seconds: 5,
        };
        assert_eq!(
            serde_json::to_value(&pending).unwrap(),
            serde_json::json!({ "status": "pending", "pollIntervalSeconds": 5 })
        );
        let approved = DeviceTokenResponse::Approved {
            hub_id: "hub_1".into(),
            credential_id: "adm_1".into(),
            credential: "secret".into(),
        };
        assert_eq!(
            serde_json::to_value(&approved).unwrap(),
            serde_json::json!({
                "status": "approved",
                "hubId": "hub_1",
                "credentialId": "adm_1",
                "credential": "secret",
            })
        );
        assert!(!format!("{approved:?}").contains("secret"));
        let rotated = RotateWebAdminTokenResponse {
            web_admin_token: "secret".into(),
        };
        assert!(!format!("{rotated:?}").contains("secret"));
    }

    #[test]
    fn credential_documents_round_trip_with_a_redacted_debug() {
        let credentials = AdminCredentials {
            hub_id: "hub_1".into(),
            hub_origin: "https://hub.example".into(),
            credential_id: "adm_1".into(),
            token: "secret".into(),
        };
        assert!(credentials.is_complete());
        assert!(!format!("{credentials:?}").contains("secret"));
        let encoded = serde_json::to_string(&credentials).unwrap();
        let decoded: AdminCredentials = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, credentials);
    }

    #[test]
    fn only_a_readable_but_invalid_document_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credentials.json");
        let missing = load_admin_credentials(&path).unwrap_err();
        assert!(missing.may_fall_back(), "{missing}");
        std::fs::write(&path, b"not json").unwrap();
        make_private(&path);
        let malformed = load_admin_credentials(&path).unwrap_err();
        assert!(!malformed.may_fall_back(), "{malformed}");
        std::fs::write(&path, br#"{"hubId":"hub_1"}"#).unwrap();
        make_private(&path);
        let incomplete = load_admin_credentials(&path).unwrap_err();
        assert!(!incomplete.may_fall_back(), "{incomplete}");
    }
}
