//! Async `HubStore` facade for the Workspace catalog.
//!
//! Validation happens in [`crate::workspace`], so a direct call cannot bypass the
//! request rules the HTTP layer relies on.

use myrlet_protocol::{
    CreateWorkspaceRequest, DeleteWorkspaceResponse, HubEventEnvelope, UpdateWorkspaceRequest,
    Workspace, WorkspaceId, WorkspaceListResponse,
};

use crate::workspace;

store_facade! {
    conn,
    list_workspaces() -> WorkspaceListResponse { workspace::list_workspaces(conn) }
    get_workspace(id: WorkspaceId) -> Workspace { workspace::get_workspace(conn, &id) }
    create_workspace(request: CreateWorkspaceRequest, now_ms: i64)
        -> (Workspace, HubEventEnvelope)
    {
        workspace::create_workspace(conn, &request, now_ms)
    }
    update_workspace(id: WorkspaceId, request: UpdateWorkspaceRequest, now_ms: i64)
        -> (Workspace, HubEventEnvelope)
    {
        workspace::update_workspace(conn, &id, &request, now_ms)
    }
    remove_workspace(id: WorkspaceId, now_ms: i64)
        -> (DeleteWorkspaceResponse, HubEventEnvelope)
    {
        workspace::remove_workspace(conn, &id, now_ms)
    }
}
