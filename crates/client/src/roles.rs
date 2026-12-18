//! Role (Task Blueprint) management over the native client.

use protocol::{DeleteRoleResponse, PutRoleRequest, RoleListResponse, RoleName, RoleRecord};

use crate::error::ClientError;
use crate::ops::{decode_direct, Client};
use crate::wire::encode_json;

impl Client {
    /// All Roles, name-ordered (`GET /v1/roles`).
    pub async fn list_roles(&self) -> Result<RoleListResponse, ClientError> {
        decode_direct(&self.get("/v1/roles").await?)
    }

    /// One Role by canonical name (`GET /v1/roles/{name}`).
    pub async fn get_role(&self, name: &RoleName) -> Result<RoleRecord, ClientError> {
        decode_direct(&self.get(&format!("/v1/roles/{name}")).await?)
    }

    /// Create or replace one Role (`PUT /v1/roles/{name}`).
    pub async fn put_role(
        &self,
        name: &RoleName,
        request: &PutRoleRequest,
    ) -> Result<RoleRecord, ClientError> {
        decode_direct(
            &self
                .exchange(
                    reqwest::Method::PUT,
                    &format!("/v1/roles/{name}"),
                    true,
                    None,
                    Some(encode_json(request)),
                )
                .await?,
        )
    }

    /// Delete one Role (`DELETE /v1/roles/{name}`).
    pub async fn delete_role(&self, name: &RoleName) -> Result<DeleteRoleResponse, ClientError> {
        decode_direct(
            &self
                .exchange(
                    reqwest::Method::DELETE,
                    &format!("/v1/roles/{name}"),
                    true,
                    None,
                    None,
                )
                .await?,
        )
    }
}
