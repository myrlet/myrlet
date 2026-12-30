use super::*;

#[tokio::test]
async fn oauth_jwt_validation_against_mock_jwks() {
    let idp = mock_idp().await;
    let hub = start_mcp(oauth_config(
        &idp.base,
        None,
        vec!["alice"],
        vec!["bob@example.test"],
    ))
    .await;
    let good = token(&idp, "alice", None);

    let initialize = send(
        &hub,
        "POST",
        "/mcp",
        Some(&good),
        Some(rpc(
            1,
            "initialize",
            Some(json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}})),
        )),
    )
    .await;
    initialize.assert_status(200);
    assert_eq!(initialize.body["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(
        initialize.body["result"]["serverInfo"]["name"],
        "myrlet-hub"
    );
    let instructions = initialize.body["result"]["instructions"]
        .as_str()
        .expect("initialize instructions string");
    assert!((4..=6).contains(&instructions.lines().count()));
    for pointer in [
        "prompt:hub",
        "list spaces",
        "list roles",
        "prompt:space:<id>",
        "doc:space:<id>:memory",
        "doc:space:<id>:board",
        "parentTaskId",
        "dependsOn",
        "tags",
    ] {
        assert!(
            instructions.contains(pointer),
            "missing {pointer}: {instructions}"
        );
    }
    assert!(instructions.contains("notifications/message"));
    assert!(instructions.contains("webhooks"));
    assert!(instructions.contains("watch"));
    assert!(instructions.contains("best-effort"));
    assert!(instructions.contains("myrlet_owner_brief"));
    assert!(instructions.contains("myrlet_show_task"));
    assert!(instructions.contains("myrlet_list_tasks"));

    let notification = send(
        &hub,
        "POST",
        "/mcp",
        Some(&good),
        Some(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})),
    )
    .await;
    assert_eq!(notification.status, 202);
    assert_eq!(notification.body, Value::Null);

    let ping = send(
        &hub,
        "POST",
        "/mcp",
        Some(&good),
        Some(rpc(2, "ping", None)),
    )
    .await;
    assert_eq!(ping.status, 200);
    assert_eq!(ping.body["result"], json!({}));

    // Allowlisted by email (case-insensitive) only when the email claim is verified.
    let by_email = token(&idp, "someone", Some("BOB@example.test"));
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&by_email),
            Some(rpc(3, "ping", None))
        )
        .await
        .status,
        200
    );
    let unverified_email = sign(
        &idp,
        json!({"alg": "ES256", "kid": "test-key", "typ": "JWT"}),
        json!({
            "iss": idp.base,
            "exp": now_secs() + 300,
            "aud": "myrlet-mcp",
            "sub": "someone",
            "email": "bob@example.test",
        }),
    );
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&unverified_email),
            Some(rpc(30, "ping", None))
        )
        .await
        .status,
        401
    );

    // Expired token.
    let expired = sign(
        &idp,
        json!({"alg": "ES256", "kid": "test-key"}),
        json!({"iss": idp.base, "exp": now_secs() - 10, "aud": "myrlet-mcp", "sub": "alice"}),
    );
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&expired),
            Some(rpc(4, "ping", None))
        )
        .await
        .status,
        401
    );

    // Not yet valid token.
    let not_yet_valid = sign(
        &idp,
        json!({"alg": "ES256", "kid": "test-key"}),
        json!({
            "iss": idp.base,
            "exp": now_secs() + 300,
            "nbf": now_secs() + 300,
            "aud": "myrlet-mcp",
            "sub": "alice",
        }),
    );
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&not_yet_valid),
            Some(rpc(41, "ping", None))
        )
        .await
        .status,
        401
    );

    // Malformed compact JWS forms and unsupported algorithms.
    let none_header = b64(br#"{"alg":"none","kid":"test-key"}"#);
    let none_claims = b64(&serde_json::to_vec(&json!({
        "iss": idp.base,
        "exp": now_secs() + 300,
        "aud": "myrlet-mcp",
        "sub": "alice",
    }))
    .unwrap());
    for malformed in [
        format!("{none_header}.{none_claims}."),
        "only-two.parts".to_owned(),
        "not-base64.payload.signature".to_owned(),
    ] {
        assert_eq!(
            send(
                &hub,
                "POST",
                "/mcp",
                Some(&malformed),
                Some(rpc(42, "ping", None))
            )
            .await
            .status,
            401,
            "malformed token {malformed:?} must be rejected"
        );
    }

    // Wrong issuer.
    let wrong_issuer = sign(
        &idp,
        json!({"alg": "ES256", "kid": "test-key"}),
        json!({"iss": "https://wrong.example.test", "exp": now_secs() + 300, "aud": "myrlet-mcp", "sub": "alice"}),
    );
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&wrong_issuer),
            Some(rpc(5, "ping", None))
        )
        .await
        .status,
        401
    );

    // Non-allowlisted subject.
    let unlisted = token(&idp, "mallory", None);
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&unlisted),
            Some(rpc(6, "ping", None))
        )
        .await
        .status,
        401
    );

    // Wrong audience and bad signature.
    let wrong_aud = sign(
        &idp,
        json!({"alg": "ES256", "kid": "test-key"}),
        json!({"iss": idp.base, "exp": now_secs() + 300, "aud": "other", "sub": "alice"}),
    );
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&wrong_aud),
            Some(rpc(7, "ping", None))
        )
        .await
        .status,
        401
    );
    let mut bad_sig = good.clone();
    let last = bad_sig.pop().unwrap();
    bad_sig.push(if last == 'A' { 'B' } else { 'A' });
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&bad_sig),
            Some(rpc(8, "ping", None))
        )
        .await
        .status,
        401
    );

    // Protocol version header negotiation.
    let unsupported = reqwest::Client::new()
        .post(format!("{}/mcp", hub.base))
        .bearer_auth(&good)
        .header("MCP-Protocol-Version", "1999-01-01")
        .json(&rpc(9, "ping", None))
        .send()
        .await
        .unwrap();
    assert_eq!(unsupported.status().as_u16(), 400);
    let supported = reqwest::Client::new()
        .post(format!("{}/mcp", hub.base))
        .bearer_auth(&good)
        .header("MCP-Protocol-Version", "2025-06-18")
        .json(&rpc(10, "ping", None))
        .send()
        .await
        .unwrap();
    assert_eq!(supported.status().as_u16(), 200);
}

#[tokio::test]
async fn direct_jwks_url_and_empty_allowlist_fail_closed() {
    let idp = mock_idp().await;
    let hub = start_mcp(oauth_config(
        &idp.base,
        Some(format!("{}/jwks.json", idp.base)),
        vec!["alice"],
        vec![],
    ))
    .await;
    let good = token(&idp, "alice", None);
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&good),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        200
    );

    let empty = start_mcp(oauth_config(
        &idp.base,
        Some(format!("{}/jwks.json", idp.base)),
        vec![],
        vec![],
    ))
    .await;
    assert_eq!(
        send(
            &empty,
            "POST",
            "/mcp",
            Some(&good),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        401,
        "an empty allowlist must fail closed"
    );
}

#[tokio::test]
async fn oauth_discovery_and_jwks_refuse_redirects_and_do_not_follow_them() {
    let idp = mock_idp().await;
    let good = token(&idp, "alice", None);

    let target_hits = Arc::new(AtomicUsize::new(0));
    let target_app = Router::new().route(
        "/jwks.json",
        get({
            let hits = Arc::clone(&target_hits);
            move || {
                let hits = Arc::clone(&hits);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"keys": []}))
                }
            }
        }),
    );
    let target_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_address = target_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(target_listener, target_app).await.unwrap();
    });
    let target_url = format!("http://{target_address}/jwks.json");

    let jwks_target = target_url.clone();
    let discovery_target = target_url.clone();
    let redirect_app = Router::new()
        .route(
            "/jwks.json",
            get(move || {
                let target = jwks_target.clone();
                async move {
                    (
                        axum::http::StatusCode::FOUND,
                        [(axum::http::header::LOCATION, target)],
                    )
                }
            }),
        )
        .route(
            "/.well-known/openid-configuration",
            get(move || {
                let target = discovery_target.clone();
                async move {
                    (
                        axum::http::StatusCode::FOUND,
                        [(axum::http::header::LOCATION, target)],
                    )
                }
            }),
        );
    let redirect_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect_address = redirect_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(redirect_listener, redirect_app).await.unwrap();
    });
    let redirect_base = format!("http://{redirect_address}");

    // A configured direct jwksUrl that redirects must fail closed without following it.
    let direct = start_mcp(oauth_config(
        &idp.base,
        Some(format!("{redirect_base}/jwks.json")),
        vec!["alice"],
        vec![],
    ))
    .await;
    assert_eq!(
        send(
            &direct,
            "POST",
            "/mcp",
            Some(&good),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        401
    );

    // Discovery itself may not redirect to the target either.
    let discovered = start_mcp(oauth_config(&redirect_base, None, vec!["alice"], vec![])).await;
    let redirected_token = sign(
        &idp,
        json!({"alg": "ES256", "kid": "test-key", "typ": "JWT"}),
        json!({
            "iss": redirect_base,
            "exp": now_secs() + 300,
            "aud": "myrlet-mcp",
            "sub": "alice",
        }),
    );
    assert_eq!(
        send(
            &discovered,
            "POST",
            "/mcp",
            Some(&redirected_token),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        401
    );
    assert_eq!(
        target_hits.load(Ordering::SeqCst),
        0,
        "the redirect target must never be requested"
    );
}

#[tokio::test]
async fn oauth_invalid_signature_refreshes_jwks_only_after_cooldown() {
    let idp = mock_idp().await;
    let hub = start_mcp(oauth_config(&idp.base, None, vec!["alice"], vec![])).await;
    let good = token(&idp, "alice", None);
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&good),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        200
    );
    assert_eq!(idp.jwks_hits.load(Ordering::SeqCst), 1);

    let mut sections: Vec<String> = good.split('.').map(str::to_owned).collect();
    let mut signature = sections[2].clone().into_bytes();
    signature[0] = if signature[0] == b'A' { b'B' } else { b'A' };
    sections[2] = String::from_utf8(signature).unwrap();
    let bad = sections.join(".");

    // Within one second of the cached fetch no refresh is attempted.
    assert_eq!(
        send(&hub, "POST", "/mcp", Some(&bad), Some(rpc(2, "ping", None)))
            .await
            .status,
        401
    );
    assert_eq!(idp.jwks_hits.load(Ordering::SeqCst), 1);

    // After one second one refresh is allowed for a possibly rotated key.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    assert_eq!(
        send(&hub, "POST", "/mcp", Some(&bad), Some(rpc(3, "ping", None)))
            .await
            .status,
        401
    );
    assert_eq!(idp.jwks_hits.load(Ordering::SeqCst), 2);

    // Another second later the cooldown still suppresses repeated outbound fetches.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    assert_eq!(
        send(&hub, "POST", "/mcp", Some(&bad), Some(rpc(4, "ping", None)))
            .await
            .status,
        401
    );
    assert_eq!(idp.jwks_hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn oauth_discovery_issuer_must_match_configured_issuer() {
    let idp = mock_idp().await;
    let (base, jwks_hits) = start_idp_server(
        idp.jwks.clone(),
        Some("https://wrong.example.test".to_owned()),
    )
    .await;
    let hub = start_mcp(oauth_config(&base, None, vec!["alice"], vec![])).await;
    let token = sign(
        &idp,
        json!({"alg": "ES256", "kid": "test-key", "typ": "JWT"}),
        json!({
            "iss": base,
            "exp": now_secs() + 300,
            "aud": "myrlet-mcp",
            "sub": "alice",
        }),
    );
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&token),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        401
    );
    assert_eq!(
        jwks_hits.load(Ordering::SeqCst),
        0,
        "a discovery issuer mismatch must not fetch JWKS"
    );
}

#[tokio::test]
async fn oauth_discovery_and_jwks_failures_fail_closed() {
    let idp = mock_idp().await;
    let jwks_hits = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route(
            "/missing-issuer/.well-known/openid-configuration",
            get({
                let base = base.clone();
                move || {
                    let base = base.clone();
                    async move { Json(json!({"jwks_uri": format!("{base}/jwks-good")})) }
                }
            }),
        )
        .route(
            "/missing-jwks/.well-known/openid-configuration",
            get({
                let base = base.clone();
                move || {
                    let base = base.clone();
                    async move { Json(json!({"issuer": format!("{base}/missing-jwks")})) }
                }
            }),
        )
        .route(
            "/bad-scheme/.well-known/openid-configuration",
            get({
                let base = base.clone();
                move || {
                    let base = base.clone();
                    async move {
                        Json(json!({
                            "issuer": format!("{base}/bad-scheme"),
                            "jwks_uri": "ftp://idp.example.test/jwks.json",
                        }))
                    }
                }
            }),
        )
        .route(
            "/jwks-500/.well-known/openid-configuration",
            get({
                let base = base.clone();
                move || {
                    let base = base.clone();
                    async move {
                        Json(json!({
                            "issuer": format!("{base}/jwks-500"),
                            "jwks_uri": format!("{base}/jwks-500.json"),
                        }))
                    }
                }
            }),
        )
        .route(
            "/jwks-bad-json/.well-known/openid-configuration",
            get({
                let base = base.clone();
                move || {
                    let base = base.clone();
                    async move {
                        Json(json!({
                            "issuer": format!("{base}/jwks-bad-json"),
                            "jwks_uri": format!("{base}/jwks-bad-json.json"),
                        }))
                    }
                }
            }),
        )
        .route(
            "/jwks-too-large/.well-known/openid-configuration",
            get({
                let base = base.clone();
                move || {
                    let base = base.clone();
                    async move {
                        Json(json!({
                            "issuer": format!("{base}/jwks-too-large"),
                            "jwks_uri": format!("{base}/jwks-too-large.json"),
                        }))
                    }
                }
            }),
        )
        .route(
            "/jwks-good",
            get({
                let jwks = idp.jwks.clone();
                let hits = Arc::clone(&jwks_hits);
                move || {
                    let jwks = jwks.clone();
                    let hits = Arc::clone(&hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(jwks)
                    }
                }
            }),
        )
        .route(
            "/jwks-500.json",
            get(|| async {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error": "upstream failure"})),
                )
            }),
        )
        .route(
            "/jwks-bad-json.json",
            get(|| async { (StatusCode::OK, "not json") }),
        )
        .route(
            "/jwks-too-large.json",
            get(|| async { (StatusCode::OK, "x".repeat(1024 * 1024 + 1)) }),
        );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let header = json!({"alg": "ES256", "kid": "test-key", "typ": "JWT"});

    for case in [
        "missing-issuer",
        "missing-jwks",
        "bad-scheme",
        "jwks-500",
        "jwks-bad-json",
        "jwks-too-large",
    ] {
        let issuer = format!("{base}/{case}");
        let hub = start_mcp(oauth_config(&issuer, None, vec!["alice"], vec![])).await;
        let bearer = sign(
            &idp,
            header.clone(),
            json!({
                "iss": issuer,
                "exp": now_secs() + 300,
                "aud": "myrlet-mcp",
                "sub": "alice",
            }),
        );
        let reply = send(
            &hub,
            "POST",
            "/mcp",
            Some(&bearer),
            Some(rpc(1, "ping", None)),
        )
        .await;
        assert_eq!(reply.status, 401, "{case}: {}", reply.body);
    }
    assert_eq!(
        jwks_hits.load(Ordering::SeqCst),
        0,
        "failed discovery must not fetch JWKS"
    );

    for path in ["jwks-500.json", "jwks-bad-json.json", "jwks-too-large.json"] {
        let hub = start_mcp(oauth_config(
            &base,
            Some(format!("{base}/{path}")),
            vec!["alice"],
            vec![],
        ))
        .await;
        let bearer = sign(
            &idp,
            header.clone(),
            json!({
                "iss": base,
                "exp": now_secs() + 300,
                "aud": "myrlet-mcp",
                "sub": "alice",
            }),
        );
        let reply = send(
            &hub,
            "POST",
            "/mcp",
            Some(&bearer),
            Some(rpc(1, "ping", None)),
        )
        .await;
        assert_eq!(reply.status, 401, "{path}: {}", reply.body);
    }
}
