use super::*;

async fn with_subscription(webhooks: Vec<Webhook>, url: &str) -> (Arc<Webhooks>, String) {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let now = protocol::now_ms();
    let (admin, _) = store.issue_admin_credential(now).await.unwrap();
    store
        .put_mcp_event_subscription(
            store::NewSubscription {
                id: "sub_test".to_owned(),
                principal_kind: protocol::EventPrincipalKind::Admin,
                principal_id: admin.credential_id.clone(),
                event_name: EventName::WorkerOffline,
                filter: Default::default(),
                callback_url: url.to_owned(),
                signing_key: WebhookSigningKey::from_bytes(vec![3; 32]).unwrap(),
                expires_at_ms: now + 60_000,
            },
            now,
        )
        .await
        .unwrap();
    let dispatcher = Webhooks::for_test(
        webhooks,
        store,
        McpConfig {
            enabled: true,
            allow_admin_token: true,
            ..Default::default()
        },
        Timing::default(),
        CallbackSender::local_http(),
    );
    (Arc::new(dispatcher), admin.credential_id)
}

#[tokio::test]
async fn queued_delivery_rechecks_subscription_and_principal_after_http_admission() {
    for revoke_principal in [false, true] {
        let (mut seen, url) = start_mock(&[], Duration::ZERO).await;
        let (dispatcher, credential) = with_subscription(Vec::new(), &url).await;
        let slots = dispatcher
            .in_flight
            .try_acquire_many(crate::webhooks::MAX_IN_FLIGHT as u32)
            .unwrap();
        let event = occurrence(EventName::WorkerOffline, json!({}), protocol::now_ms());
        let body = event.encode_webhook_body().unwrap();
        let delivery = dispatcher.deliver_dynamic("sub_test", &event, &body);
        tokio::pin!(delivery);
        assert!(futures::poll!(&mut delivery).is_pending());
        if revoke_principal {
            dispatcher
                .store
                .revoke_admin_credential(credential, None, protocol::now_ms())
                .await
                .unwrap();
        } else {
            let revoked = dispatcher
                .store
                .admin_revoke_mcp_event_subscription("sub_test".to_owned(), protocol::now_ms())
                .await
                .unwrap();
            assert_eq!(revoked, Some(true));
        }
        drop(slots);
        delivery.await;
        assert!(seen.try_recv().is_err());
        assert!(dispatcher.recent_deliveries().deliveries.is_empty());
        assert_eq!(
            dispatcher.in_flight.available_permits(),
            crate::webhooks::MAX_IN_FLIGHT
        );
    }
}

#[tokio::test]
async fn all_targets_share_a_bounded_delivery_budget_before_spawn() {
    let (mut seen, url) = start_mock(&[], Duration::ZERO).await;
    let entry = webhook("static", &url, &[EventName::WorkerOffline], None, true);
    let (dispatcher, _) = with_subscription(vec![entry], &url).await;
    let now = protocol::now_ms();
    dispatcher
        .store
        .create_webhook(
            store::NewWebhook {
                id: "dynamic".to_owned(),
                url,
                events: vec![EventName::WorkerOffline],
                filter: Default::default(),
                enabled: true,
                secret: None,
                bearer_token: None,
                headers: Default::default(),
            },
            now,
        )
        .await
        .unwrap();
    // Leave room for exactly one occurrence across all three target types.
    let _held = dispatcher
        .pending
        .try_acquire_many((crate::webhooks::QUEUE_DEPTH - 3) as u32)
        .unwrap();
    let slots = dispatcher
        .in_flight
        .try_acquire_many(crate::webhooks::MAX_IN_FLIGHT as u32)
        .unwrap();
    let first = Arc::new(occurrence(EventName::WorkerOffline, json!({}), now));
    let mut deliveries = tokio::task::JoinSet::new();
    dispatcher.fan_out(first.clone(), &mut deliveries).await;
    assert_eq!(dispatcher.pending.available_permits(), 0);
    let excess = Arc::new(occurrence(EventName::WorkerOffline, json!({}), now + 1));
    tokio::time::timeout(
        Duration::from_secs(2),
        dispatcher.fan_out(excess, &mut deliveries),
    )
    .await
    .expect("overload drops work without waiting for capacity");
    drop(slots);
    let _returned =
        tokio::time::timeout(Duration::from_secs(2), dispatcher.pending.acquire_many(3))
            .await
            .expect("completed deliveries return their pending slots")
            .unwrap();
    for _ in 0..3 {
        let delivered = recv(&mut seen).await;
        assert_eq!(
            delivered.header("webhook-id"),
            Some(first.event_id.as_str())
        );
    }
    assert_quiet(&mut seen).await;
    assert_eq!(dispatcher.recent_deliveries().deliveries.len(), 3);
}

#[tokio::test]
async fn retry_backoff_holds_delivery_budget_but_releases_http_slot() {
    let (mut seen, url) = start_mock(&[500], Duration::ZERO).await;
    let running = running(
        vec![webhook(
            "ops",
            &url,
            &[EventName::WorkerOffline],
            None,
            true,
        )],
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[60_000],
        },
    )
    .await;
    let dispatcher = &running.webhooks;
    dispatcher.notify(occurrence(EventName::WorkerOffline, json!({}), 100));
    recv(&mut seen).await;
    let idle = tokio::time::timeout(
        Duration::from_secs(2),
        dispatcher
            .in_flight
            .acquire_many(crate::webhooks::MAX_IN_FLIGHT as u32),
    )
    .await
    .expect("HTTP slots are available during retry backoff")
    .unwrap();
    assert_eq!(
        dispatcher.pending.available_permits(),
        crate::webhooks::QUEUE_DEPTH - 1
    );
    drop(idle);
    let pending = dispatcher.pending.clone();
    running.stop().await;
    assert_eq!(pending.available_permits(), crate::webhooks::QUEUE_DEPTH);
}

#[tokio::test]
async fn a_dispatcher_started_during_shutdown_does_not_wait_for_another_signal() {
    let dispatcher = Arc::new(Webhooks::new(
        vec![],
        Arc::new(HubStore::open_in_memory().unwrap()),
        McpConfig::default(),
    ));
    let (_tx, signal) = watch::channel(true);
    assert!(futures::poll!(Box::pin(dispatcher.run(signal))).is_ready());
}

#[tokio::test]
async fn backoff_releases_permits_so_a_healthy_receiver_is_not_starved() {
    let (mut slow_seen, slow_base) = start_mock(&[500; 8], Duration::ZERO).await;
    let (mut healthy_seen, healthy_base) = start_mock(&[], Duration::ZERO).await;
    let mut webhooks = Vec::new();
    for index in 0..8 {
        webhooks.push(webhook(
            &format!("slow-{index}"),
            &format!("{slow_base}/slow-{index}"),
            &[WebhookEvent::TaskFailed],
            None,
            true,
        ));
    }
    webhooks.push(webhook(
        "healthy",
        &format!("{healthy_base}/healthy"),
        &[WebhookEvent::TaskFailed],
        None,
        true,
    ));
    let running = running(
        webhooks,
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[500, 500, 500],
        },
    )
    .await;
    let started = Instant::now();
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));
    let healthy = recv(&mut healthy_seen).await;
    assert_eq!(healthy.path, "/hook/healthy");
    assert!(
        started.elapsed() < Duration::from_millis(400),
        "healthy receiver must not wait through slow receivers' backoff: {:?}",
        started.elapsed()
    );
    // The slow receivers made their first attempts, then sleep outside the HTTP budget.
    for _ in 0..8 {
        let _ = recv(&mut slow_seen).await;
    }
    running.stop().await;
}
