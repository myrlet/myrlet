//! Workspace catalog operations over any [`Transport`].

use myrlet_protocol::{
    CreateWorkspaceRequest, DeleteWorkspaceResponse, UpdateWorkspaceRequest, Workspace,
    WorkspaceId, WorkspaceListResponse,
};

use crate::error::ClientError;
use crate::ops::{decode_direct, invalid_segment, Client};
use crate::transport::Transport;
use crate::wire::encode_json;

impl<T: Transport> Client<T> {
    /// The whole Workspace catalog (`GET /v1/workspaces`).
    pub async fn list_workspaces(&self) -> Result<WorkspaceListResponse, ClientError> {
        decode_direct(&self.get("/v1/workspaces").await?)
    }

    /// One Workspace (`GET /v1/workspaces/{id}`).
    pub async fn get_workspace(&self, id: &WorkspaceId) -> Result<Workspace, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_segment());
        }
        decode_direct(&self.get(&format!("/v1/workspaces/{id}")).await?)
    }

    /// Create one Workspace (`POST /v1/workspaces`).
    pub async fn create_workspace(
        &self,
        request: &CreateWorkspaceRequest,
    ) -> Result<Workspace, ClientError> {
        decode_direct(
            &self
                .post("/v1/workspaces", None, encode_json(request)?)
                .await?,
        )
    }

    /// Update one Workspace (`PATCH /v1/workspaces/{id}`).
    pub async fn update_workspace(
        &self,
        id: &WorkspaceId,
        request: &UpdateWorkspaceRequest,
    ) -> Result<Workspace, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_segment());
        }
        let path = format!("/v1/workspaces/{id}");
        decode_direct(
            &self
                .exchange("PATCH", &path, true, None, Some(encode_json(request)?))
                .await?,
        )
    }

    /// Delete one Workspace (`DELETE /v1/workspaces/{id}`).
    pub async fn delete_workspace(
        &self,
        id: &WorkspaceId,
    ) -> Result<DeleteWorkspaceResponse, ClientError> {
        if !id.is_canonical() {
            return Err(invalid_segment());
        }
        let path = format!("/v1/workspaces/{id}");
        decode_direct(&self.exchange("DELETE", &path, true, None, None).await?)
    }
}
