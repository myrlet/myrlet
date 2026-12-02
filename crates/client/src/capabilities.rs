//! Hub capability list over any [`Transport`] (`authorization.md#capability-list`).

use myrlet_protocol::{
    is_capability_name, CapabilityListResponse, CreateCapabilityRequest, CreateCapabilityResponse,
    RemoveCapabilityResponse,
};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_segment, Client};
use crate::transport::Transport;
use crate::wire::encode_json;

impl<T: Transport> Client<T> {
    /// Read the Admin-managed capability list (`GET /v1/capabilities`).
    pub async fn list_capabilities(&self) -> Result<CapabilityListResponse, ClientError> {
        decode_direct(&self.get("/v1/capabilities").await?)
    }

    /// Add one capability name (`POST /v1/capabilities`); a duplicate returns `409`.
    pub async fn create_capability(
        &self,
        request: &CreateCapabilityRequest,
    ) -> Result<CreateCapabilityResponse, ClientError> {
        let body = self
            .post("/v1/capabilities", None, encode_json(request)?)
            .await?;
        decode_direct(&body)
    }

    /// Remove one capability name (`DELETE /v1/capabilities/{name}`).
    pub async fn remove_capability(
        &self,
        name: &str,
    ) -> Result<RemoveCapabilityResponse, ClientError> {
        if !is_capability_name(name) {
            return Err(invalid_segment());
        }
        let body = self
            .exchange(
                "DELETE",
                &format!("/v1/capabilities/{name}"),
                true,
                None,
                None,
            )
            .await?;
        decode_direct(&body)
    }
}
