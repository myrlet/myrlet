//! Remote Admin credential management over the native transport: per-device Admin CLI
//! credential issuance and Web login credential rotation
//! (`hub-api.md#authentication-and-admin-credential-lifecycle`).
//!
//! Every call here is credential-scoped: a `HubAdmin` is built only from an Admin bearer,
//! and is never attached to an unauthenticated request.

use protocol::{
    AdminCredentialListResponse, IssueAdminCredentialRequest, IssueAdminCredentialResponse,
    RotateWebAdminTokenResponse,
};

use crate::error::ClientError;
use crate::ops::decode_direct;
use crate::transport;

/// An unauthenticated Hub probe plus, after construction, an Admin-authenticated client.
///
/// `new` canonicalizes the base URL to one absolute `http(s)` origin because the bearer is
/// sent only to that exact origin.
pub struct HubAdmin {
    base_url: String,
    bearer: String,
    http: reqwest::Client,
}

impl HubAdmin {
    /// Build an Admin-authenticated client for exactly `base_url`.
    pub fn new(
        base_url: &str,
        bearer: impl Into<String>,
        ca_file: Option<&std::path::Path>,
    ) -> Result<Self, ClientError> {
        Ok(Self {
            base_url: normalize_origin(base_url)?,
            bearer: bearer.into(),
            http: transport::client(ca_file)?,
        })
    }

    /// Issue one new per-device CLI/API credential; the secret is returned once.
    pub async fn issue_credential(
        &self,
        request: &IssueAdminCredentialRequest,
    ) -> Result<IssueAdminCredentialResponse, ClientError> {
        let body = crate::wire::encode_json(request)?;
        let response = self
            .exchange(reqwest::Method::POST, "/v1/admin/credentials", Some(body))
            .await?;
        decode_direct(&response)
    }

    /// Issued Admin CLI credentials.
    pub async fn list_credentials(&self) -> Result<AdminCredentialListResponse, ClientError> {
        decode_direct(&self.get("/v1/admin/credentials").await?)
    }

    /// Revoke one Admin CLI credential.
    pub async fn revoke_credential(&self, credential_id: &str) -> Result<(), ClientError> {
        let path = format!("/v1/admin/credentials/{}", encode_segment(credential_id)?);
        self.exchange(reqwest::Method::DELETE, &path, None)
            .await
            .map(|_| ())
    }

    /// Rotate the shared Web Admin Token; the new token is returned once.
    pub async fn rotate_web_token(&self) -> Result<RotateWebAdminTokenResponse, ClientError> {
        decode_direct(&self.post_empty("/v1/admin/web-token/rotate").await?)
    }

    async fn get(&self, path: &str) -> Result<bytes::Bytes, ClientError> {
        self.exchange(reqwest::Method::GET, path, None).await
    }

    async fn post_empty(&self, path: &str) -> Result<bytes::Bytes, ClientError> {
        self.exchange(reqwest::Method::POST, path, None).await
    }

    async fn exchange(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<bytes::Bytes, ClientError> {
        let url = format!("{}{path}", self.base_url);
        transport::send(&self.http, method, &url, Some(&self.bearer), None, body).await
    }
}

/// Reject an empty, dot-segment, or oversized identifier before it is interpolated into a path.
fn encode_segment(raw: &str) -> Result<String, ClientError> {
    if raw.is_empty()
        || matches!(raw, "." | "..")
        || raw.len() > 128
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return Err(ClientError::InvalidArgument(
            "the identifier must be a short ASCII token".to_string(),
        ));
    }
    Ok(raw.to_string())
}

/// Return the canonical HTTP(S) origin, rejecting hostless URLs and embedded credentials.
fn normalize_origin(raw: &str) -> Result<String, ClientError> {
    protocol::canonical_origin(raw)
        .ok_or_else(|| ClientError::InvalidUrl("expected an HTTP(S) origin".into()))
}

#[cfg(test)]
mod tests {
    use super::HubAdmin;
    use crate::ClientError;

    #[test]
    fn admin_clients_bind_to_one_canonical_origin() {
        let admin = HubAdmin::new(
            "https://Hub.Example:443/ignored/path?query=1#fragment",
            "private-marker",
            None,
        )
        .expect("the URL names a valid HTTP origin");
        assert_eq!(admin.base_url, "https://hub.example");
    }

    #[test]
    fn userinfo_and_non_http_origins_are_rejected_without_echoing_them() {
        for raw in [
            "https://private-marker@hub.example",
            "ftp://hub.example/private-marker",
            "private-marker",
        ] {
            let error = HubAdmin::new(raw, "private-marker", None)
                .err()
                .expect("an invalid origin must be rejected");
            assert!(matches!(error, ClientError::InvalidUrl(_)), "{error:?}");
            assert!(!format!("{error:?} {error}").contains("private-marker"));
        }
    }
}
