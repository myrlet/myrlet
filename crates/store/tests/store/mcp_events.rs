//! Durable MCP Events subscriptions, target visibility, and sealed signing-key storage.

use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;

use flate2::read::GzDecoder;
use protocol::{
    CreateSpaceRequest, EventFilter, EventName, EventPrincipalKind, SpaceId, TaskDefinition,
    WebhookSigningKey, MAX_EVENT_SUBSCRIPTIONS, MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL,
};
use serde_json::{json, Value};
use store::{HubStore, NewSubscription, StoreError};
use tar::Archive;

use crate::support::*;

const EVENT_TTL_MS: i64 = 86_400_000;
const CALLBACK_URL: &str = "https://receiver.example.test/mcp-events/callback";
const PRINCIPAL_ID: &str = "adm_events";

fn signing_key(byte: u8) -> WebhookSigningKey {
    WebhookSigningKey::from_bytes(vec![byte; 32]).unwrap()
}

fn capped_subscription(principal_id: &str, ordinal: usize, expires_at_ms: i64) -> NewSubscription {
    let event = EventName::InboxAttentionRequired;
    let filter = EventFilter::parse(event, &json!({"space_id": "general"})).unwrap();
    let callback_url = format!("https://receiver.example.test/cap/{ordinal}");
    let id = protocol::subscription_id(
        EventPrincipalKind::Admin,
        principal_id,
        event,
        &filter,
        &callback_url,
    );
    NewSubscription {
        id,
        principal_kind: EventPrincipalKind::Admin,
        principal_id: principal_id.to_owned(),
        event_name: event,
        filter,
        callback_url,
        signing_key: signing_key((ordinal % 128) as u8),
        expires_at_ms,
    }
}

async fn subscribe_at(
    store: &HubStore,
    event: EventName,
    arguments: Value,
    url: &str,
    signing_key: WebhookSigningKey,
    expires_at_ms: i64,
    now_ms: i64,
) -> String {
    let filter = EventFilter::parse(event, &arguments).unwrap();
    let id =
        protocol::subscription_id(EventPrincipalKind::Admin, PRINCIPAL_ID, event, &filter, url);
    store
        .put_mcp_event_subscription(
            NewSubscription {
                id: id.clone(),
                principal_kind: EventPrincipalKind::Admin,
                principal_id: PRINCIPAL_ID.to_owned(),
                event_name: event,
                filter,
                callback_url: url.to_owned(),
                signing_key,
                expires_at_ms,
            },
            now_ms,
        )
        .await
        .unwrap();
    id
}

async fn claimed_task_in_general(store: &HubStore, key: &str) -> (WorkerId, String, TaskId) {
    let (worker_id, credential) = enrolled(store).await;
    let mut definition: TaskDefinition = definition("MCP Events source Task");
    definition.space_id = SpaceId::new("general");
    let task = submit(store, key, definition).await;
    store
        .claim_task(worker_id.clone(), claim(&task.id), T0)
        .await
        .unwrap();
    (worker_id, credential, task.id)
}

#[tokio::test]
async fn active_subscription_caps_allow_refresh_and_check_global_and_principal_limits() {
    let store = HubStore::open_in_memory().unwrap();
    let principal = "capacity-principal";
    for ordinal in 0..MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL {
        store
            .put_mcp_event_subscription(
                capped_subscription(principal, ordinal, T0 + EVENT_TTL_MS),
                T0,
            )
            .await
            .unwrap();
    }

    let over_principal = store
        .put_mcp_event_subscription(
            capped_subscription(
                principal,
                MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL,
                T0 + EVENT_TTL_MS,
            ),
            T0,
        )
        .await;
    assert!(matches!(
        over_principal,
        Err(StoreError::EventSubscriptionLimitExceeded { max })
            if max == MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL
    ));
    assert!(matches!(
        store
            .check_mcp_event_subscription_capacity(
                EventPrincipalKind::Admin,
                principal.to_owned(),
                T0
            )
            .await,
        Err(StoreError::EventSubscriptionLimitExceeded { max })
            if max == MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL
    ));

    let refreshed = store
        .put_mcp_event_subscription(
            capped_subscription(principal, 0, T0 + EVENT_TTL_MS + 1_000),
            T0 + 1,
        )
        .await
        .unwrap();
    assert_eq!(refreshed.expires_at_ms, T0 + EVENT_TTL_MS + 1_000);

    for ordinal in MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL..MAX_EVENT_SUBSCRIPTIONS {
        let owner = format!(
            "capacity-principal-{}",
            ordinal / MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL
        );
        store
            .put_mcp_event_subscription(capped_subscription(&owner, ordinal, T0 + EVENT_TTL_MS), T0)
            .await
            .unwrap();
    }

    let over_global = store
        .put_mcp_event_subscription(
            capped_subscription(
                "another-principal",
                MAX_EVENT_SUBSCRIPTIONS,
                T0 + EVENT_TTL_MS,
            ),
            T0,
        )
        .await;
    assert!(matches!(
        over_global,
        Err(StoreError::EventSubscriptionLimitExceeded { max })
            if max == MAX_EVENT_SUBSCRIPTIONS
    ));
    assert!(matches!(
        store
            .check_mcp_event_subscription_capacity(
                EventPrincipalKind::Admin,
                "another-principal".to_owned(),
                T0
            )
            .await,
        Err(StoreError::EventSubscriptionLimitExceeded { max })
            if max == MAX_EVENT_SUBSCRIPTIONS
    ));

    let last_owner = format!(
        "capacity-principal-{}",
        (MAX_EVENT_SUBSCRIPTIONS - 1) / MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL
    );
    let refreshed = store
        .put_mcp_event_subscription(
            capped_subscription(
                &last_owner,
                MAX_EVENT_SUBSCRIPTIONS - 1,
                T0 + EVENT_TTL_MS + 2_000,
            ),
            T0 + 2,
        )
        .await
        .expect("refreshing an existing active identity must ignore both caps");
    assert_eq!(refreshed.expires_at_ms, T0 + EVENT_TTL_MS + 2_000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_subscription_creates_at_cap_boundary_commit_exactly_one() {
    let store = std::sync::Arc::new(HubStore::open_in_memory().unwrap());
    let principal = "racing-principal";
    for ordinal in 0..MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL - 1 {
        store
            .put_mcp_event_subscription(
                capped_subscription(principal, ordinal, T0 + EVENT_TTL_MS),
                T0,
            )
            .await
            .unwrap();
    }

    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let mut handles = Vec::new();
    for ordinal in
        MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL - 1..MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL + 1
    {
        let store = std::sync::Arc::clone(&store);
        let barrier = std::sync::Arc::clone(&barrier);
        let input = capped_subscription(principal, ordinal, T0 + EVENT_TTL_MS);
        handles.push(tokio::spawn(async move {
            barrier.wait().await;
            store.put_mcp_event_subscription(input, T0).await
        }));
    }
    let first = handles.remove(0).await.unwrap();
    let second = handles.remove(0).await.unwrap();
    let outcomes = [first, second];
    assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| matches!(
                outcome,
                Err(StoreError::EventSubscriptionLimitExceeded { max })
                    if *max == MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL
            ))
            .count(),
        1
    );
    let active = store
        .list_mcp_event_subscriptions()
        .await
        .unwrap()
        .into_iter()
        .filter(|subscription| subscription.principal_id == principal && subscription.is_active(T0))
        .count();
    assert_eq!(active, MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL);
}

#[tokio::test]
async fn subscriptions_refresh_expire_revoke_and_recheck_visibility() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential, task_id) = claimed_task_in_general(&store, "visible-task").await;
    store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("other"),
                name: "Other".to_owned(),
            },
            T0,
        )
        .await
        .unwrap();

    let event = EventName::InboxAttentionRequired;
    let filter = EventFilter::parse(event, &json!({"space_id": "general"})).unwrap();
    let id = protocol::subscription_id(
        EventPrincipalKind::Admin,
        PRINCIPAL_ID,
        event,
        &filter,
        CALLBACK_URL,
    );
    let input = |expires_at_ms: i64, key: WebhookSigningKey| NewSubscription {
        id: id.clone(),
        principal_kind: EventPrincipalKind::Admin,
        principal_id: PRINCIPAL_ID.to_owned(),
        event_name: event,
        filter: filter.clone(),
        callback_url: CALLBACK_URL.to_owned(),
        signing_key: key,
        expires_at_ms,
    };
    let created = store
        .put_mcp_event_subscription(input(T0 + 1_000, signing_key(5)), T0)
        .await
        .unwrap();
    assert_eq!(created.secret_version, 1);
    assert_eq!(created.created_at_ms, T0);
    let refreshed = store
        .put_mcp_event_subscription(input(T0 + 2_000, signing_key(5)), T0 + 100)
        .await
        .unwrap();
    assert_eq!(
        refreshed.secret_version, 1,
        "same key keeps the secret version"
    );
    assert_eq!(refreshed.expires_at_ms, T0 + 2_000);
    assert_eq!(refreshed.created_at_ms, T0);
    assert!(store
        .mcp_event_subscription_secret_matches(id.clone(), signing_key(5), T0 + 100)
        .await
        .unwrap());
    assert!(!store
        .mcp_event_subscription_secret_matches(id.clone(), signing_key(6), T0 + 100)
        .await
        .unwrap());

    let rotated = store
        .put_mcp_event_subscription(input(T0 + 3_000, signing_key(6)), T0 + 200)
        .await
        .unwrap();
    assert_eq!(rotated.secret_version, 2);
    assert!(!store
        .mcp_event_subscription_secret_matches(id.clone(), signing_key(5), T0 + 200)
        .await
        .unwrap());
    assert!(store
        .mcp_event_subscription_secret_matches(id.clone(), signing_key(6), T0 + 200)
        .await
        .unwrap());

    let active = store
        .mcp_event_subscriptions_for_event(event, T0 + 200)
        .await
        .unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, id);
    assert!(
        store
            .mcp_event_subscriptions_for_event(event, T0 + 3_000)
            .await
            .unwrap()
            .is_empty(),
        "expired subscriptions are not returned for fan-out"
    );

    assert!(store
        .mcp_event_filter_targets_visible(filter.clone())
        .await
        .unwrap());
    let space_and_task = EventFilter::parse(
        event,
        &json!({"space_id": "general", "task_id": task_id.as_str()}),
    )
    .unwrap();
    assert!(store
        .mcp_event_filter_targets_visible(space_and_task.clone())
        .await
        .unwrap());
    let mismatched = EventFilter::parse(
        event,
        &json!({"space_id": "other", "task_id": task_id.as_str()}),
    )
    .unwrap();
    assert!(!store
        .mcp_event_filter_targets_visible(mismatched)
        .await
        .unwrap());
    assert!(!store
        .mcp_event_filter_targets_visible(
            EventFilter::parse(event, &json!({"space_id": "missing"})).unwrap()
        )
        .await
        .unwrap());
    assert!(!store
        .mcp_event_filter_targets_visible(
            EventFilter::parse(
                EventName::WorkerPendingApproval,
                &json!({"worker_id": "9999999999999999"})
            )
            .unwrap()
        )
        .await
        .unwrap());

    // Revoked Workers remain readable in the Admin roster, so their scope stays visible.
    store
        .revoke_worker(worker_id.clone(), T0 + 300)
        .await
        .unwrap();
    assert!(store
        .mcp_event_filter_targets_visible(
            EventFilter::parse(
                EventName::WorkerPendingApproval,
                &json!({"worker_id": worker_id.as_str()})
            )
            .unwrap()
        )
        .await
        .unwrap());

    let wrong_owner = store
        .revoke_mcp_event_subscription(
            EventPrincipalKind::Admin,
            "someone_else".to_owned(),
            id.clone(),
            T0 + 400,
        )
        .await
        .unwrap();
    assert!(!wrong_owner);
    assert!(store
        .revoke_mcp_event_subscription(
            EventPrincipalKind::Admin,
            PRINCIPAL_ID.to_owned(),
            id.clone(),
            T0 + 400,
        )
        .await
        .unwrap());
    assert!(!store
        .revoke_mcp_event_subscription(
            EventPrincipalKind::Admin,
            PRINCIPAL_ID.to_owned(),
            id.clone(),
            T0 + 401,
        )
        .await
        .unwrap());
    assert!(store
        .mcp_event_subscriptions_for_event(event, T0 + 400)
        .await
        .unwrap()
        .is_empty());

    // Re-subscribing reactivates the deterministic identity after unsubscribe.
    let reactivated = store
        .put_mcp_event_subscription(input(T0 + 10_000, signing_key(8)), T0 + 500)
        .await
        .unwrap();
    assert!(reactivated.revoked_at_ms.is_none());
    assert_eq!(reactivated.secret_version, 3);
}

#[tokio::test]
async fn secrets_are_encrypted_excluded_from_backups_and_reopen_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    let db_path = hub_dir.join("hub.sqlite");
    let store = HubStore::open(&db_path).unwrap();
    let key_path = hub_dir.join("mcp-events.key");
    assert_eq!(
        std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let master_key = std::fs::read(&key_path).unwrap();
    assert_eq!(master_key.len(), 32);

    let raw_secret = vec![0x5a_u8; 32];
    let key = WebhookSigningKey::from_bytes(raw_secret.clone()).unwrap();
    let subscription = subscribe_at(
        &store,
        EventName::ChatOwnerMentioned,
        json!({"space_id": "general"}),
        CALLBACK_URL,
        key.clone(),
        protocol::now_ms() + EVENT_TTL_MS,
        protocol::now_ms(),
    )
    .await;

    {
        let connection = rusqlite::Connection::open(&db_path).unwrap();
        let (nonce, ciphertext, version): (Vec<u8>, Vec<u8>, i64) = connection
            .query_row(
                "SELECT secret_nonce, secret_ciphertext, secret_version \
                 FROM mcp_event_subscriptions WHERE id = ?1",
                [subscription.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(nonce.len(), 12);
        assert_ne!(ciphertext, raw_secret, "the signing key is sealed at rest");
        assert!(ciphertext.len() >= raw_secret.len() + 16);
        assert_eq!(version, 1);
        assert!(
            !String::from_utf8_lossy(&ciphertext)
                .contains("WlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlp"),
            "the encoded signing key must not appear in the sealed row"
        );
    }

    let backup_path = root.path().join("hub-backup.tar.gz");
    let summary = store::backup::create_backup(&hub_dir, &backup_path, T0).unwrap();
    assert!(summary.files >= 1);
    let mut entries: HashMap<String, Vec<u8>> = HashMap::new();
    let decoder = GzDecoder::new(std::fs::File::open(&backup_path).unwrap());
    let mut archive = Archive::new(decoder);
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(path, bytes);
    }
    assert!(entries.contains_key("hub.sqlite"), "{:?}", entries.keys());
    assert!(
        !entries.contains_key("mcp-events.key"),
        "{:?}",
        entries.keys()
    );
    for bytes in entries.values() {
        assert_ne!(bytes, &master_key, "the master key must not enter a backup");
    }
    let manifest: Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
    let excluded: Vec<&str> = manifest["excluded"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert!(excluded.contains(&"mcp-events.key"), "{excluded:?}");

    // Restart recovery: the persisted key reopens the stored subscription exactly.
    drop(store);
    let store = HubStore::open(&db_path).unwrap();
    let loaded = store
        .mcp_event_subscription_with_key(subscription.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(loaded.0.is_active(protocol::now_ms()));
    assert!(loaded.1.unwrap().matches(&key));

    // A replaced master key leaves the row readable but yields no decrypted key.
    drop(store);
    std::fs::write(&key_path, [0x77_u8; 32]).unwrap();
    let store = HubStore::open(&db_path).unwrap();
    let loaded = store
        .mcp_event_subscription_with_key(subscription)
        .await
        .unwrap()
        .unwrap();
    assert!(loaded.1.is_none());
}
