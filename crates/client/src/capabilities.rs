//! Hub capability list directly over the native client (`authorization.md#capability-list`).

use protocol::{
    is_capability_name, CapabilityListResponse, CreateCapabilityRequest, CreateCapabilityResponse,
    RemoveCapabilityResponse,
};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_id, Client};

impl Client {
    /// Read the Admin-managed capability list (`GET /v1/capabilities`).
    pub async fn list_capabilities(&self) -> Result<CapabilityListResponse, ClientError> {
        decode_direct(&self.get("/v1/capabilities").await?)
    }

    /// Add one capability name (`POST /v1/capabilities`); a duplicate returns `409`.
    pub async fn create_capability(
        &self,
        request: &CreateCapabilityRequest,
    ) -> Result<CreateCapabilityResponse, ClientError> {
        self.write_json(reqwest::Method::POST, "/v1/capabilities", None, request)
            .await
    }

    /// Remove one capability name (`DELETE /v1/capabilities/{name}`).
    pub async fn remove_capability(
        &self,
        name: &str,
    ) -> Result<RemoveCapabilityResponse, ClientError> {
        if !is_capability_name(name) {
            return Err(invalid_id());
        }
        self.delete_json(&format!("/v1/capabilities/{name}"), None)
            .await
    }
}
