//! Admin credential surfaces: authenticated per-device Admin CLI credential issuance, the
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

/// Random bytes behind one Admin CLI credential.
pub const ADMIN_CREDENTIAL_BYTES: usize = 32;
/// Maximum accepted display label for a per-device CLI/API credential, in UTF-8 bytes.
pub const MAX_ADMIN_CREDENTIAL_LABEL_BYTES: usize = 64;
/// Random bytes behind the shared Web Admin Token.
pub const WEB_ADMIN_TOKEN_BYTES: usize = 32;
/// Browser cookie carrying the Web Admin Token.
pub const WEB_ADMIN_COOKIE: &str = "myrlet_admin";
/// Browser persistence of that cookie: 365 days.
pub const WEB_ADMIN_COOKIE_MAX_AGE_SECONDS: u64 = 365 * 24 * 60 * 60;

/// Server-stored tier of one per-device CLI/API credential.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApiCredentialTier {
    #[default]
    Admin,
    Owner,
    Readonly,
}

impl ApiCredentialTier {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Owner => "owner",
            Self::Readonly => "readonly",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "admin" => Some(Self::Admin),
            "owner" => Some(Self::Owner),
            "readonly" => Some(Self::Readonly),
            _ => None,
        }
    }

    pub const fn is_admin(self) -> bool {
        matches!(self, Self::Admin)
    }

    pub const fn is_readonly(self) -> bool {
        matches!(self, Self::Readonly)
    }

    /// Every CLI/API credential tier may read global state; readonly is the least privilege.
    pub const fn is_global_reader(self) -> bool {
        true
    }

    /// Whether this tier may perform ordinary global Task/Schedule/Document/Chat/Inbox writes.
    pub const fn may_write(self) -> bool {
        !self.is_readonly()
    }
}

/// Validate an optional credential display label bound.
pub fn validate_admin_credential_label(label: Option<&str>) -> Result<(), &'static str> {
    match label {
        Some(label) if label.len() > MAX_ADMIN_CREDENTIAL_LABEL_BYTES => {
            Err("label must be at most 64 UTF-8 bytes")
        }
        _ => Ok(()),
    }
}

/// `POST /v1/admin/credentials` request body; both fields are optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueAdminCredentialRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<ApiCredentialTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl IssueAdminCredentialRequest {
    pub fn into_parts(self) -> Result<(ApiCredentialTier, Option<String>), &'static str> {
        validate_admin_credential_label(self.label.as_deref())?;
        Ok((self.tier.unwrap_or_default(), self.label))
    }
}

/// `POST /v1/admin/credentials` response: a newly issued per-device CLI/API credential.
/// The secret is returned once and only its verifier is stored.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueAdminCredentialResponse {
    pub credential_id: String,
    pub credential: String,
    #[serde(default)]
    pub tier: ApiCredentialTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl fmt::Debug for IssueAdminCredentialResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IssueAdminCredentialResponse")
            .field("credential_id", &self.credential_id)
            .field("credential", &"<redacted>")
            .field("tier", &self.tier)
            .field("label", &self.label)
            .finish()
    }
}

/// One issued CLI/API credential; never carries token material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminCredentialSummary {
    pub credential_id: String,
    #[serde(default)]
    pub tier: ApiCredentialTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub created_at_ms: i64,
}

/// `GET /v1/admin/credentials` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminCredentialListResponse {
    pub credentials: Vec<AdminCredentialSummary>,
    /// The credential ID authenticating this request, when it is a CLI credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_credential_id: Option<String>,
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
/// One `MYRLET_HOME` is one Hub context; the record binds the token to the canonical
/// `hubOrigin` so it is never sent to a different Hub.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdminCredentials {
    /// `scheme://host[:port]`, as the Hub origin that issued the credential.
    pub hub_origin: String,
    pub credential_id: String,
    /// Server-stored tier learned at login, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<ApiCredentialTier>,
    pub token: String,
}

impl fmt::Debug for AdminCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AdminCredentials")
            .field("hub_origin", &self.hub_origin)
            .field("credential_id", &self.credential_id)
            .field("tier", &self.tier)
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
    /// A complete binding names its canonical origin, an identity, and a token.
    pub fn is_complete(&self) -> bool {
        !self.hub_origin.is_empty() && !self.credential_id.is_empty() && !self.token.is_empty()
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
    /// readable but malformed or incomplete fails closed: silently downgrading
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

/// Read only the stored canonical `hubOrigin` from a root-level credential file.
///
/// Unlike [`load_admin_credentials`], this never returns or exposes the token and returns
/// `None` for an absent, unsafe, unreadable, malformed, or non-canonical record.
pub fn load_admin_hub_origin(path: &Path) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct HubOriginRecord {
        hub_origin: String,
    }
    let mut file = open_root_private_read(path).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    let record: HubOriginRecord = serde_json::from_slice(&bytes).ok()?;
    canonical_origin(&record.hub_origin)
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
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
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

/// One opaque credential identity, stable for the credential's lifetime.
pub fn random_credential_id() -> String {
    format!("adm_{}", random_secret(16))
}

/// Compose the self-identifying `<credentialId>.<secret>` token returned once at issuance.
pub fn self_identifying_credential(credential_id: &str, secret: &str) -> String {
    format!("{credential_id}.{secret}")
}

/// Split a self-identifying `<credentialId>.<secret>` token, if it has that shape.
pub fn split_self_identifying_credential(token: &str) -> Option<(&str, &str)> {
    let (credential_id, secret) = token.split_once('.')?;
    if credential_id.is_empty() || secret.is_empty() || credential_id.contains('.') {
        return None;
    }
    Some((credential_id, secret))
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
    fn secrets_are_hex() {
        let secret = random_secret(32);
        assert_eq!(secret.len(), 64);
        assert!(secret.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(random_credential_id().starts_with("adm_"));
    }

    #[test]
    fn self_identifying_tokens_split_and_labels_are_bounded_in_utf8_bytes() {
        assert_eq!(
            split_self_identifying_credential("adm_abc.secret"),
            Some(("adm_abc", "secret"))
        );
        assert_eq!(split_self_identifying_credential("bare-secret"), None);
        assert_eq!(split_self_identifying_credential("adm_abc."), None);
        assert_eq!(split_self_identifying_credential(".secret"), None);
        assert_eq!(
            self_identifying_credential("adm_abc", "secret"),
            "adm_abc.secret"
        );
        assert!(validate_admin_credential_label(Some(&"x".repeat(64))).is_ok());
        assert!(validate_admin_credential_label(Some(&"x".repeat(65))).is_err());
        // Multi-byte characters count by UTF-8 bytes, not scalar count.
        assert!(validate_admin_credential_label(Some(&"é".repeat(32))).is_ok());
        assert!(validate_admin_credential_label(Some(&"é".repeat(33))).is_err());
        assert!(validate_admin_credential_label(None).is_ok());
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
        let issued = IssueAdminCredentialResponse {
            credential_id: "adm_1".into(),
            credential: "secret".into(),
            tier: ApiCredentialTier::Owner,
            label: Some("ci bot".into()),
        };
        assert_eq!(
            serde_json::to_value(&issued).unwrap(),
            serde_json::json!({
                "credentialId": "adm_1",
                "credential": "secret",
                "tier": "owner",
                "label": "ci bot",
            })
        );
        assert!(!format!("{issued:?}").contains("secret"));
        let rotated = RotateWebAdminTokenResponse {
            web_admin_token: "secret".into(),
        };
        assert!(!format!("{rotated:?}").contains("secret"));
    }

    #[test]
    fn credential_documents_round_trip_with_a_redacted_debug() {
        let credentials = AdminCredentials {
            hub_origin: "https://hub.example".into(),
            credential_id: "adm_1".into(),
            tier: Some(ApiCredentialTier::Readonly),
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
        std::fs::write(&path, br#"{"hubOrigin":"https://hub.example"}"#).unwrap();
        make_private(&path);
        let incomplete = load_admin_credentials(&path).unwrap_err();
        assert!(!incomplete.may_fall_back(), "{incomplete}");
    }
}
