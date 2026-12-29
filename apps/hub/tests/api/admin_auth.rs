//! Admin credential onboarding on the wire: authenticated per-device credential issuance, Web login/cookie
//! behavior, Admin management routes, and Admin SSE invalidation.
//!
//! These cases assert HTTP status, cookie attributes, same-origin enforcement, and the
//! SSE revalidation contract. Store tests own the underlying serialization semantics.

#![allow(unused_imports)]

use std::time::{Duration, Instant};

use axum::http::header::{COOKIE, LOCATION, ORIGIN, SET_COOKIE};

use crate::common::{self, *};

#[tokio::test]
async fn health_is_public_and_reports_liveness() {
    let hub = start().await;
    let (status, body) = hub.request("GET", "/v1/health", None, None, None).await;
    assert_eq!(status, 200);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"), "{body}");
    if let Some(revision) = body.get("revision") {
        let revision = revision.as_str().expect("revision is a string");
        assert!(
            matches!(revision.len(), 40 | 64)
                && revision.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "revision is a full Git object id: {body}"
        );
    }
    assert!(body.get("hubId").is_none());
}

#[tokio::test]
async fn an_admin_can_list_and_revoke_another_cli_credential() {
    let hub = start().await;
    let (other_id, other_token) = issue_device_credential(&hub).await;
    let (status, listed) = hub.get_admin("/v1/admin/credentials").await;
    assert_eq!(status, 200, "{listed}");
    let ids: Vec<&str> = listed["credentials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["credentialId"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&other_id.as_str()), "{listed}");

    let revoked = hub
        .delete_admin(&format!("/v1/admin/credentials/{other_id}"))
        .await;
    assert_eq!(revoked.0, 204, "{}", revoked.1);
    let rejected = hub.get_as("/v1/snapshot", &other_token).await;
    assert_eq!(rejected.0, 401, "{}", rejected.1);
    // The revoking credential still works.
    assert_eq!(hub.get_admin("/v1/snapshot").await.0, 200);
}

#[tokio::test]
async fn an_admin_cannot_revoke_the_credential_authenticating_the_request() {
    let hub = start().await;
    let (status, body) = hub
        .delete_admin(&format!("/v1/admin/credentials/{ADMIN_CREDENTIAL_ID}"))
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"], "CannotRevokeOwnCredential");
    assert_eq!(hub.get_admin("/v1/snapshot").await.0, 200);
}

#[tokio::test]
async fn a_worker_credential_cannot_use_admin_credential_routes() {
    let hub = start().await;
    let (_worker, credential) = hub.pair().await;
    for (method, path) in [
        ("GET", "/v1/admin/credentials"),
        ("POST", "/v1/admin/credentials"),
        ("POST", "/v1/admin/web-token/rotate"),
    ] {
        let (status, body) = hub
            .request(method, path, Some(&credential), None, None)
            .await;
        assert_eq!(status, 403, "{method} {path}: {body}");
        assert_eq!(body["requiredTier"], "admin");
    }
}

#[tokio::test]
async fn web_login_sets_a_persistent_httponly_cookie_and_authenticates_the_session() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    let set_cookie = login_set_cookie(&hub, &token).await;
    let cookie = set_cookie.split(';').next().unwrap().to_string();
    // The browser session is a separate opaque credential, not the login token.
    assert_ne!(cookie, format!("myrlet_admin={token}"));
    assert!(!cookie.contains(&token), "the token is never the cookie");
    assert!(set_cookie.starts_with("myrlet_admin="), "{set_cookie}");
    assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
    assert!(set_cookie.contains("SameSite=Strict"), "{set_cookie}");
    assert!(set_cookie.contains("Max-Age=31536000"), "{set_cookie}");
    assert!(set_cookie.contains("Path=/"), "{set_cookie}");
    // Plaintext HTTP, so the cookie is not marked Secure.
    assert!(!set_cookie.contains("Secure"), "{set_cookie}");

    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let probe = http
        .get(format!("{}/v1/snapshot", hub.base))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    let status = probe.status().as_u16();
    let body = probe.text().await.unwrap();
    assert_eq!(status, 200, "cookie=[{cookie}] body={body}");

    // The Web cookie is refused on the CLI-only rotation route.
    let rotate = hub
        .request_with_cookie("POST", "/v1/admin/web-token/rotate", &cookie)
        .await;
    assert_eq!(rotate.0, 403, "{}", rotate.1);
}

#[tokio::test]
async fn web_login_rejects_a_wrong_token_and_cross_origin_requests() {
    let hub = start().await;
    let _ = create_web_token(&hub).await;

    // A wrong credential returns the browser to the login page without setting a cookie.
    let (status, cookie, location) = post_login(&hub, "wrong-token", Some(&hub.base)).await;
    assert_eq!(status, 303);
    assert_eq!(location.as_deref(), Some("/?sign-in=failed"));
    assert!(cookie.is_none(), "a failed login must not set a cookie");

    // A cross-origin form post is refused before the token is considered.
    let (status, _, _) = post_login(&hub, "anything", Some("https://evil.example")).await;
    assert_eq!(status, 403);

    // A missing Origin is refused too.
    let (status, _, _) = post_login(&hub, "anything", None).await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn a_saturated_kdf_pool_fails_fast_without_taking_global_command_permits() {
    let hub = start().await;
    let _ = create_web_token(&hub).await;
    // Hold every costed-verification slot, as four slow logins would.
    let mut held = Vec::new();
    while let Ok(permit) = hub.state().web_login_permits.clone().try_acquire_owned() {
        held.push(permit);
    }
    assert!(!held.is_empty());
    let global_before = hub.state().command_permits.available_permits();

    // A burst is refused immediately: it never waits while holding a global command permit.
    let mut logins = Vec::new();
    for _ in 0..16 {
        let base = hub.base.clone();
        logins.push(tokio::spawn(async move {
            reqwest::Client::new()
                .post(format!("{base}/v1/auth/web/login"))
                .header(ORIGIN, base.as_str())
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body("password=whatever")
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }));
    }
    for login in logins {
        assert_eq!(login.await.unwrap(), 503);
    }
    assert_eq!(
        hub.state().command_permits.available_permits(),
        global_before,
        "a login burst must not consume global command permits"
    );
    // Unrelated authenticated API traffic is still served while the KDF pool is saturated.
    assert_eq!(hub.get_admin("/v1/snapshot").await.0, 200);
    drop(held);
}

#[tokio::test]
async fn cancelling_a_login_does_not_release_its_kdf_slot_before_the_derivation_finishes() {
    let hub = start().await;
    // A deliberately expensive but schema-valid verifier keeps the blocking derivation
    // running long enough to observe cancellation without racing a normal 600k derivation.
    let expensive = format!(
        "pbkdf2-sha256$1000000${}${}",
        "00".repeat(protocol::PASSWORD_SALT_BYTES),
        "00".repeat(protocol::PASSWORD_KEY_BYTES)
    );
    let (reply, events) = hub
        .store()
        .run_local_admin(
            protocol::LocalAdminCommand::WebPasswordCreate {
                verifier: expensive,
            },
            protocol::now_ms(),
        )
        .await
        .unwrap();
    assert!(reply.ok);
    hub.state().publish_events(events);

    // Hold three of the four slots, leaving exactly one for the request we cancel.
    let mut held = Vec::new();
    for _ in 0..3 {
        held.push(
            hub.state()
                .web_login_permits
                .clone()
                .try_acquire_owned()
                .expect("one of the four KDF slots is free"),
        );
    }

    let base = hub.base.clone();
    let origin = base.clone();
    let login = tokio::spawn(async move {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
            .post(format!("{base}/v1/auth/web/login"))
            .header(ORIGIN, origin)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body("password=not-the-passphrase")
            .send()
            .await
            .map(|response| response.status().as_u16())
    });

    // Wait until the request owns the last slot, which it moves into the blocking closure.
    let deadline = Instant::now() + Duration::from_secs(10);
    while hub.state().web_login_permits.available_permits() != 0 {
        assert!(
            Instant::now() < deadline,
            "the login request never acquired the last KDF slot"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // Dropping the request future must not free the slot while the detached blocking task
    // still derives. Under the old lifetime the permit dropped with this future.
    login.abort();
    assert!(login.await.unwrap_err().is_cancelled());
    assert_eq!(
        hub.state().web_login_permits.available_permits(),
        0,
        "cancelling the request released a KDF slot while the derivation was still running"
    );

    // A new login therefore fails fast instead of starting a fifth derivation.
    let (status, _, _) = post_login(&hub, "another-wrong-passphrase", Some(&hub.base)).await;
    assert_eq!(status, 503);

    // The detached derivation eventually finishes and returns its slot.
    let deadline = Instant::now() + Duration::from_secs(60);
    while hub.state().web_login_permits.available_permits() == 0 {
        assert!(
            Instant::now() < deadline,
            "the detached KDF task never released its slot"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(hub.state().web_login_permits.available_permits(), 1);
    drop(held);
}

#[tokio::test]
async fn web_login_with_a_chosen_passphrase_issues_a_distinct_session_and_rotation_kills_it() {
    let hub = start().await;
    let passphrase = "correct-horse-battery-staple";
    create_web_password(&hub, passphrase).await;

    // A wrong passphrase is rejected without issuing a cookie.
    let (status, refused, location) = post_login(&hub, "wrong-passphrase", Some(&hub.base)).await;
    assert_eq!(status, 303);
    assert_eq!(location.as_deref(), Some("/?sign-in=failed"));
    assert!(refused.is_none());

    let cookie = login(&hub, passphrase).await;
    // The cookie is a separate opaque session, not the chosen passphrase.
    assert!(!cookie.contains(passphrase));
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &cookie)
            .await
            .0,
        200
    );

    // The database holds only a salted, costed verifier — never the passphrase text.
    let stored = hub
        .store()
        .web_credential_verifier()
        .await
        .unwrap()
        .expect("the passphrase verifier");
    assert!(!stored.contains(passphrase));
    assert!(protocol::is_password_verifier(&stored));

    // Replace the passphrase through Local Root: the old session and old passphrase die.
    let replacement = protocol::hash_password("a-different-long-passphrase").unwrap();
    let (reply, events) = hub
        .store()
        .run_local_admin(
            protocol::LocalAdminCommand::WebPasswordRotate {
                verifier: replacement,
            },
            protocol::now_ms(),
        )
        .await
        .unwrap();
    assert!(reply.ok);
    hub.state().publish_events(events);
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &cookie)
            .await
            .0,
        401
    );
    assert_eq!(
        post_login(&hub, passphrase, Some(&hub.base)).await.0,
        303,
        "the old passphrase must stop working"
    );
    let new_cookie = login(&hub, "a-different-long-passphrase").await;
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &new_cookie)
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn rotating_the_web_token_invalidates_existing_cookies() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    let cookie = login(&hub, &token).await;
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &cookie)
            .await
            .0,
        200
    );

    let rotated = hub
        .post_admin("/v1/admin/web-token/rotate", None, None)
        .await;
    assert_eq!(rotated.0, 200, "{}", rotated.1);
    let new_token = rotated.1["webAdminToken"].as_str().unwrap();
    assert_ne!(new_token, token);
    // The old cookie is rejected immediately.
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &cookie)
            .await
            .0,
        401
    );
    // The new token logs in.
    let new_cookie = login(&hub, new_token).await;
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &new_cookie)
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn rotation_is_refused_when_no_web_token_exists() {
    let hub = start().await;
    let (status, body) = hub
        .post_admin("/v1/admin/web-token/rotate", None, None)
        .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["error"], "WebAdminTokenNotProvisioned");
}

#[tokio::test]
async fn logout_clears_the_cookie_without_revoking_the_shared_token() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    let cookie = login(&hub, &token).await;
    let response = reqwest::Client::new()
        .post(format!("{}/v1/auth/web/logout", hub.base))
        .header(ORIGIN, &hub.base)
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 204);
    let cleared = response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .map(|value| value.to_str().unwrap().to_string())
        .find(|value| value.contains("myrlet_admin="))
        .expect("a clearing Set-Cookie");
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    // The old browser session is invalid server-side, not only cleared client-side.
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &cookie)
            .await
            .0,
        401
    );
    // The token itself is still valid: logging in again works.
    let again = login(&hub, &token).await;
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &again)
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn logout_is_a_bounded_command_refused_during_shutdown() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    let cookie = login(&hub, &token).await;
    hub.state().begin_shutdown();

    let response = reqwest::Client::new()
        .post(format!("{}/v1/auth/web/logout", hub.base))
        .header(ORIGIN, &hub.base)
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 503);
    assert!(
        response.headers().get(SET_COOKIE).is_none(),
        "a refused logout must not clear or rewrite the browser cookie"
    );
}

#[tokio::test]
async fn a_cookie_authenticated_write_requires_a_matching_origin() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    let cookie = login(&hub, &token).await;

    // A cross-site form cannot drive an Admin write with the cookie.
    let cross_site = reqwest::Client::new()
        .post(format!("{}/v1/capabilities", hub.base))
        .header(ORIGIN, "https://evil.example")
        .header(COOKIE, &cookie)
        .header("Content-Type", "application/json")
        .body(r#"{"name":"docker","description":"a host feature"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(cross_site.status().as_u16(), 403);

    // The same write with the Hub's own Origin succeeds.
    let same_origin = reqwest::Client::new()
        .post(format!("{}/v1/capabilities", hub.base))
        .header(ORIGIN, &hub.base)
        .header(COOKIE, &cookie)
        .header("Content-Type", "application/json")
        .body(r#"{"name":"docker","description":"a host feature"}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(same_origin.status().as_u16(), 201);
}

#[tokio::test]
async fn cookie_writes_require_exact_same_origin_across_methods_and_routes() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    let cookie = login(&hub, &token).await;
    let (worker_id, _) = hub.pair().await;
    let created = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"ops","name":"Operations"}"#),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    let cases = [
        (
            "POST",
            "/v1/spaces".to_string(),
            Some(r#"{"id":"web-created","name":"Web Created"}"#),
            201,
        ),
        (
            "PATCH",
            "/v1/spaces/ops".to_string(),
            Some(r#"{"name":"Changed"}"#),
            200,
        ),
        (
            "PUT",
            format!("/v1/spaces/ops/grants/{worker_id}"),
            Some(r#"{"level":"read"}"#),
            200,
        ),
        ("DELETE", "/v1/spaces/ops".to_string(), None, 200),
        (
            "POST",
            "/v1/capabilities".to_string(),
            Some(r#"{"name":"docker","description":"host feature"}"#),
            201,
        ),
    ];
    let wrong_scheme = hub.base.replacen("http://", "https://", 1);
    for (method, path, body, _) in &cases {
        for origin in [
            None,
            Some("https://evil.example"),
            Some("null"),
            Some(wrong_scheme.as_str()),
        ] {
            let (status, response) =
                cookie_request(&hub, method, path, &cookie, origin, *body).await;
            assert_eq!(status, 403, "{method} {path} origin={origin:?}: {response}");
            assert_eq!(response["error"], "Forbidden", "{method} {path}");
        }
    }

    // None of the refused writes changed Hub state.
    assert_eq!(
        hub.get_admin("/v1/spaces/ops").await.1["name"],
        "Operations"
    );
    assert_eq!(hub.get_admin("/v1/spaces/web-created").await.0, 404);
    assert_eq!(
        hub.get_admin("/v1/spaces/ops/grants").await.1["grants"],
        json!([])
    );
    assert!(hub.get_admin("/v1/capabilities").await.1["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .all(|capability| capability["name"] != "docker"));

    // Reads with a cross-origin Origin are not state-changing and stay allowed.
    let (status, _) = cookie_request(
        &hub,
        "GET",
        "/v1/snapshot",
        &cookie,
        Some("https://evil.example"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "safe reads do not require a same-origin Origin"
    );

    // The same writes succeed with the Hub's own Origin.
    for (method, path, body, expected) in &cases {
        let (status, response) =
            cookie_request(&hub, method, path, &cookie, Some(&hub.base), *body).await;
        assert_eq!(status, *expected, "{method} {path}: {response}");
    }
}

#[tokio::test]
async fn https_web_login_and_logout_keep_httponly_samesite_secure_and_clearing_flags() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    let authority = hub.base.strip_prefix("http://").unwrap();
    let origin = format!("https://{authority}");
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // Behind a TLS-terminating proxy the effective scheme is HTTPS, so the browser cookie
    // carries Secure in addition to the fixed HttpOnly, SameSite, Path, and Max-Age flags.
    let response = http
        .post(format!("{}/v1/auth/web/login", hub.base))
        .header(ORIGIN, &origin)
        .header("X-Forwarded-Proto", "https")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("password={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 303);
    let set_cookie = response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("myrlet_admin="))
        .expect("a login Set-Cookie");
    for attribute in [
        "Path=/",
        "HttpOnly",
        "SameSite=Strict",
        "Max-Age=31536000",
        "Secure",
    ] {
        assert!(set_cookie.contains(attribute), "{attribute}: {set_cookie}");
    }
    let cookie = set_cookie.split(';').next().unwrap().to_string();

    // The effective scheme participates in the Origin check: plain http does not match.
    let wrong_scheme = http
        .post(format!("{}/v1/auth/web/login", hub.base))
        .header(ORIGIN, &hub.base)
        .header("X-Forwarded-Proto", "https")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("password={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_scheme.status().as_u16(), 403);

    // Clearing the cookie keeps the same protective attributes and expires it.
    let response = http
        .post(format!("{}/v1/auth/web/logout", hub.base))
        .header(ORIGIN, &origin)
        .header("X-Forwarded-Proto", "https")
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 204);
    let cleared = response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("myrlet_admin="))
        .expect("a clearing Set-Cookie");
    for attribute in [
        "Path=/",
        "HttpOnly",
        "SameSite=Strict",
        "Max-Age=0",
        "Secure",
    ] {
        assert!(cleared.contains(attribute), "{attribute}: {cleared}");
    }
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &cookie)
            .await
            .0,
        401,
        "logout also invalidates the session server-side"
    );
}

#[tokio::test]
async fn an_admin_credential_revocation_closes_only_its_own_stream() {
    let hub = start().await;
    let (revoked_id, revoked_token) = issue_device_credential(&hub).await;
    let mut revoked_stream = open_events(&hub, &revoked_token).await;
    let mut other_stream = open_events(&hub, ADMIN).await;

    let response = hub
        .delete_admin(&format!("/v1/admin/credentials/{revoked_id}"))
        .await;
    assert_eq!(response.0, 204, "{}", response.1);

    let marker = publish_task(&hub, "after-admin-revocation").await;
    // The unaffected stream keeps delivering.
    wait_for_task(&mut other_stream, &marker, Duration::from_secs(5)).await;
    // The revoked stream ends without that event.
    let frames = collect_until_end(&mut revoked_stream, Duration::from_secs(5)).await;
    assert!(
        !frames
            .iter()
            .any(|event| event["payload"]["taskId"] == marker),
        "a revoked Admin credential must not receive a later event"
    );
}

#[tokio::test]
async fn web_token_rotation_closes_web_streams_and_spares_cli_streams() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    let cookie = login(&hub, &token).await;
    let mut web_stream = hub.open_events_cookie(&cookie).await;
    let mut cli_stream = open_events(&hub, ADMIN).await;

    assert_eq!(
        hub.post_admin("/v1/admin/web-token/rotate", None, None)
            .await
            .0,
        200
    );
    let marker = publish_task(&hub, "after-web-rotation").await;
    wait_for_task(&mut cli_stream, &marker, Duration::from_secs(5)).await;
    let frames = collect_until_end(&mut web_stream, Duration::from_secs(5)).await;
    assert!(
        !frames
            .iter()
            .any(|event| event["payload"]["taskId"] == marker),
        "a rotated Web cookie must not receive a later event"
    );
}

#[tokio::test]
async fn logging_out_one_web_session_closes_only_its_stream() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    let first_cookie = login(&hub, &token).await;
    let second_cookie = login(&hub, &token).await;
    let mut first_stream = hub.open_events_cookie(&first_cookie).await;
    let mut second_stream = hub.open_events_cookie(&second_cookie).await;

    let response = reqwest::Client::new()
        .post(format!("{}/v1/auth/web/logout", hub.base))
        .header(ORIGIN, &hub.base)
        .header(COOKIE, &first_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 204);

    // The surviving session receives a later event; the logged-out stream closes before it.
    let marker = publish_task(&hub, "after-logout").await;
    wait_for_task(&mut second_stream, &marker, Duration::from_secs(5)).await;
    let frames = collect_until_end(&mut first_stream, Duration::from_secs(5)).await;
    assert!(
        !frames
            .iter()
            .any(|event| event["payload"]["taskId"] == marker),
        "a logged-out browser session must not receive a later event"
    );
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &first_cookie)
            .await
            .0,
        401
    );
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &second_cookie)
            .await
            .0,
        200
    );
}

/// Submit one Admin Task, producing a committed global event, and return its id.
async fn publish_task(hub: &Hub, key: &str) -> String {
    queued_task(hub, key, key).await
}

/// Provision the shared Web login credential as an operator-chosen passphrase.
async fn create_web_password(hub: &Hub, passphrase: &str) {
    let (reply, events) = hub
        .store()
        .run_local_admin(
            protocol::LocalAdminCommand::WebPasswordCreate {
                verifier: protocol::hash_password(passphrase).unwrap(),
            },
            protocol::now_ms(),
        )
        .await
        .unwrap();
    assert!(reply.ok);
    hub.state().publish_events(events);
}

/// Provision the shared Web Admin Token over the Hub-local Root path.
async fn create_web_token(hub: &Hub) -> String {
    let (reply, events) = hub
        .store()
        .run_local_admin(
            protocol::LocalAdminCommand::WebTokenCreate,
            protocol::now_ms(),
        )
        .await
        .unwrap();
    hub.state().publish_events(events);
    reply.web_admin_token.expect("the created Web token")
}

/// Post the native login form and return the complete `myrlet_admin` Set-Cookie value.
async fn login_set_cookie(hub: &Hub, token: &str) -> String {
    let (status, _, _) = post_login(hub, token, Some(&hub.base)).await;
    assert_eq!(status, 303, "login did not redirect");
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let response = http
        .post(format!("{}/v1/auth/web/login", hub.base))
        .header(ORIGIN, &hub.base)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("password={token}"))
        .send()
        .await
        .unwrap();
    response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("myrlet_admin="))
        .expect("a Set-Cookie header")
        .to_string()
}

/// Post the native login form and return the `myrlet_admin` cookie pair.
async fn login(hub: &Hub, token: &str) -> String {
    let (status, cookie, _) = post_login_with_cookie(hub, token, Some(&hub.base)).await;
    assert_eq!(status, 303, "login did not redirect");
    cookie.expect("a Set-Cookie header")
}

async fn post_login(
    hub: &Hub,
    token: &str,
    origin: Option<&str>,
) -> (u16, Option<String>, Option<String>) {
    post_login_with_cookie(hub, token, origin).await
}

async fn post_login_with_cookie(
    hub: &Hub,
    token: &str,
    origin: Option<&str>,
) -> (u16, Option<String>, Option<String>) {
    post_login_with_existing_cookie(hub, token, origin, None).await
}

async fn post_login_with_existing_cookie(
    hub: &Hub,
    token: &str,
    origin: Option<&str>,
    existing_cookie: Option<&str>,
) -> (u16, Option<String>, Option<String>) {
    // A login redirect must be observed, not followed: following it would lose the
    // Set-Cookie header and turn the 303 into a 200 page load.
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let mut request = http
        .post(format!("{}/v1/auth/web/login", hub.base))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("password={token}"));
    if let Some(origin) = origin {
        request = request.header(ORIGIN, origin);
    }
    if let Some(cookie) = existing_cookie {
        request = request.header(COOKIE, cookie);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let cookie = response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("myrlet_admin="))
        // The request carries only the `name=value` pair. The complete header value is
        // asserted separately in the cookie-attribute test.
        .map(|value| value.split(';').next().unwrap().to_string());
    (status, cookie, location)
}

/// Issue one independent per-device Admin CLI credential through the authenticated Web Admin
/// operation (`POST /v1/admin/credentials`).
async fn issue_device_credential(hub: &Hub) -> (String, String) {
    let (status, approved) = hub.post_admin("/v1/admin/credentials", None, None).await;
    assert_eq!(status, 201, "{approved}");
    (
        approved["credentialId"].as_str().unwrap().to_string(),
        approved["credential"].as_str().unwrap().to_string(),
    )
}

/// Send one Web-cookie request with an explicit `Origin` and optional JSON body.
async fn cookie_request(
    hub: &Hub,
    method: &str,
    path: &str,
    cookie: &str,
    origin: Option<&str>,
    body: Option<&str>,
) -> (u16, Value) {
    let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
    let mut request = reqwest::Client::new()
        .request(method, format!("{}{path}", hub.base))
        .header(COOKIE, cookie);
    if let Some(origin) = origin {
        request = request.header(ORIGIN, origin);
    }
    if let Some(body) = body {
        request = request
            .header("Content-Type", "application/json")
            .body(body.to_owned());
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn logout_requires_a_same_origin_request_even_without_an_origin_header() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    let cookie = login(&hub, &token).await;

    let missing = reqwest::Client::new()
        .post(format!("{}/v1/auth/web/logout", hub.base))
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status().as_u16(), 403);

    let cross = reqwest::Client::new()
        .post(format!("{}/v1/auth/web/logout", hub.base))
        .header(ORIGIN, "https://evil.example")
        .header(COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(cross.status().as_u16(), 403);

    // The cookie still works: the refused logouts changed nothing.
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &cookie)
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn disabling_the_ui_rejects_web_login_and_an_existing_cookie() {
    let hub = start_with_ui(false).await;
    let token = create_web_token(&hub).await;

    let (status, _, _) = post_login(&hub, &token, Some(&hub.base)).await;
    assert_eq!(status, 404, "Web login is unavailable with the UI disabled");

    // Any Web cookie is rejected on an API-only Hub.
    let cookie = "myrlet_admin=unused-session".to_string();
    let read = hub
        .request_with_cookie("GET", "/v1/snapshot", &cookie)
        .await;
    assert_eq!(read.0, 401, "{}", read.1);

    // CLI Admin and Local Root still work with the UI disabled.
    assert_eq!(hub.get_admin("/v1/snapshot").await.0, 200);
    let (reply, _) = hub
        .store()
        .run_local_admin(
            protocol::LocalAdminCommand::CredentialsList,
            protocol::now_ms(),
        )
        .await
        .unwrap();
    assert!(reply.ok);
}

#[tokio::test]
async fn listing_devices_includes_issued_credentials_for_headless_revoke() {
    let hub = start().await;
    let (credential_id, token) = issue_device_credential(&hub).await;

    let (status, credentials) = hub.get_admin("/v1/admin/credentials").await;
    assert_eq!(status, 200, "{credentials}");
    let ids: Vec<&str> = credentials["credentials"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["credentialId"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&credential_id.as_str()), "{credentials}");

    // Revoke by the ID the list reported, then confirm the credential is dead.
    let revoked = hub
        .delete_admin(&format!("/v1/admin/credentials/{credential_id}"))
        .await;
    assert_eq!(revoked.0, 204, "{}", revoked.1);
    assert_eq!(hub.get_as("/v1/snapshot", &token).await.0, 401);
}

#[tokio::test]
async fn a_revoked_credential_is_rejected_before_any_new_stream_opens() {
    let hub = start().await;
    let (credential_id, token) = issue_device_credential(&hub).await;
    for index in 0..20 {
        publish_task(&hub, &format!("backfill-{index}")).await;
    }
    let response = hub
        .delete_admin(&format!("/v1/admin/credentials/{credential_id}"))
        .await;
    assert_eq!(response.0, 204, "{}", response.1);
    publish_task(&hub, "after-revoke").await;

    // The revoked credential cannot open a new stream, replay included.
    let denied = hub.get_as("/v1/events", &token).await;
    assert_eq!(denied.0, 401, "{}", denied.1);
}

#[tokio::test]
async fn a_stale_cookie_does_not_block_a_fresh_login() {
    let hub = start().await;
    let token = create_web_token(&hub).await;
    // A cookie left over from another Hub instance (or an earlier token) must not be able
    // to block signing in: login sets the cookie and the handler itself enforces Origin.
    let stale = "myrlet_admin=stale-value-from-a-previous-instance";
    let (status, cookie, _) =
        post_login_with_existing_cookie(&hub, &token, Some(&hub.base), Some(stale)).await;
    assert_eq!(status, 303, "a stale cookie must not block login");
    let cookie = cookie.expect("a fresh cookie");
    assert_ne!(cookie, stale);
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &cookie)
            .await
            .0,
        200
    );
}

#[tokio::test]
async fn the_first_remote_admin_can_be_issued_through_web_admin_with_the_ui_disabled() {
    let hub = start_with_ui(false).await;
    // Without a remote credential or Web UI, Local Root issues one per-device CLI credential.
    let (reply, _) = hub
        .store()
        .run_local_admin(
            protocol::LocalAdminCommand::CredentialIssue {
                tier: protocol::ApiCredentialTier::Admin,
                label: None,
            },
            protocol::now_ms(),
        )
        .await
        .unwrap();
    assert!(reply.ok, "{reply:?}");
    let issued = reply.admin_credential.clone().expect("issued credential");
    let snapshot = hub.get_as("/v1/snapshot", &issued.credential).await;
    assert_eq!(snapshot.0, 200, "{}", snapshot.1);
    // The secret is returned once and never listed.
    let (status, listed) = hub.get_admin("/v1/admin/credentials").await;
    assert_eq!(status, 200, "{listed}");
    assert!(!listed.to_string().contains(&issued.credential));
    // An authenticated Admin can issue another independent per-device credential.
    let (status, issued_again) = hub.post_admin("/v1/admin/credentials", None, None).await;
    assert_eq!(status, 201, "{issued_again}");
    let second = issued_again["credential"].as_str().unwrap();
    assert_ne!(second, issued.credential);
    // Rotating the shared Web credential is a distinct operation that issues no CLI credential.
    hub.store()
        .run_local_admin(
            protocol::LocalAdminCommand::WebTokenCreate,
            protocol::now_ms(),
        )
        .await
        .unwrap();
    let rotated = hub
        .post_admin("/v1/admin/web-token/rotate", None, None)
        .await;
    assert_eq!(rotated.0, 200, "{}", rotated.1);
    assert!(rotated.1.get("credential").is_none());
    assert!(rotated.1.get("webAdminToken").is_some());
    // Per-device revocation leaves the other credential valid; Local Root recovery remains.
    let revoked = hub
        .delete_admin(&format!("/v1/admin/credentials/{}", issued.credential_id))
        .await;
    assert_eq!(revoked.0, 204, "{}", revoked.1);
    assert_eq!(hub.get_as("/v1/snapshot", &issued.credential).await.0, 401);
    assert_eq!(hub.get_as("/v1/snapshot", second).await.0, 200);
}
