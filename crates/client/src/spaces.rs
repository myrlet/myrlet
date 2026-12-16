//! Space catalog operations directly over the native client.

use protocol::{
    CreateSpaceRequest, DeleteSpaceGrantResponse, DeleteSpaceResponse, PutSpaceGrantRequest, Space,
    SpaceGrant, SpaceGrantListResponse, SpaceId, SpaceListResponse, UpdateSpaceRequest, WorkerId,
};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_id, Client};
use crate::wire::encode_json;

impl Client {
    /// The whole Space catalog (`GET /v1/spaces`).
    pub async fn list_spaces(&self) -> Result<SpaceListResponse, ClientError> {
        decode_direct(&self.get("/v1/spaces").await?)
    }

    /// One Space (`GET /v1/spaces/{id}`).
    pub async fn get_space(&self, id: &SpaceId) -> Result<Space, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_id());
        }
        decode_direct(&self.get(&format!("/v1/spaces/{id}")).await?)
    }

    /// Create one Space (`POST /v1/spaces`).
    pub async fn create_space(&self, request: &CreateSpaceRequest) -> Result<Space, ClientError> {
        decode_direct(&self.post("/v1/spaces", None, encode_json(request)).await?)
    }

    /// Update one Space (`PATCH /v1/spaces/{id}`).
    pub async fn update_space(
        &self,
        id: &SpaceId,
        request: &UpdateSpaceRequest,
    ) -> Result<Space, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_id());
        }
        let path = format!("/v1/spaces/{id}");
        decode_direct(
            &self
                .exchange(
                    reqwest::Method::PATCH,
                    &path,
                    true,
                    None,
                    Some(encode_json(request)),
                )
                .await?,
        )
    }

    /// Delete one Space (`DELETE /v1/spaces/{id}`).
    pub async fn delete_space(&self, id: &SpaceId) -> Result<DeleteSpaceResponse, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_id());
        }
        let path = format!("/v1/spaces/{id}");
        decode_direct(
            &self
                .exchange(reqwest::Method::DELETE, &path, true, None, None)
                .await?,
        )
    }

    /// Explicit Worker grants for one Space (`GET /v1/spaces/{id}/grants`).
    pub async fn list_space_grants(
        &self,
        id: &SpaceId,
    ) -> Result<SpaceGrantListResponse, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_id());
        }
        decode_direct(&self.get(&format!("/v1/spaces/{id}/grants")).await?)
    }

    /// Create or change one explicit Worker grant
    /// (`PUT /v1/spaces/{id}/grants/{workerId}`).
    pub async fn put_space_grant(
        &self,
        id: &SpaceId,
        worker_id: &WorkerId,
        request: &PutSpaceGrantRequest,
    ) -> Result<SpaceGrant, ClientError> {
        if !id.is_canonical() || !worker_id.is_canonical() {
            return Err(invalid_id());
        }
        let path = format!("/v1/spaces/{id}/grants/{worker_id}");
        decode_direct(
            &self
                .exchange(
                    reqwest::Method::PUT,
                    &path,
                    true,
                    None,
                    Some(encode_json(request)),
                )
                .await?,
        )
    }

    /// Revoke one explicit Worker grant (`DELETE /v1/spaces/{id}/grants/{workerId}`).
    pub async fn delete_space_grant(
        &self,
        id: &SpaceId,
        worker_id: &WorkerId,
    ) -> Result<DeleteSpaceGrantResponse, ClientError> {
        if !id.is_canonical() || !worker_id.is_canonical() {
            return Err(invalid_id());
        }
        let path = format!("/v1/spaces/{id}/grants/{worker_id}");
        decode_direct(
            &self
                .exchange(reqwest::Method::DELETE, &path, true, None, None)
                .await?,
        )
    }
}
