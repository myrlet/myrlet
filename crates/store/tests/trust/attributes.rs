//! Admin-set Worker attributes (`permissionTier`, `name`, `roles`): the Hub-stored values
//! never come from `worker.yaml`, and every change appends one `worker.updated` event.

use std::collections::HashSet;

use protocol::{PermissionTier, WorkerApprovalStatus, WorkerUpdateRequest};
use store::{HubStore, StoreError};

use super::helpers::{pair, T0};

fn request(
    tier: Option<PermissionTier>,
    name: Option<&str>,
    roles: Option<&[&str]>,
) -> WorkerUpdateRequest {
    WorkerUpdateRequest {
        permission_tier: tier,
        name: name.map(str::to_owned),
        roles: roles.map(|roles| roles.iter().map(|role| (*role).to_owned()).collect()),
    }
}

#[tokio::test]
async fn name_and_roles_are_stored_and_exposed_on_the_owner_and_admin_views() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = pair(&store).await;
    store.approve_worker(worker_id.clone(), T0).await.unwrap();

    let (response, event) = store
        .update_worker_attributes(
            worker_id.clone(),
            request(None, Some("builder"), Some(&["gpu", "nightly"])),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(response.name.as_deref(), Some("builder"));
    assert_eq!(response.roles, vec!["gpu", "nightly"]);
    let event = event.expect("an attribute change emits an event");
    assert_eq!(event.kind, "worker.updated");
    assert_eq!(
        event.payload["changedFields"],
        serde_json::json!(["name", "roles"])
    );

    // The Snapshot and both detail views carry the same stored attributes.
    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(snapshot[0].name.as_deref(), Some("builder"));
    assert_eq!(snapshot[0].roles, vec!["gpu", "nightly"]);

    let admin = store
        .worker_detail(
            worker_id.clone(),
            HashSet::new(),
            Default::default(),
            store::access::WorkerView::Admin,
            50,
        )
        .await
        .unwrap();
    assert_eq!(admin.worker.name.as_deref(), Some("builder"));
    assert_eq!(admin.worker.permission_tier, PermissionTier::Worker);
    assert_eq!(admin.created_at_ms, Some(T0));

    let owner = store
        .worker_detail(
            worker_id.clone(),
            HashSet::new(),
            Default::default(),
            store::access::WorkerView::Owner,
            0,
        )
        .await
        .unwrap();
    assert_eq!(owner.worker.name.as_deref(), Some("builder"));
    assert_eq!(owner.worker.permission_tier, PermissionTier::Worker);
    assert!(owner.created_at_ms.is_none());
    assert!(owner.claimable_task_ids.is_empty());
}

#[tokio::test]
async fn one_field_can_change_while_the_others_are_preserved() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = pair(&store).await;
    store
        .update_worker_attributes(
            worker_id.clone(),
            request(Some(PermissionTier::Owner), Some("builder"), Some(&["gpu"])),
            T0,
        )
        .await
        .unwrap();

    // Changing only the name keeps the tier and the roles.
    let (response, event) = store
        .update_worker_attributes(worker_id.clone(), request(None, Some("renamed"), None), T0)
        .await
        .unwrap();
    assert_eq!(response.permission_tier, PermissionTier::Owner);
    assert_eq!(response.name.as_deref(), Some("renamed"));
    assert_eq!(response.roles, vec!["gpu"]);
    assert_eq!(
        event.unwrap().payload["changedFields"],
        serde_json::json!(["name"])
    );
}

#[tokio::test]
async fn invalid_attributes_are_rejected() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = pair(&store).await;
    let blank_name = store
        .update_worker_attributes(worker_id.clone(), request(None, Some("  "), None), T0)
        .await;
    assert!(matches!(blank_name, Err(StoreError::InvalidInput(_))));
    let long_role = "r".repeat(protocol::MAX_ROLE_CHARS + 1);
    let bad_role = store
        .update_worker_attributes(
            worker_id,
            request(None, None, Some(&[long_role.as_str()])),
            T0,
        )
        .await;
    assert!(matches!(bad_role, Err(StoreError::InvalidInput(_))));
}

#[tokio::test]
async fn a_revoked_worker_cannot_have_attributes_changed() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = pair(&store).await;
    store.revoke_worker(worker_id.clone(), T0).await.unwrap();
    let denied = store
        .update_worker_attributes(worker_id.clone(), request(None, Some("x"), None), T0)
        .await;
    assert!(matches!(denied, Err(StoreError::InvalidTransition)));
    assert_eq!(
        store
            .get_worker(worker_id, HashSet::new(), Default::default())
            .await
            .unwrap()
            .approval,
        WorkerApprovalStatus::Revoked
    );
}
