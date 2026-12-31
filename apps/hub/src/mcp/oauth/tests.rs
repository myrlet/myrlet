use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use serde_json::{json, Value};
use tokio::sync::Notify;

use super::super::config::McpOAuthConfig;
use super::{CachedJwks, OAuthVerifier, VerifyError, JWKS_TTL, MAX_REFRESH_WAITERS};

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

fn seed_cache(verifier: &OAuthVerifier, key: &TestKey, age: Duration) {
    let keys = crate::mcp::jwt::parse_jwks(&key.jwks).unwrap();
    *verifier.cache.lock().unwrap() = Some(CachedJwks {
        keys,
        fetched_at: Instant::now() - age,
    });
}

async fn blocked_jwks_server(jwks: Value) -> (String, Arc<AtomicUsize>, Arc<Notify>, Arc<Notify>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let fetch_started = Arc::new(Notify::new());
    let release_fetch = Arc::new(Notify::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route(
        "/jwks.json",
        get({
            let calls = Arc::clone(&calls);
            let fetch_started = Arc::clone(&fetch_started);
            let release_fetch = Arc::clone(&release_fetch);
            move || {
                let calls = Arc::clone(&calls);
                let fetch_started = Arc::clone(&fetch_started);
                let release_fetch = Arc::clone(&release_fetch);
                let jwks = jwks.clone();
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    fetch_started.notify_one();
                    release_fetch.notified().await;
                    Json(jwks)
                }
            }
        }),
    );
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, calls, fetch_started, release_fetch)
}

fn verifier_for(base: &str) -> Arc<OAuthVerifier> {
    Arc::new(OAuthVerifier::new(McpOAuthConfig {
        issuer: base.to_owned(),
        public_resource_url: "https://hub.example.test".to_owned(),
        audience: Some("myrlet-mcp".to_owned()),
        jwks_url: Some(format!("{base}/jwks.json")),
        allowed_subjects: vec!["alice".to_owned()],
        allowed_emails: Vec::new(),
    }))
}

#[tokio::test]
async fn invalid_refresh_claims_cooldown_before_waiting_for_an_inflight_fetch() {
    let old_key = test_key();
    let new_key = test_key();
    let (base, calls, fetch_started, release_fetch) =
        blocked_jwks_server(new_key.jwks.clone()).await;
    let verifier = verifier_for(&base);
    let new_token = token(&new_key, &base);

    // The old cache is inside TTL but past the one-second invalid-signature gate.
    seed_cache(&verifier, &old_key, Duration::from_secs(2));

    let request_a = tokio::spawn({
        let verifier = Arc::clone(&verifier);
        let token = new_token.clone();
        async move { verifier.verify(&token, &["alice".to_owned()], &[]).await }
    });
    tokio::time::timeout(Duration::from_secs(5), fetch_started.notified())
        .await
        .expect("request A reaches the blocked JWKS refresh");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(verifier.invalid_refresh.lock().unwrap().is_some());

    // B observes the claimed cooldown and fails immediately instead of entering the
    // single-flight refresh waiter path behind A.
    let allowed = ["alice".to_owned()];
    let request_b = verifier.verify(&new_token, &allowed, &[]);
    tokio::pin!(request_b);
    assert!(matches!(
        futures::poll!(&mut request_b),
        std::task::Poll::Ready(Err(VerifyError::Invalid(message)))
            if message == "token signature verification failed"
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        verifier.refresh_waiters.available_permits(),
        MAX_REFRESH_WAITERS
    );

    release_fetch.notify_one();
    let verified_a = tokio::time::timeout(Duration::from_secs(5), request_a)
        .await
        .expect("request A completes")
        .expect("request A task")
        .expect("request A verifies against the refreshed JWKS");
    assert_eq!(verified_a.subject.as_deref(), Some("alice"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn invalid_refresh_reuses_newer_cached_jwks_during_cooldown() {
    let key = test_key();
    let verifier = loopback_verifier("http://127.0.0.1:9/jwks.json");
    seed_cache(&verifier, &key, Duration::from_secs(1));
    let previous = Instant::now() - Duration::from_secs(2);
    *verifier.invalid_refresh.lock().unwrap() = Some(Instant::now());

    let cached = verifier
        .refresh_after_invalid(previous)
        .await
        .expect("newer cache lookup succeeds")
        .expect("the newer cache is reused during cooldown");
    assert_eq!(cached.keys.len(), 1);
}

#[tokio::test]
async fn timed_out_jwks_fetch_is_retried() {
    let (base, calls, started, release) = blocked_jwks_server(test_key().jwks).await;
    let verifier = verifier_for(&base);
    let leader = tokio::spawn({
        let verifier = Arc::clone(&verifier);
        async move { verifier.current_keys().await }
    });
    tokio::time::timeout(Duration::from_secs(5), started.notified())
        .await
        .unwrap();
    tokio::time::pause();
    tokio::time::advance(super::FETCH_TIMEOUT + Duration::from_secs(1)).await;
    assert!(matches!(
        leader.await.unwrap(),
        Err(VerifyError::Invalid(_))
    ));
    tokio::time::resume();
    assert!(super::lock_unpoisoned(&verifier.cache).is_none());

    release.notify_waiters();
    release.notify_one();
    verifier.current_keys().await.expect("retry fetches keys");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn cancelled_jwks_leader_hands_off_to_waiter_and_releases_permit() {
    let (base, calls, started, release) = blocked_jwks_server(test_key().jwks).await;
    let verifier = verifier_for(&base);
    tokio::time::timeout(Duration::from_secs(5), async {
        let leader = tokio::spawn({
            let verifier = Arc::clone(&verifier);
            async move { verifier.current_keys().await }
        });
        started.notified().await;
        let follower = tokio::spawn({
            let verifier = Arc::clone(&verifier);
            async move { verifier.current_keys().await }
        });
        while verifier.refresh_waiters.available_permits() != MAX_REFRESH_WAITERS - 1 {
            tokio::task::yield_now().await;
        }
        leader.abort();
        assert!(leader.await.unwrap_err().is_cancelled());
        started.notified().await;
        assert_eq!(
            verifier.refresh_waiters.available_permits(),
            MAX_REFRESH_WAITERS
        );
        release.notify_waiters();
        follower.await.unwrap().expect("follower fetches keys");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    })
    .await
    .expect("waiting follower takes over the cancelled fetch");
}

#[tokio::test]
async fn concurrent_refresh_waiters_share_one_fetch_outside_the_state_lock() {
    let old_key = test_key();
    let new_key = test_key();
    let (base, calls, fetch_started, release_fetch) =
        blocked_jwks_server(new_key.jwks.clone()).await;
    let verifier = verifier_for(&base);
    seed_cache(&verifier, &old_key, JWKS_TTL + Duration::from_secs(1));

    let leader = tokio::spawn({
        let verifier = Arc::clone(&verifier);
        async move { verifier.current_keys().await }
    });
    tokio::time::timeout(Duration::from_secs(5), fetch_started.notified())
        .await
        .expect("leader reaches the blocked JWKS refresh");
    assert!(
        verifier.refresh.try_lock().is_ok(),
        "network I/O must not hold the JWKS coordination lock"
    );

    let followers: Vec<_> = (0..3)
        .map(|_| {
            tokio::spawn({
                let verifier = Arc::clone(&verifier);
                async move { verifier.current_keys().await }
            })
        })
        .collect();
    tokio::time::timeout(Duration::from_secs(5), async {
        while verifier.refresh_waiters.available_permits() != MAX_REFRESH_WAITERS - 3 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("followers join the same in-flight refresh");
    release_fetch.notify_one();

    tokio::time::timeout(Duration::from_secs(5), leader)
        .await
        .expect("leader completes")
        .expect("leader task")
        .expect("leader refreshes the JWKS");
    for follower in followers {
        tokio::time::timeout(Duration::from_secs(5), follower)
            .await
            .expect("follower completes")
            .expect("follower task")
            .expect("follower reuses the shared JWKS refresh");
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let new_token = token(&new_key, &base);
    let verified = verifier
        .verify(&new_token, &["alice".to_owned()], &[])
        .await
        .expect("the refreshed cache verifies the rotated token");
    assert_eq!(verified.subject.as_deref(), Some("alice"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn refresh_waiter_overflow_fails_fast_with_service_unavailable() {
    let old_key = test_key();
    let new_key = test_key();
    let (base, calls, fetch_started, release_fetch) =
        blocked_jwks_server(new_key.jwks.clone()).await;
    let verifier = verifier_for(&base);
    seed_cache(&verifier, &old_key, JWKS_TTL + Duration::from_secs(1));

    let leader = tokio::spawn({
        let verifier = Arc::clone(&verifier);
        async move { verifier.current_keys().await }
    });
    tokio::time::timeout(Duration::from_secs(5), fetch_started.notified())
        .await
        .expect("leader reaches the blocked JWKS refresh");

    let full = verifier
        .refresh_waiters
        .try_acquire_many(MAX_REFRESH_WAITERS as u32)
        .expect("test reserves every waiter permit");
    let error = tokio::time::timeout(Duration::from_secs(1), verifier.current_keys())
        .await
        .expect("overflow fails without waiting for the fetch")
        .expect_err("an over-cap refresh waiter is rejected");
    assert_eq!(error, VerifyError::Overloaded);
    let api_error = crate::mcp::oauth_authentication_error(error);
    assert_eq!(api_error.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    drop(full);
    release_fetch.notify_one();
    tokio::time::timeout(Duration::from_secs(5), leader)
        .await
        .expect("leader completes")
        .expect("leader task")
        .expect("leader refreshes the JWKS");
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
    assert!(error.to_string().contains("not public"), "{error}");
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
    assert!(error.to_string().contains("same origin"), "{error}");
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
