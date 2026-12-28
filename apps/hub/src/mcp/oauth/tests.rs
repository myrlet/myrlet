use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::routing::get;
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use serde_json::{json, Value};
use tokio::sync::Notify;

use super::super::config::McpOAuthConfig;
use super::OAuthVerifier;

struct TestKey {
    key: EcdsaKeyPair,
    jwks: Value,
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn test_key() -> TestKey {
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let key =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng).unwrap();
    let public = key.public_key().as_ref();
    assert_eq!(public.len(), 65);
    assert_eq!(public[0], 0x04);
    let jwks = json!({"keys": [{
        "kty": "EC",
        "crv": "P-256",
        "kid": "test-key",
        "alg": "ES256",
        "use": "sig",
        "x": b64(&public[1..33]),
        "y": b64(&public[33..65]),
    }]});
    TestKey { key, jwks }
}

fn token(key: &TestKey, issuer: &str) -> String {
    let header = b64(&serde_json::to_vec(&json!({
        "alg": "ES256",
        "kid": "test-key",
        "typ": "JWT",
    }))
    .unwrap());
    let claims = b64(&serde_json::to_vec(&json!({
        "iss": issuer,
        "exp": 4_000_000_000_u64,
        "aud": "myrlet-mcp",
        "sub": "alice",
    }))
    .unwrap());
    let input = format!("{header}.{claims}");
    let signature = key
        .key
        .sign(&SystemRandom::new(), input.as_bytes())
        .unwrap();
    format!("{input}.{}", b64(signature.as_ref()))
}

#[tokio::test]
async fn stale_invalid_token_reuses_newer_cached_jwks_during_cooldown() {
    let old_key = test_key();
    let new_key = test_key();
    let calls = Arc::new(AtomicUsize::new(0));
    let fetch_started = Arc::new(Notify::new());
    let release_fetch = Arc::new(Notify::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/jwks.json",
        get({
            let old_jwks = old_key.jwks.clone();
            let new_jwks = new_key.jwks.clone();
            let calls = Arc::clone(&calls);
            let fetch_started = Arc::clone(&fetch_started);
            let release_fetch = Arc::clone(&release_fetch);
            move || {
                let old_jwks = old_jwks.clone();
                let new_jwks = new_jwks.clone();
                let calls = Arc::clone(&calls);
                let fetch_started = Arc::clone(&fetch_started);
                let release_fetch = Arc::clone(&release_fetch);
                async move {
                    let call = calls.fetch_add(1, Ordering::SeqCst);
                    if call == 0 {
                        Json(old_jwks)
                    } else {
                        if call == 1 {
                            fetch_started.notify_one();
                            release_fetch.notified().await;
                        }
                        Json(new_jwks)
                    }
                }
            }
        }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let config = McpOAuthConfig {
        issuer: base.clone(),
        public_resource_url: "https://hub.example.test".to_owned(),
        audience: Some("myrlet-mcp".to_owned()),
        jwks_url: Some(format!("{base}/jwks.json")),
        allowed_subjects: vec!["alice".to_owned()],
        allowed_emails: Vec::new(),
    };
    let verifier = Arc::new(OAuthVerifier::new(config));
    let old_token = token(&old_key, &base);
    let new_token = token(&new_key, &base);

    verifier
        .verify(&old_token, &["alice".to_owned()], &[])
        .await
        .expect("the old key primes the JWKS cache");
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // The invalid-signature refresh path only runs after the one-second freshness gate.
    tokio::time::sleep(Duration::from_millis(1_100)).await;

    // Request A verifies the rotated token, misses the old cache, and blocks while
    // holding the refresh lock in its outbound JWKS fetch.
    let request_a = tokio::spawn({
        let verifier = Arc::clone(&verifier);
        let token = new_token.clone();
        async move { verifier.verify(&token, &["alice".to_owned()], &[]).await }
    });
    tokio::time::timeout(Duration::from_secs(5), fetch_started.notified())
        .await
        .expect("request A reaches the blocked JWKS refresh");

    // Drive the second verification all the way to the refresh lock before releasing A.
    // The stale cache is still fresh, so current_keys does not need the refresh lock.
    let allowed = ["alice".to_owned()];
    let request_b = verifier.verify(&new_token, &allowed, &[]);
    tokio::pin!(request_b);
    assert!(futures::poll!(&mut request_b).is_pending());
    release_fetch.notify_one();

    let verified_a = tokio::time::timeout(Duration::from_secs(5), request_a)
        .await
        .expect("request A completes")
        .expect("request A task")
        .expect("request A verifies against the refreshed JWKS");
    assert_eq!(verified_a.subject.as_deref(), Some("alice"));

    let verified_b = tokio::time::timeout(Duration::from_secs(5), request_b)
        .await
        .expect("request B completes")
        .expect("request B reuses the newer cached JWKS during the cooldown");
    assert_eq!(verified_b.subject.as_deref(), Some("alice"));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "both requests share one outbound JWKS refresh"
    );

    verifier
        .verify(&new_token, &["alice".to_owned()], &[])
        .await
        .expect("the refreshed cache remains usable");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

fn compact(header: &str, claims: &str) -> String {
    format!(
        "{}.{}.{}",
        b64(header.as_bytes()),
        b64(claims.as_bytes()),
        b64(&[0; 64])
    )
}

#[test]
fn discovery_jwks_uri_must_share_the_issuer_origin() {
    let same = url::Url::parse("https://id.example.test/jwks.json?version=1").unwrap();
    super::require_same_origin("https://id.example.test", &same).unwrap();
    let explicit_port = url::Url::parse("https://id.example.test:443/jwks.json").unwrap();
    super::require_same_origin("https://id.example.test", &explicit_port).unwrap();
    let other_host = url::Url::parse("https://keys.example.test/jwks.json").unwrap();
    assert!(super::require_same_origin("https://id.example.test", &other_host).is_err());
    let other_port = url::Url::parse("http://127.0.0.1:9/jwks.json").unwrap();
    assert!(super::require_same_origin("http://127.0.0.1:8", &other_port).is_err());
}

#[tokio::test]
async fn private_jwks_literals_are_refused_before_connect() {
    let config = McpOAuthConfig {
        issuer: "https://id.example.test".to_owned(),
        public_resource_url: "https://hub.example.test".to_owned(),
        audience: Some("myrlet-mcp".to_owned()),
        jwks_url: Some("http://169.254.169.254/latest".to_owned()),
        allowed_subjects: vec!["alice".to_owned()],
        allowed_emails: Vec::new(),
    };
    let verifier = OAuthVerifier::new(config);
    let token = compact(
        r#"{"alg":"ES256","kid":"test-key","typ":"JWT"}"#,
        r#"{"iss":"https://id.example.test","exp":4000000000,"sub":"alice"}"#,
    );
    let error = tokio::time::timeout(
        Duration::from_secs(2),
        verifier.verify(&token, &["alice".to_owned()], &[]),
    )
    .await
    .expect("private address check does not wait on the network")
    .expect_err("link-local JWKS URL is refused");
    assert!(error.contains("not public"), "{error}");
}

#[tokio::test]
async fn discovery_jwks_uri_on_another_origin_is_not_fetched() {
    let jwks_hits = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route(
            "/.well-known/openid-configuration",
            get({
                let base = base.clone();
                move || {
                    let base = base.clone();
                    async move {
                        Json(json!({
                            "issuer": base,
                            "jwks_uri": "http://127.0.0.1:1/jwks.json"
                        }))
                    }
                }
            }),
        )
        .route(
            "/jwks.json",
            get({
                let jwks_hits = Arc::clone(&jwks_hits);
                move || {
                    jwks_hits.fetch_add(1, Ordering::SeqCst);
                    async { Json(json!({"keys": []})) }
                }
            }),
        );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let config = McpOAuthConfig {
        issuer: base,
        public_resource_url: "https://hub.example.test".to_owned(),
        audience: None,
        jwks_url: None,
        allowed_subjects: vec!["alice".to_owned()],
        allowed_emails: Vec::new(),
    };
    let verifier = OAuthVerifier::new(config);
    let token = compact(
        r#"{"alg":"ES256","kid":"test-key","typ":"JWT"}"#,
        r#"{"iss":"https://id.example.test","exp":4000000000,"sub":"alice"}"#,
    );
    let error = verifier
        .verify(&token, &["alice".to_owned()], &[])
        .await
        .expect_err("cross-origin jwks_uri is refused");
    assert!(error.contains("same origin"), "{error}");
    assert_eq!(jwks_hits.load(Ordering::SeqCst), 0);
}

fn loopback_verifier(jwks_url: &str) -> OAuthVerifier {
    OAuthVerifier::new(McpOAuthConfig {
        issuer: "https://id.example.test".to_owned(),
        public_resource_url: "https://hub.example.test".to_owned(),
        audience: None,
        jwks_url: Some(jwks_url.to_owned()),
        allowed_subjects: Vec::new(),
        allowed_emails: Vec::new(),
    })
}

#[test]
fn arbitrary_hostname_resolving_to_loopback_is_rejected() {
    let attacker = url::Host::Domain("evil.example");
    let loopback: std::net::SocketAddr = "127.0.0.1:80".parse().unwrap();
    let v6: std::net::SocketAddr = "[::1]:80".parse().unwrap();
    let public: std::net::SocketAddr = "1.1.1.1:443".parse().unwrap();
    assert!(matches!(
        super::collect_pinned_addresses("http", &attacker, [loopback]),
        Err(super::PinError::NonPublic)
    ));
    assert!(matches!(
        super::collect_pinned_addresses("http", &attacker, [v6, public]),
        Err(super::PinError::NonPublic)
    ));
    assert!(matches!(
        super::collect_pinned_addresses(
            "http",
            &attacker,
            [
                "10.0.0.1:80".parse().unwrap(),
                "169.254.169.254:80".parse().unwrap()
            ]
        ),
        Err(super::PinError::NonPublic)
    ));
    let localhost = url::Host::Domain("localhost");
    assert!(super::collect_pinned_addresses("http", &localhost, [loopback, v6]).is_ok());
    let literal = url::Host::Ipv4("127.0.0.1".parse().unwrap());
    assert!(super::collect_pinned_addresses("http", &literal, [loopback]).is_ok());
}

#[tokio::test]
async fn stalled_lookup_host_is_bounded_by_the_supplied_timeout() {
    let bound = Duration::from_millis(200);
    let started = std::time::Instant::now();
    let result = super::lookup_host_bounded(
        bound,
        std::future::pending::<std::io::Result<Vec<std::net::SocketAddr>>>(),
    )
    .await;
    assert!(matches!(result, Err(super::HostLookupError::TimedOut)));
    let elapsed = started.elapsed();
    assert!(elapsed >= bound, "elapsed {elapsed:?} before the timeout");
    assert!(
        elapsed < super::FETCH_TIMEOUT,
        "stalled lookup ran for {elapsed:?}, past the JWKS fetch bound"
    );
    assert_eq!(super::FETCH_TIMEOUT, Duration::from_secs(10));
}

#[tokio::test]
async fn localhost_and_loopback_literals_still_build_a_jwks_client() {
    let verifier = loopback_verifier("http://127.0.0.1/jwks.json");
    for raw in [
        "http://127.0.0.1/jwks.json",
        "http://127.8.9.1/jwks.json",
        "http://[::1]/jwks.json",
        "http://localhost/jwks.json",
    ] {
        let url = url::Url::parse(raw).unwrap();
        verifier
            .client_for("JWKS", &url)
            .await
            .unwrap_or_else(|error| panic!("{raw} should stay allowed: {error}"));
    }
}
