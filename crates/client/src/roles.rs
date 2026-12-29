//! Role (Task Blueprint) management over the native client.

use protocol::{DeleteRoleResponse, PutRoleRequest, RoleListResponse, RoleName, RoleRecord};

use crate::error::ClientError;
use crate::ops::Client;

impl Client {
    /// All Roles, name-ordered (`GET /v1/roles`).
    pub async fn list_roles(&self) -> Result<RoleListResponse, ClientError> {
        self.get_json("/v1/roles").await
    }

    /// One Role by canonical name (`GET /v1/roles/{name}`).
    pub async fn get_role(&self, name: &RoleName) -> Result<RoleRecord, ClientError> {
        self.get_json(&format!("/v1/roles/{name}")).await
    }

    /// Create or replace one Role (`PUT /v1/roles/{name}`).
    pub async fn put_role(
        &self,
        name: &RoleName,
        request: &PutRoleRequest,
    ) -> Result<RoleRecord, ClientError> {
        self.write_json(
            reqwest::Method::PUT,
            &format!("/v1/roles/{name}"),
            None,
            request,
        )
        .await
    }

    /// Delete one Role (`DELETE /v1/roles/{name}`).
    pub async fn delete_role(&self, name: &RoleName) -> Result<DeleteRoleResponse, ClientError> {
        self.delete_json(&format!("/v1/roles/{name}"), None).await
    }
}
