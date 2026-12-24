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
use super::super::jwt::{self, VerifyOutcome};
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

    // Request B deterministically snapshots the stale cache while A is still fetching.
    // Its rotated token therefore fails against that snapshot exactly as in verify().
    let stale = verifier.current_keys().await.expect("stale cached JWKS");
    let previous = stale.fetched_at;
    let parsed_new = jwt::parse(&new_token).expect("parse the rotated token");
    assert_eq!(
        jwt::verify_signature(&parsed_new, &stale.keys),
        VerifyOutcome::InvalidSignature,
        "the second request must fail against the stale cache"
    );

    // B asks for the post-invalid refresh using that stale timestamp. A still owns the
    // refresh lock and has recorded the cooldown; releasing it lets both complete.
    let request_b = tokio::spawn({
        let verifier = Arc::clone(&verifier);
        async move { verifier.refresh_after_invalid(previous).await }
    });
    release_fetch.notify_one();

    let verified_a = tokio::time::timeout(Duration::from_secs(5), request_a)
        .await
        .expect("request A completes")
        .expect("request A task")
        .expect("request A verifies against the refreshed JWKS");
    assert_eq!(verified_a.subject.as_deref(), Some("alice"));

    let refreshed = tokio::time::timeout(Duration::from_secs(5), request_b)
        .await
        .expect("request B completes")
        .expect("request B task")
        .expect("request B refresh succeeds")
        .expect("request B reuses the newer cached JWKS during the cooldown");
    assert!(refreshed.fetched_at > previous);
    assert_eq!(
        jwt::verify_signature(&parsed_new, &refreshed.keys),
        VerifyOutcome::Valid
    );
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
