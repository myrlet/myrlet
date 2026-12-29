use super::*;

async fn dispatch_task_failure(url: &str, retry_delays_ms: &'static [u64]) -> Running {
    let target = webhook("ops", url, &[WebhookEvent::TaskFailed], None, true);
    let timing = Timing {
        timeout_ms: 1_000,
        retry_delays_ms,
    };
    let running = running(vec![target], timing).await;
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));
    running
}

#[tokio::test]
async fn retries_only_transient_statuses_and_reuses_event_id_and_body() {
    let (mut seen, url) = start_mock(&[500, 502, 200], Duration::ZERO).await;
    let running = dispatch_task_failure(&url, &[5, 5, 5]).await;

    let mut ids = Vec::new();
    let mut bodies = Vec::new();
    for _ in 0..3 {
        let delivered = recv(&mut seen).await;
        ids.push(delivered.header("webhook-id").unwrap().to_owned());
        bodies.push(delivered.body.clone());
        assert_eq!(delivered.header("webhook-signature"), None);
    }
    assert!(ids.windows(2).all(|pair| pair[0] == pair[1]), "{ids:?}");
    assert!(bodies.windows(2).all(|pair| pair[0] == pair[1]));
    assert_quiet(&mut seen).await;
    running.stop().await;
}

#[tokio::test]
async fn terminal_statuses_and_redirects_are_not_retried() {
    for status in [301, 302, 307, 308, 400, 404, 410, 413, 422] {
        let (mut seen, url) = start_mock(&[status, 200], Duration::ZERO).await;
        let running = dispatch_task_failure(&url, &[5, 5, 5]).await;
        let delivered = recv(&mut seen).await;
        assert_eq!(delivered.path, "/hook");
        assert_quiet(&mut seen).await;
        running.stop().await;
    }
}

#[tokio::test]
async fn retries_stop_after_the_configured_backoff_schedule() {
    let (mut seen, url) = start_mock(&[500; 8], Duration::ZERO).await;
    let running = dispatch_task_failure(&url, &[1, 1, 1]).await;
    for _ in 0..4 {
        let delivered = recv(&mut seen).await;
        assert_eq!(delivered.path, "/hook");
    }
    assert_quiet(&mut seen).await;
    let receipts = wait_receipts(&running, 1).await;
    assert_eq!(receipts[0].attempts, 4);
    assert_eq!(receipts[0].status_code, Some(500));
    assert_eq!(receipts[0].error.as_deref(), Some("non-2xx response"));
    running.stop().await;
}

#[tokio::test]
async fn attempt_timeout_is_bounded_and_recorded() {
    let (mut seen, url) = start_mock(&[200], Duration::from_millis(500)).await;
    let running = running(
        vec![webhook(
            "slow",
            &url,
            &[WebhookEvent::TaskFailed],
            None,
            true,
        )],
        Timing {
            timeout_ms: 50,
            retry_delays_ms: &[],
        },
    )
    .await;
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));
    let _ = recv(&mut seen).await;
    let receipts = wait_receipts(&running, 1).await;
    assert_eq!(receipts[0].attempts, 1);
    assert_eq!(receipts[0].status_code, None);
    assert_eq!(receipts[0].error.as_deref(), Some("timed out"));
    assert!(receipts[0].latency_ms < 400);
    running.stop().await;
}

#[test]
fn private_network_https_operator_urls_are_not_rejected_by_public_ip_pinning() {
    let local = http_transport::build_http_client(None, None).unwrap();
    for url in [
        "https://10.1.2.3/hook",
        "https://172.16.4.4/hook",
        "https://192.168.1.5/hook",
        "https://169.254.169.254/hook",
        "https://[fd00::1]/hook",
        "https://hooks.internal.example/hook",
    ] {
        let (parsed, _) = crate::webhooks::transport::client_for(url, &local)
            .unwrap_or_else(|_| panic!("{url} must not be rejected by public-IP pinning"));
        assert_eq!(parsed.as_str(), url);
    }
    assert!(crate::webhooks::transport::client_for("http://10.1.2.3/hook", &local).is_err());
}

#[tokio::test]
async fn transport_failure_receipts_do_not_leak_secret_or_target() {
    let url = "http://127.0.0.1:1/hook";
    let running = running(
        vec![webhook(
            "closed",
            url,
            &[WebhookEvent::TaskFailed],
            Some("top-secret"),
            true,
        )],
        Timing {
            timeout_ms: 1_000,
            retry_delays_ms: &[1, 1, 1],
        },
    )
    .await;
    running
        .webhooks
        .notify(occurrence(WebhookEvent::TaskFailed, json!({}), 100));
    let receipts = wait_receipts(&running, 1).await;
    assert!(receipts[0].attempts >= 1);
    assert_eq!(receipts[0].status_code, None);
    assert_eq!(receipts[0].error.as_deref(), Some("request failed"));
    let serialized = serde_json::to_string(&receipts).unwrap();
    assert!(!serialized.contains("top-secret"));
    assert!(!serialized.contains(url));
    running.stop().await;
}
