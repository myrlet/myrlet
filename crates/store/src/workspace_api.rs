//! Async `HubStore` facade for the Workspace catalog.
//!
//! Validation happens in [`crate::workspace`], so a direct call cannot bypass the
//! request rules the HTTP layer relies on.

use myrlet_protocol::{
    CreateWorkspaceRequest, DeleteWorkspaceResponse, HubEventEnvelope, UpdateWorkspaceRequest,
    Workspace, WorkspaceId, WorkspaceListResponse,
};

use crate::{workspace, HubStore, StoreError};

impl HubStore {
    pub async fn list_workspaces(&self) -> Result<WorkspaceListResponse, StoreError> {
        self.db.call(|conn| workspace::list_workspaces(conn)).await
    }

    pub async fn get_workspace(&self, id: WorkspaceId) -> Result<Workspace, StoreError> {
        self.db
            .call(move |conn| workspace::get_workspace(conn, &id))
            .await
    }

    pub async fn create_workspace(
        &self,
        request: CreateWorkspaceRequest,
        now_ms: i64,
    ) -> Result<(Workspace, HubEventEnvelope), StoreError> {
        self.db
            .call(move |conn| workspace::create_workspace(conn, &request, now_ms))
            .await
    }

    pub async fn update_workspace(
        &self,
        id: WorkspaceId,
        request: UpdateWorkspaceRequest,
        now_ms: i64,
    ) -> Result<(Workspace, HubEventEnvelope), StoreError> {
        self.db
            .call(move |conn| workspace::update_workspace(conn, &id, &request, now_ms))
            .await
    }

    pub async fn remove_workspace(
        &self,
        id: WorkspaceId,
        now_ms: i64,
    ) -> Result<(DeleteWorkspaceResponse, HubEventEnvelope), StoreError> {
        self.db
            .call(move |conn| workspace::remove_workspace(conn, &id, now_ms))
            .await
    }
}
