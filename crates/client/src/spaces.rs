//! Space catalog operations directly over the native client.

use myrlet_protocol::{
    CreateSpaceRequest, DeleteSpaceResponse, UpdateSpaceRequest, Space,
    SpaceId, SpaceListResponse,
};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_segment, Client};
use crate::wire::encode_json;

impl Client {
    /// The whole Space catalog (`GET /v1/spaces`).
    pub async fn list_spaces(&self) -> Result<SpaceListResponse, ClientError> {
        decode_direct(&self.get("/v1/spaces").await?)
    }

    /// One Space (`GET /v1/spaces/{id}`).
    pub async fn get_space(&self, id: &SpaceId) -> Result<Space, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_segment());
        }
        decode_direct(&self.get(&format!("/v1/spaces/{id}")).await?)
    }

    /// Create one Space (`POST /v1/spaces`).
    pub async fn create_space(
        &self,
        request: &CreateSpaceRequest,
    ) -> Result<Space, ClientError> {
        decode_direct(
            &self
                .post("/v1/spaces", None, encode_json(request))
                .await?,
        )
    }

    /// Update one Space (`PATCH /v1/spaces/{id}`).
    pub async fn update_space(
        &self,
        id: &SpaceId,
        request: &UpdateSpaceRequest,
    ) -> Result<Space, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_segment());
        }
        let path = format!("/v1/spaces/{id}");
        decode_direct(
            &self
                .exchange("PATCH", &path, true, None, Some(encode_json(request)))
                .await?,
        )
    }

    /// Delete one Space (`DELETE /v1/spaces/{id}`).
    pub async fn delete_space(
        &self,
        id: &SpaceId,
    ) -> Result<DeleteSpaceResponse, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_segment());
        }
        let path = format!("/v1/spaces/{id}");
        decode_direct(&self.exchange("DELETE", &path, true, None, None).await?)
    }
}
