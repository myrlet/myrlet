//! Async `HubStore` facade for the Space catalog.
//!
//! Validation happens in [`crate::space`], so a direct call cannot bypass the
//! request rules the HTTP layer relies on.

use protocol::{
    CreateSpaceRequest, DeleteSpaceGrantResponse, DeleteSpaceResponse, HubEventEnvelope,
    PutSpaceGrantRequest, Space, SpaceGrant, SpaceGrantListResponse, SpaceId, SpaceListResponse,
    UpdateSpaceRequest, WorkerId,
};

use crate::{grants, space};

store_facade! {
    conn,
    list_spaces() -> SpaceListResponse { space::list_spaces(conn) }
    get_space(id: SpaceId) -> Space { space::get_space(conn, &id) }
    create_space(request: CreateSpaceRequest, now_ms: i64)
        -> (Space, HubEventEnvelope)
    {
        space::create_space(conn, &request, now_ms)
    }
    update_space(id: SpaceId, request: UpdateSpaceRequest, now_ms: i64)
        -> (Space, HubEventEnvelope)
    {
        space::update_space(conn, &id, &request, now_ms)
    }
    remove_space(id: SpaceId, now_ms: i64)
        -> (DeleteSpaceResponse, HubEventEnvelope)
    {
        space::remove_space(conn, &id, now_ms)
    }
    list_space_grants(space_id: SpaceId) -> SpaceGrantListResponse {
        grants::list_grants(conn, &space_id)
    }
    put_space_grant(space_id: SpaceId, worker_id: WorkerId, request: PutSpaceGrantRequest, now_ms: i64)
        -> (SpaceGrant, Option<HubEventEnvelope>)
    {
        grants::put_grant(conn, &space_id, &worker_id, &request, now_ms)
    }
    delete_space_grant(space_id: SpaceId, worker_id: WorkerId, now_ms: i64)
        -> (DeleteSpaceGrantResponse, HubEventEnvelope)
    {
        grants::delete_grant(conn, &space_id, &worker_id, now_ms)
    }
}

impl crate::HubStore {
    /// The Space catalog visible to one Worker: only Spaces it may read.
    pub async fn list_spaces_for_worker(
        &self,
        worker_id: WorkerId,
    ) -> Result<SpaceListResponse, crate::StoreError> {
        self.db
            .call(move |conn| {
                let ids = grants::list_spaces_for_worker(conn, &worker_id)?;
                let mut spaces = Vec::with_capacity(ids.len());
                for id in ids {
                    if let Ok(space) = space::get_space(conn, &id) {
                        spaces.push(space);
                    }
                }
                Ok(SpaceListResponse { spaces })
            })
            .await
    }

    /// One Space when the Worker may read it; otherwise `None` (HTTP `404`).
    pub async fn worker_get_space(
        &self,
        worker_id: WorkerId,
        id: SpaceId,
    ) -> Result<Option<Space>, crate::StoreError> {
        self.db
            .call(move |conn| {
                if !grants::has_access(conn, &worker_id, &id, protocol::SpaceAccessLevel::Read)? {
                    return Ok(None);
                }
                match space::get_space(conn, &id) {
                    Ok(space) => Ok(Some(space)),
                    Err(crate::StoreError::NotFound) => Ok(None),
                    Err(error) => Err(error),
                }
            })
            .await
    }

    /// Whether one Worker has at least `required` access on a Space.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn worker_space_access(
        &self,
        worker_id: WorkerId,
        space_id: SpaceId,
        required: protocol::SpaceAccessLevel,
    ) -> Result<bool, crate::StoreError> {
        self.db
            .call(move |conn| grants::has_access(conn, &worker_id, &space_id, required))
            .await
    }

    /// Worker IDs holding at least `required` access on one Space.
    pub async fn workers_with_space_access(
        &self,
        space_id: SpaceId,
        required: protocol::SpaceAccessLevel,
    ) -> Result<std::collections::HashSet<WorkerId>, crate::StoreError> {
        self.db
            .call(move |conn| grants::workers_with_access(conn, &space_id, required))
            .await
    }
}
