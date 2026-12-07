//! Async `HubStore` facade for the Space catalog.
//!
//! Validation happens in [`crate::space`], so a direct call cannot bypass the
//! request rules the HTTP layer relies on.

use myrlet_protocol::{
    CreateSpaceRequest, DeleteSpaceResponse, HubEventEnvelope, Space, SpaceId, SpaceListResponse,
    UpdateSpaceRequest,
};

use crate::space;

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
}
