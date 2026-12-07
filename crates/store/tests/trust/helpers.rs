//! Shared pairing, policy, and connection fixtures for the Worker trust suites.
//!
//! The trust suites exercise one canonical Worker, so the pairing helpers come straight
//! from the shared [`crate::common`] fixtures; only trust-specific policy and report
//! helpers live here.

use myrlet_protocol::{TaskDefinition, WorkerInventory};
use myrlet_store::HubStore;

pub(super) use crate::common::task::claim;
pub(super) use crate::common::worker::{inventory, list_capability, pair, worker};
pub(super) use crate::common::T0;

/// A Task that only a Worker reporting `capability` may claim.
pub(super) fn definition(capability: &str) -> TaskDefinition {
    let mut definition = crate::common::task::definition("trust");
    definition.routing.required_capabilities = vec![capability.into()];
    definition
}

pub(super) async fn set_policy(store: &HubStore, approval: bool) {
    store
        .update_settings(
            myrlet_protocol::UpdateSecurityTrustRequest {
                require_worker_approval: Some(approval),
            },
            T0,
        )
        .await
        .unwrap();
}

/// Report an inventory, which is the only way a Worker's scheduling facts change.
pub(super) async fn connect(store: &HubStore, inventory: WorkerInventory) {
    store
        .record_inventory(worker(), inventory, T0)
        .await
        .unwrap();
}

pub(super) async fn approve(store: &HubStore) {
    store.approve_worker(worker(), T0).await.unwrap();
}
