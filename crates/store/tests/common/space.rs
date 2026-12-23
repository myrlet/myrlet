//! Space catalog fixtures shared by the standalone store test binaries.

use protocol::{CreateSpaceRequest, SpaceId};
use store::HubStore;

use super::T0;

/// A create request for one named Space.
pub fn request(id: &str, name: &str) -> CreateSpaceRequest {
    CreateSpaceRequest {
        id: SpaceId::new(id),
        name: name.into(),
    }
}

/// Create one Space with an explicit display name.
pub async fn create_named(store: &HubStore, id: &str, name: &str) {
    store.create_space(request(id, name), T0).await.unwrap();
}

/// Create one Space whose display name defaults to the id.
pub async fn create_space(store: &HubStore, id: &str) {
    create_named(store, id, &format!("Space {id}")).await;
}
