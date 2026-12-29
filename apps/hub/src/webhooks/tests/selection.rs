use std::collections::BTreeMap;

use protocol::EventFilter;
use store::NewWebhook;

use super::*;

fn dynamic(
    id: &str,
    url: &str,
    enabled: bool,
    filter: EventFilter,
    secret: &[u8],
    bearer: &[u8],
) -> NewWebhook {
    NewWebhook {
        id: id.to_owned(),
        url: url.to_owned(),
        events: vec![WebhookEvent::TaskFailed],
        filter,
        enabled,
        secret: Some(secret.to_vec()),
        bearer_token: Some(bearer.to_vec()),
        headers: BTreeMap::from([("X-Test".to_owned(), "value".to_owned())]),
    }
}

#[tokio::test]
async fn dynamic_fan_out_decrypts_only_matched_unshadowed_candidates() {
    let (mut seen, url) = start_mock(&[], Duration::ZERO).await;
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("hub").join("hub.sqlite");
    protocol::ensure_private_dir(db_path.parent().unwrap()).unwrap();
    let store = Arc::new(HubStore::open(&db_path).unwrap());
    let now = protocol::now_ms();

    for input in [
        dynamic(
            "valid",
            &format!("{url}/valid"),
            true,
            EventFilter::default(),
            b"valid-secret",
            b"valid-bearer",
        ),
        dynamic(
            "disabled",
            &format!("{url}/disabled"),
            false,
            EventFilter::default(),
            b"disabled-secret",
            b"disabled-bearer",
        ),
        dynamic(
            "nonmatching",
            &format!("{url}/nonmatching"),
            true,
            EventFilter {
                task_id: Some(TaskId::new("0000000000000001").unwrap()),
                ..EventFilter::default()
            },
            b"nonmatching-secret",
            b"nonmatching-bearer",
        ),
        dynamic(
            "shadowed",
            &format!("{url}/shadowed"),
            true,
            EventFilter::default(),
            b"shadowed-secret",
            b"shadowed-bearer",
        ),
    ] {
        store.create_webhook(input, now).await.unwrap();
    }
    {
        let connection = rusqlite::Connection::open(&db_path).unwrap();
        let updated = connection
            .execute(
                "UPDATE webhooks SET secret_ciphertext = X'00', bearer_ciphertext = X'00', \
                 headers_ciphertext = X'00' \
                 WHERE id IN ('disabled', 'nonmatching', 'shadowed')",
                [],
            )
            .unwrap();
        assert_eq!(updated, 3);
    }
    for id in ["disabled", "nonmatching", "shadowed"] {
        assert!(
            store.webhook_with_secrets(id.to_owned()).await.is_err(),
            "{id} ciphertext must be corrupt"
        );
    }
    assert_eq!(store.list_webhook_candidates().await.unwrap().len(), 4);

    let static_shadow = webhook(
        "shadowed",
        &format!("{url}/static-shadow"),
        &[WebhookEvent::WorkerOffline],
        Some("static-secret"),
        true,
    );
    let running = running_with_store(vec![static_shadow], store, Timing::default()).await;
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), now));

    let delivered = recv(&mut seen).await;
    assert_eq!(delivered.path, "/hook/valid");
    assert_eq!(
        delivered.header("authorization"),
        Some("Bearer valid-bearer")
    );
    assert_eq!(delivered.header("x-test"), Some("value"));
    let body = delivered.json();
    let timestamp: i64 = delivered
        .header("webhook-timestamp")
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        delivered.header("webhook-signature"),
        Some(
            signature_header(
                b"valid-secret",
                body["eventId"].as_str().unwrap(),
                timestamp,
                &delivered.body,
            )
            .as_str()
        )
    );
    assert_quiet(&mut seen).await;
    running.stop().await;
}
