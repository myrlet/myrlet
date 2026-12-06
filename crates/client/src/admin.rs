//! Remote Admin onboarding over the native transport: Hub identity, Device Authorization,
//! Web login, and Admin credential management (`hub-api.md#authentication-and-admin-credential-lifecycle`).
//!
//! Every call here is credential-scoped: a `HubAdmin` is built only from an Admin bearer,
//! and the unauthenticated probes deliberately never attach it, so a stored Admin token is
//! never sent to a Hub it was not issued by.

use myrlet_protocol::{
    AdminCredentialListResponse, AdminDeviceRequestListResponse, DeviceAuthorizationResponse,
    DeviceTokenResponse, HealthResponse, RotateWebAdminTokenResponse,
};

use crate::error::ClientError;
use crate::ops::decode_direct;
use crate::transport;

/// Build the verifying transport once so a command that probed the Hub reuses it.
pub fn transport_for(ca_file: Option<&std::path::Path>) -> Result<reqwest::Client, ClientError> {
    transport::client(ca_file)
}

/// An unauthenticated Hub probe plus, after construction, an Admin-authenticated client.
///
/// `new` refuses a base URL that is not an absolute `http(s)` origin because the bearer is
/// sent only to that exact origin.
pub struct HubAdmin {
    base_url: String,
    bearer: String,
    http: reqwest::Client,
}

/// Read the unauthenticated Hub identity at `base_url` (`GET /v1/health`).
///
/// No credential is ever attached, so this is safe to call against an unverified Hub
/// before deciding whether a stored token may be sent.
pub async fn probe_hub_identity(
    base_url: &str,
    ca_file: Option<&std::path::Path>,
) -> Result<HealthResponse, ClientError> {
    let http = transport::client(ca_file)?;
    let url = format!("{}/v1/health", normalize_origin(base_url)?);
    let (status, body) = transport::send(&http, "GET", &url, None, None, None).await?;
    if !(200..300).contains(&status) {
        return Err(ClientError::from_http_response(status, &body));
    }
    decode_direct(&body)
}

/// Start one Device Authorization request (`POST /v1/auth/device-requests`).
pub async fn start_device_authorization(
    base_url: &str,
    ca_file: Option<&std::path::Path>,
) -> Result<DeviceAuthorizationResponse, ClientError> {
    let http = transport::client(ca_file)?;
    let url = format!("{}/v1/auth/device-requests", normalize_origin(base_url)?);
    let (status, body) = transport::send(&http, "POST", &url, None, None, None).await?;
    if !(200..300).contains(&status) {
        return Err(ClientError::from_http_response(status, &body));
    }
    decode_direct(&body)
}

/// Poll one Device Authorization request with `Authorization: Device <deviceCode>`.
pub async fn poll_device_token(
    base_url: &str,
    ca_file: Option<&std::path::Path>,
    device_code: &str,
) -> Result<DeviceTokenResponse, ClientError> {
    let http = transport::client(ca_file)?;
    let url = format!("{}/v1/auth/device-token", normalize_origin(base_url)?);
    let authorization = format!("Device {device_code}");
    let (status, body) =
        transport::send_with_authorization(&http, "POST", &url, &authorization, None).await?;
    // `202` and `200` are both meaningful bodies; the tagged enum distinguishes them.
    if status != 200 && status != 202 {
        return Err(ClientError::from_http_response(status, &body));
    }
    decode_direct(&body)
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

    /// Pending Device Authorization requests.
    pub async fn list_device_requests(
        &self,
    ) -> Result<AdminDeviceRequestListResponse, ClientError> {
        decode_direct(&self.get("/v1/admin/device-requests").await?)
    }

    /// Approve one pending request.
    pub async fn approve_device_request(&self, request_id: &str) -> Result<(), ClientError> {
        self.post_empty(&format!(
            "/v1/admin/device-requests/{}/approve",
            encode_segment(request_id)?
        ))
        .await
        .map(|_| ())
    }

    /// Deny one pending request.
    pub async fn deny_device_request(&self, request_id: &str) -> Result<(), ClientError> {
        self.post_empty(&format!(
            "/v1/admin/device-requests/{}/deny",
            encode_segment(request_id)?
        ))
        .await
        .map(|_| ())
    }

    /// Issued Admin CLI credentials.
    pub async fn list_credentials(&self) -> Result<AdminCredentialListResponse, ClientError> {
        decode_direct(&self.get("/v1/admin/credentials").await?)
    }

    /// Revoke one Admin CLI credential.
    pub async fn revoke_credential(&self, credential_id: &str) -> Result<(), ClientError> {
        let path = format!("/v1/admin/credentials/{}", encode_segment(credential_id)?);
        self.exchange("DELETE", &path, None).await.map(|_| ())
    }

    /// Rotate the shared Web Admin Token; the new token is returned once.
    pub async fn rotate_web_token(&self) -> Result<RotateWebAdminTokenResponse, ClientError> {
        decode_direct(&self.post_empty("/v1/admin/web-token/rotate").await?)
    }

    async fn get(&self, path: &str) -> Result<Vec<u8>, ClientError> {
        self.exchange("GET", path, None).await
    }

    async fn post_empty(&self, path: &str) -> Result<Vec<u8>, ClientError> {
        self.exchange("POST", path, None).await
    }

    async fn exchange(
        &self,
        method: &str,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, ClientError> {
        let url = format!("{}{path}", self.base_url);
        let (status, body) =
            transport::send(&self.http, method, &url, Some(&self.bearer), None, body).await?;
        if (200..300).contains(&status) {
            return Ok(body);
        }
        Err(ClientError::from_http_response(status, &body))
    }
}

/// Reject an empty or oversized identifier before it is interpolated into a path.
fn encode_segment(raw: &str) -> Result<String, ClientError> {
    if raw.is_empty()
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

/// Require an absolute `http(s)` base URL with no query or fragment; drop any trailing slash.
pub(crate) fn normalize_origin(raw: &str) -> Result<String, ClientError> {
    let parsed =
        url::Url::parse(raw.trim()).map_err(|_| ClientError::InvalidUrl(raw.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        return Err(ClientError::InvalidUrl(raw.to_string()));
    }
    Ok(parsed.origin().ascii_serialization())
}
