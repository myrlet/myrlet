//! Server-controlled Worker permission tier: pairing defaults, Admin-only changes,
//! rotation/re-pair semantics, and the fresh-schema default.

use std::collections::HashMap;

use myrlet_protocol::PermissionTier;
use myrlet_store::{HubStore, StoreError};

use super::helpers::{pair, T0};

fn update(tier: PermissionTier) -> myrlet_protocol::WorkerUpdateRequest {
    myrlet_protocol::WorkerUpdateRequest {
        permission_tier: Some(tier),
        ..Default::default()
    }
}

#[tokio::test]
async fn permission_tier_lifecycle_is_server_controlled() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = pair(&store).await;

    // A new pairing defaults to the least-privileged tier.
    let authenticated = store.authenticate_worker(credential.clone()).await.unwrap();
    assert_eq!(authenticated.worker_id, worker_id);
    assert_eq!(authenticated.permission_tier, PermissionTier::Worker);

    // Only an explicit, Admin-set update elevates the same credential.
    let (promoted, event) = store
        .update_worker_attributes(worker_id.clone(), update(PermissionTier::Owner), T0)
        .await
        .unwrap();
    let event = event.expect("a tier change emits an event");
    assert_eq!(event.kind, "worker.updated");
    assert_eq!(
        event.payload["changedFields"],
        serde_json::json!(["permissionTier"])
    );
    assert_eq!(promoted.permission_tier, PermissionTier::Owner);
    assert_eq!(
        store
            .authenticate_worker(credential.clone())
            .await
            .unwrap()
            .permission_tier,
        PermissionTier::Owner
    );

    // Repeating the same update changes nothing and emits no event.
    let (same, no_event) = store
        .update_worker_attributes(worker_id.clone(), update(PermissionTier::Owner), T0)
        .await
        .unwrap();
    assert_eq!(same.permission_tier, PermissionTier::Owner);
    assert!(no_event.is_none());

    // Rotation preserves the tier and fences the old credential.
    let rotated = store
        .rotate_worker_credential("hub_1".into(), worker_id.clone(), T0)
        .await
        .unwrap()
        .0;
    assert!(matches!(
        store.authenticate_worker(credential).await,
        Err(StoreError::Unauthorized)
    ));
    assert_eq!(
        store
            .authenticate_worker(rotated.credential.clone())
            .await
            .unwrap()
            .permission_tier,
        PermissionTier::Owner
    );

    // Demotion is also explicit and effective immediately.
    store
        .update_worker_attributes(worker_id.clone(), update(PermissionTier::Worker), T0)
        .await
        .unwrap();
    assert_eq!(
        store
            .authenticate_worker(rotated.credential)
            .await
            .unwrap()
            .permission_tier,
        PermissionTier::Worker
    );
}

#[tokio::test]
async fn repairing_a_revoked_worker_resets_the_tier() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = pair(&store).await;
    store
        .update_worker_attributes(worker_id.clone(), update(PermissionTier::Owner), T0)
        .await
        .unwrap();
    store.revoke_worker(worker_id.clone(), T0).await.unwrap();

    // A revoked Worker cannot have its attributes changed, mirroring its other operations.
    let denied = store
        .update_worker_attributes(worker_id.clone(), update(PermissionTier::Owner), T0)
        .await;
    assert!(matches!(denied, Err(StoreError::InvalidTransition)));

    let (repaired, credential) = pair(&store).await;
    assert_eq!(repaired, worker_id);
    assert_eq!(
        store
            .get_worker(worker_id.clone(), HashMap::new())
            .await
            .unwrap()
            .permission_tier,
        PermissionTier::Worker
    );
    assert_eq!(
        store
            .authenticate_worker(credential)
            .await
            .unwrap()
            .permission_tier,
        PermissionTier::Worker
    );
}

#[tokio::test]
async fn a_fresh_schema_carries_the_worker_tier_and_attribute_columns() {
    // Pre-release: the V1 schema is created fresh, with no in-place migration step.
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    myrlet_store::schema::initialize(&connection).unwrap();
    connection
        .execute(
            "INSERT INTO workers (worker_id, token_sha256, created_at_ms) \
             VALUES ('wkr_000000000000', 'deadbeef', 1)",
            [],
        )
        .unwrap();
    let (tier, roles): (String, String) = connection
        .query_row(
            "SELECT permission_tier, roles_json FROM workers WHERE worker_id = 'wkr_000000000000'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(tier, "worker", "a fresh Worker defaults to the safe tier");
    assert_eq!(roles, "[]");
}
