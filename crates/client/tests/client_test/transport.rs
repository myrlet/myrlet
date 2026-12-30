use super::*;
use std::time::Duration;

#[tokio::test]
async fn health_and_snapshot_match_the_contract() {
    let app = Router::new()
        .route(
            "/v1/health",
            get(|| async { Json(json!({ "status": "ok" })) }),
        )
        .route("/v1/snapshot", get(|| async { Json(snapshot()) }));
    let client = admin_client(app).await;

    let health = client.health().await.unwrap();
    assert_eq!(health.status, "ok");

    let snapshot = client.snapshot().await.unwrap();
    assert_eq!(snapshot.total_tasks, 0);
}

#[tokio::test]
async fn health_probe_reports_latency_and_the_hub_date_header() {
    let app = Router::new().route(
        "/v1/health",
        get(|| async {
            (
                [(axum::http::header::DATE, "Sat, 19 Dec 2026 14:28:17 GMT")],
                Json(json!({ "status": "ok" })),
            )
        }),
    );
    let client = Client::new(spawn(app).await, "").unwrap();
    let probe = client.health_probe().await.unwrap();
    assert_eq!(probe.status, "ok");
    assert_eq!(probe.server_time_ms, Some(1_797_690_497_000));
    assert!(probe.latency_ms < 10_000, "{}", probe.latency_ms);
}

#[tokio::test]
async fn hub_errors_map_to_typed_client_errors() {
    let app = Router::new()
        .route(
            "/v1/snapshot",
            get(|| async {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "Unauthorized", "message": "invalid token" })),
                )
            }),
        )
        .route(
            "/v1/tasks/:id",
            get(|| async {
                (
                    StatusCode::GONE,
                    Json(json!({ "error": "Gone", "message": "resource gone" })),
                )
            }),
        );
    let client = Client::new(spawn(app).await, "stale-token").unwrap();

    let error = client.snapshot().await.unwrap_err();
    // The Hub's structured 401 body survives so the caller keeps its message.
    let ClientError::Unauthorized(Some(detail)) = &error else {
        panic!("expected a structured unauthorized error: {error:?}");
    };
    assert_eq!(detail.code, "Unauthorized");
    assert_eq!(detail.message, "invalid token");
    assert!(!error.is_retryable());

    let error = client
        .get_task(&TaskId::new("ABCDEFGHJKMNPQRS").unwrap())
        .await
        .unwrap_err();
    assert!(matches!(error, ClientError::Http { status: 410, .. }));
}

#[tokio::test]
async fn http_error_details_are_parsed() {
    let app = Router::new().route(
        "/v1/stats",
        get(|| async {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "InvalidInput",
                    "message": "limit must be between 1 and 2000, got 0",
                    "hint": "use 1..=2000",
                    "field": "limit",
                    "param": "limit",
                })),
            )
        }),
    );
    let client = admin_client(app).await;

    let error = client.stats().await.unwrap_err();
    let detail = error.http_detail().expect("expected an HTTP detail");
    assert_eq!(detail.hint.as_deref(), Some("use 1..=2000"));
    assert_eq!(detail.field.as_deref(), Some("limit"));
    assert_eq!(detail.param.as_deref(), Some("limit"));
    assert!(
        error
            .to_string()
            .contains("limit must be between 1 and 2000"),
        "{error}"
    );
}

#[test]
fn debug_output_redacts_the_bearer() {
    let client = Client::new("http://127.0.0.1:1", "super-secret-token").unwrap();
    let rendered = format!("{client:?}");
    assert!(!rendered.contains("super-secret-token"), "{rendered}");
    assert!(rendered.contains("redacted"), "{rendered}");
}

#[tokio::test]
async fn authenticated_reads_refuse_redirects_and_bound_unstructured_errors() {
    let app = Router::new()
        .route(
            "/v1/snapshot",
            get(|| async { axum::response::Redirect::temporary("/target") }),
        )
        .route("/target", get(|| async { Json(snapshot()) }))
        .route(
            "/v1/stats",
            get(|| async {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!("private-marker{}", "x".repeat(64 * 1024)),
                )
            }),
        );
    let client = admin_client(app).await;
    assert!(matches!(
        client.snapshot().await,
        Err(ClientError::Http { status: 307, .. })
    ));
    let error = client.stats().await.unwrap_err();
    assert!(error.is_retryable());
    assert!(error.to_string().len() < 200);
    assert!(!format!("{error:?} {error}").contains("private-marker"));
}

#[tokio::test]
async fn public_probe_rejects_paths_that_could_replace_the_configured_origin() {
    let client = Client::new("http://127.0.0.1:1", "bearer-marker").unwrap();
    for path in ["@evil.invalid/probe", "relative-probe"] {
        let error = client
            .public_probe(path, Duration::from_millis(50))
            .await
            .unwrap_err();
        assert!(
            matches!(error, ClientError::InvalidArgument(_)),
            "{path}: {error:?}"
        );
        assert!(!format!("{error:?} {error}").contains(path));
        assert!(!format!("{error:?} {error}").contains("bearer-marker"));
    }
}

#[tokio::test]
async fn public_probe_total_timeout_is_unauthenticated_and_redacts_request_details() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (request_tx, request_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        loop {
            let mut buffer = [0_u8; 512];
            let read = stream.read(&mut buffer).await.unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        let _ = request_tx.send(String::from_utf8_lossy(&request).into_owned());
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 64\r\nConnection: close\r\n\r\npartial")
            .await
            .unwrap();
        stream.flush().await.unwrap();
        std::future::pending::<()>().await;
    });
    let client = Client::new(format!("http://{address}"), "private-bearer").unwrap();
    let error = tokio::time::timeout(
        Duration::from_secs(2),
        client.public_probe(
            "/private-path?token=private-query",
            Duration::from_millis(200),
        ),
    )
    .await
    .expect("the probe timeout must bound the response body")
    .unwrap_err();
    let request = request_rx.await.unwrap();
    server.abort();

    assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
    assert!(
        !request.to_ascii_lowercase().contains("authorization"),
        "{request}"
    );
    assert!(!request.contains("private-bearer"), "{request}");
    let rendered = format!("{error:?} {error}");
    for secret in [
        "private-bearer",
        "private-query",
        "private-path",
        &address.to_string(),
    ] {
        assert!(!rendered.contains(secret), "{rendered}");
    }
}

#[tokio::test]
async fn public_probe_bounds_success_bodies_and_discards_error_bodies() {
    let app = Router::new()
        .route(
            "/oversized",
            get(|| async { format!("private-marker{}", "x".repeat(64 * 1024)) }),
        )
        .route(
            "/unavailable",
            get(|| async { (StatusCode::SERVICE_UNAVAILABLE, "private-error-marker") }),
        );
    let client = Client::new(spawn(app).await, "private-bearer").unwrap();

    let error = client
        .public_probe("/oversized", Duration::from_secs(1))
        .await
        .unwrap_err();
    assert!(matches!(error, ClientError::Decode(_)), "{error:?}");
    assert!(!error.is_retryable());
    assert!(!format!("{error:?} {error}").contains("private-marker"));

    let probe = client
        .public_probe("/unavailable", Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(probe.status, 503);
    assert!(probe.body.is_empty());
}

#[tokio::test]
async fn transport_ignores_environment_proxies_for_hub_credentials() {
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind proxy listener");
    let proxy_addr = proxy.local_addr().expect("proxy address");
    let proxy_hits = Arc::new(AtomicUsize::new(0));
    let proxy_hits_task = Arc::clone(&proxy_hits);
    let proxy_task = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut stream, _peer)) = proxy.accept().await {
            proxy_hits_task.fetch_add(1, Ordering::SeqCst);
            let mut buffer = [0_u8; 512];
            let _ = stream.read(&mut buffer).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        }
    });
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind temporary port");
    let closed_addr = closed.local_addr().expect("closed address");
    drop(closed);

    let proxy_value = format!("http://{proxy_addr}");
    let keys = ["HTTP_PROXY", "ALL_PROXY", "http_proxy", "all_proxy"];
    let bypass = ["NO_PROXY", "no_proxy"];
    let saved: Vec<_> = keys
        .iter()
        .chain(bypass.iter())
        .map(|key| (*key, std::env::var_os(key)))
        .collect();
    for key in keys {
        std::env::set_var(key, &proxy_value);
    }
    for key in bypass {
        std::env::remove_var(key);
    }
    let client = Client::new(format!("http://{closed_addr}"), "secret-token")
        .expect("closed loopback port is a valid origin");
    let error = client
        .snapshot()
        .await
        .expect_err("the closed direct target must fail");
    for (key, value) in saved {
        match value {
            Some(value) => std::env::set_var(key, value),
            None => std::env::remove_var(key),
        }
    }
    proxy_task.abort();

    assert!(
        matches!(error, ClientError::Transport(_)),
        "the client must connect directly, not via the proxy: {error:?}"
    );
    assert_eq!(
        proxy_hits.load(Ordering::SeqCst),
        0,
        "the environment proxy must never receive the credential"
    );
}

#[tokio::test]
async fn authenticated_redirects_never_forward_the_bearer_to_another_origin() {
    let stolen = Arc::new(AtomicUsize::new(0));
    let stolen_count = Arc::clone(&stolen);
    let target = Router::new().route(
        "/steal",
        get(move |headers: HeaderMap| {
            let stolen_count = Arc::clone(&stolen_count);
            async move {
                if headers.contains_key("authorization") {
                    stolen_count.fetch_add(1, Ordering::SeqCst);
                }
                Json(snapshot())
            }
        }),
    );
    let target_url = spawn(target).await;

    let seen_authorization = Arc::new(Mutex::new(None::<String>));
    let recorded = Arc::clone(&seen_authorization);
    let location = format!("{target_url}/steal");
    let origin = Router::new().route(
        "/v1/stats",
        get(move |headers: HeaderMap| {
            let recorded = Arc::clone(&recorded);
            let location = location.clone();
            async move {
                *recorded.lock().unwrap() = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned);
                axum::response::Redirect::temporary(&location)
            }
        }),
    );
    let client = Client::new(spawn(origin).await, "private-bearer").unwrap();
    let error = client
        .stats()
        .await
        .expect_err("an authenticated redirect must be refused");

    assert!(
        matches!(error, ClientError::Http { status: 307, .. }),
        "{error:?}"
    );
    assert_eq!(
        seen_authorization.lock().unwrap().as_deref(),
        Some("Bearer private-bearer")
    );
    assert_eq!(
        stolen.load(Ordering::SeqCst),
        0,
        "the redirect target must never receive the bearer credential"
    );
    let rendered = format!("{error:?} {error}");
    assert!(!rendered.contains("private-bearer"), "{rendered}");
    assert!(!rendered.contains("http://"), "{rendered}");
    assert!(!rendered.contains(&target_url), "{rendered}");
}

#[tokio::test]
async fn authenticated_transport_errors_omit_the_bearer_and_target_url() {
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = closed.local_addr().unwrap();
    drop(closed);
    let client = Client::new(format!("http://{address}"), "private-bearer").unwrap();
    let error = client
        .snapshot()
        .await
        .expect_err("the closed port must fail the authenticated request");
    assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
    assert!(error.is_retryable());
    let rendered = format!("{error:?} {error}");
    assert!(!rendered.contains("private-bearer"), "{rendered}");
    assert!(!rendered.contains(&address.to_string()), "{rendered}");
    assert!(!rendered.contains("http://"), "{rendered}");
}
