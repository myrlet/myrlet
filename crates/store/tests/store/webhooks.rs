//! Dynamic outbound webhook persistence, encrypted secret storage, and Admin subscription
//! revocation.

use std::os::unix::fs::PermissionsExt;

use protocol::{EventFilter, EventName, EventPrincipalKind, WebhookSigningKey};
use serde_json::json;
use store::{
    HubStore, NewSubscription, NewWebhook, SecretUpdate, StoreError, WebhookFilterUpdate,
    WebhookUpdate,
};

fn filter(space: &str) -> EventFilter {
    EventFilter::parse(EventName::TaskFailed, &json!({"space_id": space})).unwrap()
}

fn input(id: &str, url: &str) -> NewWebhook {
    NewWebhook {
        id: id.to_owned(),
        url: url.to_owned(),
        events: vec![EventName::TaskFailed, EventName::TaskFinished],
        filter: filter("general"),
        enabled: true,
        secret: Some(b"top-secret".to_vec()),
        bearer_token: Some(b"cursor-token".to_vec()),
        headers: Default::default(),
    }
}

#[tokio::test]
async fn dynamic_webhooks_crud_rotates_and_clears_secrets() {
    let store = HubStore::open_in_memory().unwrap();
    let created = store
        .create_webhook(input("ops", "https://hooks.example.test/ops"), 10)
        .await
        .unwrap();
    assert_eq!(created.id, "ops");
    assert!(created.enabled);
    assert!(created.has_secret);
    assert!(created.has_bearer_token);
    assert_eq!(created.created_at_ms, 10);
    assert_eq!(created.updated_at_ms, 10);
    assert_eq!(
        store
            .create_webhook(input("ops", "https://hooks.example.test/other"), 11)
            .await
            .unwrap_err()
            .to_string(),
        "a webhook with this id already exists"
    );
    assert!(matches!(
        store
            .create_webhook(input("ops", "https://hooks.example.test/other"), 11)
            .await,
        Err(StoreError::WebhookExists)
    ));

    let listed = store.list_webhooks().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].events.len(), 2);
    assert_eq!(
        listed[0].filter.space_id.as_ref().unwrap().as_str(),
        "general"
    );

    let updated = store
        .update_webhook(
            "ops".to_owned(),
            WebhookUpdate {
                url: Some("https://hooks.example.test/v2".to_owned()),
                events: Some(vec![EventName::WorkerOffline]),
                filter: WebhookFilterUpdate {
                    space_id: Some(Some("other".to_owned())),
                    ..WebhookFilterUpdate::default()
                },
                enabled: Some(false),
                secret: SecretUpdate::Set(b"rotated-secret".to_vec()),
                bearer_token: SecretUpdate::Clear,
                headers: store::HeadersUpdate::Keep,
            },
            20,
        )
        .await
        .unwrap();
    assert_eq!(updated.url, "https://hooks.example.test/v2");
    assert_eq!(updated.events, vec![EventName::WorkerOffline]);
    assert_eq!(updated.filter.space_id.as_ref().unwrap().as_str(), "other");
    assert!(!updated.enabled);
    assert!(updated.has_secret);
    assert!(!updated.has_bearer_token);
    assert_eq!(updated.created_at_ms, 10);
    assert_eq!(updated.updated_at_ms, 20);
    let loaded = store
        .webhook_with_secrets("ops".to_owned())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(loaded.secret.as_deref(), Some(b"rotated-secret".as_slice()));
    assert_eq!(loaded.bearer_token, None);

    let cleared = store
        .update_webhook(
            "ops".to_owned(),
            WebhookUpdate {
                secret: SecretUpdate::Clear,
                ..WebhookUpdate::default()
            },
            30,
        )
        .await
        .unwrap();
    assert!(!cleared.has_secret);
    let loaded = store
        .webhook_with_secrets("ops".to_owned())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(loaded.secret, None);

    assert!(matches!(
        store
            .update_webhook(
                "missing".to_owned(),
                WebhookUpdate {
                    enabled: Some(true),
                    ..WebhookUpdate::default()
                },
                40,
            )
            .await,
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        store
            .update_webhook("ops".to_owned(), WebhookUpdate::default(), 40)
            .await,
        Err(StoreError::InvalidInput(_))
    ));

    store.delete_webhook("ops".to_owned()).await.unwrap();
    assert!(store.get_webhook("ops".to_owned()).await.unwrap().is_none());
    assert!(matches!(
        store.delete_webhook("ops".to_owned()).await,
        Err(StoreError::NotFound)
    ));
}

#[tokio::test]
async fn dynamic_webhooks_are_capped_at_the_fixed_row_limit() {
    let store = HubStore::open_in_memory().unwrap();
    for index in 0..protocol::MAX_WEBHOOKS {
        store
            .create_webhook(
                input(
                    &format!("hook-{index:02}"),
                    "https://hooks.example.test/hook",
                ),
                10,
            )
            .await
            .unwrap();
    }
    assert!(matches!(
        store
            .create_webhook(input("hook-64", "https://hooks.example.test/hook"), 11)
            .await,
        Err(StoreError::WebhookLimitExceeded)
    ));
    assert!(matches!(
        store
            .create_webhook(input("hook-00", "https://hooks.example.test/hook"), 12)
            .await,
        Err(StoreError::WebhookExists)
    ));
    assert_eq!(
        store.list_webhooks().await.unwrap().len(),
        protocol::MAX_WEBHOOKS
    );

    let updated = store
        .update_webhook(
            "hook-00".to_owned(),
            WebhookUpdate {
                enabled: Some(false),
                ..WebhookUpdate::default()
            },
            13,
        )
        .await
        .unwrap();
    assert!(!updated.enabled);

    store.delete_webhook("hook-00".to_owned()).await.unwrap();
    store
        .create_webhook(input("hook-64", "https://hooks.example.test/hook"), 14)
        .await
        .unwrap();
    assert_eq!(
        store.list_webhooks().await.unwrap().len(),
        protocol::MAX_WEBHOOKS
    );
}

#[tokio::test]
async fn webhook_secrets_are_sealed_at_rest_and_reopen_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    let db_path = hub_dir.join("hub.sqlite");
    let store = HubStore::open(&db_path).unwrap();
    let key_path = hub_dir.join("mcp-events.key");
    assert_eq!(
        std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let secret = b"plaintext-signing-secret".to_vec();
    let bearer = b"plaintext-bearer-token".to_vec();
    store
        .create_webhook(
            NewWebhook {
                id: "sealed".to_owned(),
                url: "https://hooks.example.test/sealed".to_owned(),
                events: vec![EventName::TaskFailed],
                filter: EventFilter::default(),
                enabled: true,
                secret: Some(secret.clone()),
                bearer_token: Some(bearer.clone()),
                headers: Default::default(),
            },
            100,
        )
        .await
        .unwrap();
    {
        let connection = rusqlite::Connection::open(&db_path).unwrap();
        let (sn, sc, bn, bc): (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) = connection
            .query_row(
                "SELECT secret_nonce, secret_ciphertext, bearer_nonce, bearer_ciphertext \
                 FROM webhooks WHERE id = 'sealed'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(sn.len(), 12);
        assert_eq!(bn.len(), 12);
        assert_ne!(sc, secret);
        assert_ne!(bc, bearer);
        assert!(!String::from_utf8_lossy(&sc).contains("plaintext"));
        assert!(!String::from_utf8_lossy(&bc).contains("plaintext"));
    }
    drop(store);
    let store = HubStore::open(&db_path).unwrap();
    let loaded = store
        .webhook_with_secrets("sealed".to_owned())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(loaded.secret.as_deref(), Some(secret.as_slice()));
    assert_eq!(loaded.bearer_token.as_deref(), Some(bearer.as_slice()));
    assert!(!format!("{loaded:?}").contains("plaintext"));
}

#[tokio::test]
async fn admin_lists_and_revokes_dynamic_mcp_event_subscriptions() {
    let store = HubStore::open_in_memory().unwrap();
    let id = "sub_0123456789abcdef0123456789abcdef".to_owned();
    let filter = filter("general");
    store
        .put_mcp_event_subscription(
            NewSubscription {
                id: id.clone(),
                principal_kind: EventPrincipalKind::Admin,
                principal_id: "adm_1".to_owned(),
                event_name: EventName::TaskFailed,
                filter: filter.clone(),
                callback_url: "https://hooks.example.test/mcp".to_owned(),
                signing_key: WebhookSigningKey::from_bytes(vec![7_u8; 32]).unwrap(),
                expires_at_ms: 10_000,
            },
            100,
        )
        .await
        .unwrap();
    let listed = store.list_mcp_event_subscriptions().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    assert_eq!(listed[0].principal_kind, EventPrincipalKind::Admin);
    assert_eq!(listed[0].principal_id, "adm_1");
    assert_eq!(listed[0].event_name, EventName::TaskFailed);
    assert_eq!(listed[0].filter, filter);
    assert_eq!(listed[0].callback_url, "https://hooks.example.test/mcp");
    assert_eq!(listed[0].expires_at_ms, 10_000);
    assert_eq!(listed[0].revoked_at_ms, None);

    assert_eq!(
        store
            .admin_revoke_mcp_event_subscription(id.clone(), 200)
            .await
            .unwrap(),
        Some(true)
    );
    assert_eq!(
        store
            .admin_revoke_mcp_event_subscription(id.clone(), 300)
            .await
            .unwrap(),
        Some(false)
    );
    let listed = store.list_mcp_event_subscriptions().await.unwrap();
    assert_eq!(listed[0].revoked_at_ms, Some(200));
    assert_eq!(
        store
            .admin_revoke_mcp_event_subscription(
                "sub_ffffffffffffffffffffffffffffffff".to_owned(),
                400,
            )
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn webhook_partial_filter_updates_merge_and_validate_atomically() {
    let store = HubStore::open_in_memory().unwrap();
    store
        .create_webhook(input("ops", "https://hooks.example.test/ops"), 10)
        .await
        .unwrap();

    let updated = store
        .update_webhook(
            "ops".to_owned(),
            WebhookUpdate {
                filter: WebhookFilterUpdate {
                    task_id: Some(Some("0000000000000001".to_owned())),
                    ..WebhookFilterUpdate::default()
                },
                ..WebhookUpdate::default()
            },
            20,
        )
        .await
        .unwrap();
    assert_eq!(
        updated.filter.space_id.as_ref().unwrap().as_str(),
        "general"
    );
    assert_eq!(
        updated.filter.task_id.as_ref().unwrap().as_str(),
        "0000000000000001"
    );

    let updated = store
        .update_webhook(
            "ops".to_owned(),
            WebhookUpdate {
                filter: WebhookFilterUpdate {
                    space_id: Some(None),
                    worker_id: Some(Some("0000000000000002".to_owned())),
                    ..WebhookFilterUpdate::default()
                },
                ..WebhookUpdate::default()
            },
            30,
        )
        .await
        .unwrap();
    assert!(updated.filter.space_id.is_none());
    assert_eq!(
        updated.filter.task_id.as_ref().unwrap().as_str(),
        "0000000000000001"
    );
    assert_eq!(
        updated.filter.worker_id.as_ref().unwrap().as_str(),
        "0000000000000002"
    );

    let error = store
        .update_webhook(
            "ops".to_owned(),
            WebhookUpdate {
                filter: WebhookFilterUpdate {
                    task_id: Some(Some("not-a-task".to_owned())),
                    ..WebhookFilterUpdate::default()
                },
                ..WebhookUpdate::default()
            },
            40,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)));

    let unchanged = store.get_webhook("ops".to_owned()).await.unwrap().unwrap();
    assert!(unchanged.filter.space_id.is_none());
    assert_eq!(
        unchanged.filter.task_id.as_ref().unwrap().as_str(),
        "0000000000000001"
    );
    assert_eq!(
        unchanged.filter.worker_id.as_ref().unwrap().as_str(),
        "0000000000000002"
    );
}

#[tokio::test]
async fn unreadable_webhook_secret_fails_strict_read_but_list_tolerates() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    let db_path = hub_dir.join("hub.sqlite");
    let store = HubStore::open(&db_path).unwrap();
    store
        .create_webhook(
            NewWebhook {
                id: "sealed".to_owned(),
                url: "https://hooks.example.test/sealed".to_owned(),
                events: vec![EventName::TaskFailed],
                filter: EventFilter::default(),
                enabled: true,
                secret: Some(b"plaintext-secret".to_vec()),
                bearer_token: None,
                headers: Default::default(),
            },
            100,
        )
        .await
        .unwrap();
    drop(store);

    let key_path = hub_dir.join("mcp-events.key");
    std::fs::write(&key_path, [7_u8; 32]).unwrap();
    std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let store = HubStore::open(&db_path).unwrap();

    let strict = store
        .webhook_with_secrets("sealed".to_owned())
        .await
        .unwrap_err();
    assert!(matches!(strict, StoreError::Internal(_)), "{strict:?}");
    let candidates = store.list_webhook_candidates().await.unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].id, "sealed");
    let listed = store
        .list_webhooks_with_secrets(vec!["sealed".to_owned()])
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].secret, None);
}

#[tokio::test]
async fn custom_headers_are_sealed_and_support_replace_patch_and_clear() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    let db_path = hub_dir.join("hub.sqlite");
    let store = HubStore::open(&db_path).unwrap();
    let headers = std::collections::BTreeMap::from([
        ("X-API-Key".to_owned(), "plaintext-header-value".to_owned()),
        ("X-Tenant".to_owned(), "tenant-a".to_owned()),
    ]);
    let created = store
        .create_webhook(
            NewWebhook {
                id: "headed".to_owned(),
                url: "https://hooks.example.test/headed".to_owned(),
                events: vec![EventName::TaskFailed],
                filter: EventFilter::default(),
                enabled: true,
                secret: None,
                bearer_token: None,
                headers,
            },
            100,
        )
        .await
        .unwrap();
    assert!(created.has_headers);
    assert_eq!(created.header_names, vec!["X-API-Key", "X-Tenant"]);
    {
        let connection = rusqlite::Connection::open(&db_path).unwrap();
        let (nonce, ciphertext): (Vec<u8>, Vec<u8>) = connection
            .query_row(
                "SELECT headers_nonce, headers_ciphertext FROM webhooks WHERE id = 'headed'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(nonce.len(), 12);
        assert!(!String::from_utf8_lossy(&ciphertext).contains("plaintext-header-value"));
    }
    let loaded = store
        .webhook_with_secrets("headed".to_owned())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded.headers.get("X-API-Key").map(Vec::as_slice),
        Some(b"plaintext-header-value".as_slice())
    );
    assert!(!format!("{loaded:?}").contains("plaintext-header-value"));

    let patched = store
        .update_webhook(
            "headed".to_owned(),
            WebhookUpdate {
                headers: store::HeadersUpdate::Patch {
                    set: std::collections::BTreeMap::from([(
                        "X-Region".to_owned(),
                        "eu".to_owned(),
                    )]),
                    clear: vec!["X-API-Key".to_owned()],
                },
                ..WebhookUpdate::default()
            },
            200,
        )
        .await
        .unwrap();
    assert_eq!(patched.header_names, vec!["X-Region", "X-Tenant"]);
    let loaded = store
        .webhook_with_secrets("headed".to_owned())
        .await
        .unwrap()
        .unwrap();
    assert!(!loaded.headers.contains_key("X-API-Key"));
    assert_eq!(
        loaded.headers.get("X-Region").map(Vec::as_slice),
        Some(b"eu".as_slice())
    );
    assert_eq!(
        loaded.headers.get("X-Tenant").map(Vec::as_slice),
        Some(b"tenant-a".as_slice())
    );

    let replaced = store
        .update_webhook(
            "headed".to_owned(),
            WebhookUpdate {
                headers: store::HeadersUpdate::Replace(std::collections::BTreeMap::from([(
                    "X-Only".to_owned(),
                    "one".to_owned(),
                )])),
                ..WebhookUpdate::default()
            },
            300,
        )
        .await
        .unwrap();
    assert_eq!(replaced.header_names, vec!["X-Only"]);

    let cleared = store
        .update_webhook(
            "headed".to_owned(),
            WebhookUpdate {
                headers: store::HeadersUpdate::Clear,
                ..WebhookUpdate::default()
            },
            400,
        )
        .await
        .unwrap();
    assert!(cleared.header_names.is_empty());
    assert!(!cleared.has_headers);
    drop(store);
    let store = HubStore::open(&db_path).unwrap();
    let loaded = store
        .webhook_with_secrets("headed".to_owned())
        .await
        .unwrap()
        .unwrap();
    assert!(loaded.headers.is_empty());
}

#[tokio::test]
async fn invalid_header_updates_are_atomic_and_sanitized_reads_omit_material() {
    let store = HubStore::open_in_memory().unwrap();
    let headers = std::collections::BTreeMap::from([(
        "X-Existing".to_owned(),
        "header-read-secret".to_owned(),
    )]);
    store
        .create_webhook(
            NewWebhook {
                id: "headed".to_owned(),
                url: "https://hooks.example.test/headed".to_owned(),
                events: vec![EventName::TaskFailed],
                filter: EventFilter::default(),
                enabled: true,
                secret: Some(b"signing-read-secret".to_vec()),
                bearer_token: Some(b"bearer-read-secret".to_vec()),
                headers,
            },
            100,
        )
        .await
        .unwrap();

    for headers in [
        store::HeadersUpdate::Replace(std::collections::BTreeMap::from([(
            "Host".to_owned(),
            "header-update-secret".to_owned(),
        )])),
        store::HeadersUpdate::Replace(std::collections::BTreeMap::from([
            ("X-A".to_owned(), "a".to_owned()),
            ("X-B".to_owned(), "b".to_owned()),
            ("X-C".to_owned(), "c".to_owned()),
        ])),
        store::HeadersUpdate::Patch {
            set: std::collections::BTreeMap::from([
                ("X-One".to_owned(), "one".to_owned()),
                ("X-Two".to_owned(), "two".to_owned()),
            ]),
            clear: Vec::new(),
        },
        store::HeadersUpdate::Patch {
            set: std::collections::BTreeMap::from([(
                "X-Bad".to_owned(),
                "header-error-secret\n".to_owned(),
            )]),
            clear: Vec::new(),
        },
        store::HeadersUpdate::Patch {
            set: Default::default(),
            clear: vec!["Host".to_owned()],
        },
    ] {
        let error = store
            .update_webhook(
                "headed".to_owned(),
                WebhookUpdate {
                    headers,
                    ..WebhookUpdate::default()
                },
                200,
            )
            .await
            .unwrap_err();
        assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");
        for leaked in [
            "header-update-secret",
            "header-error-secret",
            "signing-read-secret",
            "bearer-read-secret",
            "header-read-secret",
        ] {
            assert!(!error.to_string().contains(leaked), "{error}");
        }
    }

    let metadata = store
        .get_webhook("headed".to_owned())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(metadata.header_names, vec!["X-Existing"]);
    assert!(metadata.has_headers);
    let listed = store.list_webhooks().await.unwrap();
    let opened = store
        .webhook_with_secrets("headed".to_owned())
        .await
        .unwrap()
        .unwrap();
    for rendered in [
        format!("{metadata:?}"),
        format!("{listed:?}"),
        format!("{opened:?}"),
    ] {
        for leaked in [
            "signing-read-secret",
            "bearer-read-secret",
            "header-read-secret",
        ] {
            assert!(!rendered.contains(leaked), "{leaked}: {rendered}");
        }
    }
}
