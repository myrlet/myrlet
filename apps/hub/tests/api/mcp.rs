#![allow(unused_imports)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hub::{McpConfig, McpOAuthConfig};
use protocol::McpMode;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use serde_json::{json, Value};

use crate::common::{self, *};

struct MockIdp {
    base: String,
    key: EcdsaKeyPair,
    jwks: Value,
    jwks_hits: Arc<AtomicUsize>,
}

#[derive(Clone)]
struct IdpState {
    issuer: String,
    discovery_issuer: Option<String>,
    jwks: Value,
    jwks_hits: Arc<AtomicUsize>,
}

async fn discovery(State(state): State<IdpState>) -> Json<Value> {
    Json(json!({
        "issuer": state.discovery_issuer.as_deref().unwrap_or(&state.issuer),
        "jwks_uri": format!("{}/jwks.json", state.issuer),
    }))
}

async fn serve_jwks(State(state): State<IdpState>) -> Json<Value> {
    state.jwks_hits.fetch_add(1, Ordering::SeqCst);
    Json(state.jwks)
}

fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

async fn start_idp_server(
    jwks: Value,
    discovery_issuer: Option<String>,
) -> (String, Arc<AtomicUsize>) {
    let jwks_hits = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let base = format!("http://{address}");
    let state = IdpState {
        issuer: base.clone(),
        discovery_issuer,
        jwks,
        jwks_hits: Arc::clone(&jwks_hits),
    };
    let app = Router::new()
        .route("/.well-known/openid-configuration", get(discovery))
        .route("/jwks.json", get(serve_jwks))
        .with_state(state);
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (base, jwks_hits)
}

async fn mock_idp() -> MockIdp {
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
    let (base, jwks_hits) = start_idp_server(jwks.clone(), None).await;
    MockIdp {
        base,
        key,
        jwks,
        jwks_hits,
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn sign(idp: &MockIdp, header: Value, claims: Value) -> String {
    let header = b64(&serde_json::to_vec(&header).unwrap());
    let claims = b64(&serde_json::to_vec(&claims).unwrap());
    let input = format!("{header}.{claims}");
    let signature = idp
        .key
        .sign(&SystemRandom::new(), input.as_bytes())
        .unwrap();
    format!("{input}.{}", b64(signature.as_ref()))
}

fn token(idp: &MockIdp, subject: &str, email: Option<&str>) -> String {
    let mut claims = json!({
        "iss": idp.base,
        "exp": now_secs() + 300,
        "aud": "myrlet-mcp",
        "sub": subject,
    });
    if let Some(email) = email {
        claims["email"] = json!(email);
        claims["email_verified"] = json!(true);
    }
    sign(
        idp,
        json!({"alg": "ES256", "kid": "test-key", "typ": "JWT"}),
        claims,
    )
}

fn oauth_config(
    issuer: &str,
    jwks_url: Option<String>,
    allowed_subjects: Vec<&str>,
    allowed_emails: Vec<&str>,
) -> McpConfig {
    McpConfig {
        enabled: true,
        mode: McpMode::ReadOnly,
        allow_admin_token: false,
        oauth: Some(McpOAuthConfig {
            issuer: issuer.to_owned(),
            public_resource_url: "https://hub.example.test".to_owned(),
            audience: Some("myrlet-mcp".to_owned()),
            jwks_url,
            allowed_subjects: allowed_subjects.into_iter().map(str::to_owned).collect(),
            allowed_emails: allowed_emails.into_iter().map(str::to_owned).collect(),
        }),
    }
}

fn admin_only(mode: McpMode) -> McpConfig {
    McpConfig {
        enabled: true,
        mode,
        allow_admin_token: true,
        oauth: None,
    }
}

async fn start_mcp(config: McpConfig) -> Hub {
    start_with_config(move |config_ref| config_ref.mcp = config).await
}

struct Reply {
    status: u16,
    headers: reqwest::header::HeaderMap,
    body: Value,
}

async fn send(
    hub: &Hub,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Reply {
    let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
    let mut request = reqwest::Client::new().request(method, format!("{}{path}", hub.base));
    if let Some(bearer) = bearer {
        request = request.bearer_auth(bearer);
    }
    if let Some(body) = body {
        request = request
            .header("Content-Type", "application/json")
            .body(serde_json::to_vec(&body).unwrap());
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = response.json().await.unwrap_or(Value::Null);
    Reply {
        status,
        headers,
        body,
    }
}

fn rpc(id: u64, method: &str, params: Option<Value>) -> Value {
    let mut value = json!({"jsonrpc": "2.0", "id": id, "method": method});
    if let Some(params) = params {
        value["params"] = params;
    }
    value
}

async fn post_rpc(hub: &Hub, bearer: &str, id: u64, method: &str, params: Option<Value>) -> Reply {
    send(
        hub,
        "POST",
        "/mcp",
        Some(bearer),
        Some(rpc(id, method, params)),
    )
    .await
}

async fn send_bytes(hub: &Hub, path: &str, bearer: Option<&str>, body: Vec<u8>) -> Reply {
    let mut request = reqwest::Client::new()
        .post(format!("{}{path}", hub.base))
        .header("Content-Type", "application/json")
        .body(body);
    if let Some(bearer) = bearer {
        request = request.bearer_auth(bearer);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = response.json().await.unwrap_or(Value::Null);
    Reply {
        status,
        headers,
        body,
    }
}

async fn start_mcp_with_idp(idp: &MockIdp, mode: McpMode) -> Hub {
    let mut config = oauth_config(&idp.base, None, vec!["alice"], vec![]);
    config.mode = mode;
    start_mcp(config).await
}

async fn create_web_cookie(hub: &Hub) -> String {
    let (reply, events) = hub
        .store()
        .run_local_admin(
            protocol::LocalAdminCommand::WebTokenCreate,
            protocol::now_ms(),
        )
        .await
        .unwrap();
    hub.state().publish_events(events);
    let token = reply.web_admin_token.expect("the created Web token");
    let response = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap()
        .post(format!("{}/v1/auth/web/login", hub.base))
        .header("Origin", &hub.base)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("password={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 303);
    let prefix = format!("{}=", protocol::WEB_ADMIN_COOKIE);
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with(&prefix))
        .map(|value| value.split(';').next().unwrap().to_owned())
        .expect("the Web Admin cookie")
}

#[tokio::test]
async fn disabled_mcp_has_no_http_surface() {
    let hub = start().await;
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(ADMIN),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        404
    );
    assert_eq!(send(&hub, "GET", "/mcp", None, None).await.status, 404);
    assert_eq!(send(&hub, "DELETE", "/mcp", None, None).await.status, 404);
    assert_eq!(
        send(
            &hub,
            "GET",
            "/.well-known/oauth-protected-resource",
            None,
            None
        )
        .await
        .status,
        404
    );
}

#[tokio::test]
async fn protected_resource_metadata_and_401_challenge() {
    let idp = mock_idp().await;
    let hub = start_mcp(oauth_config(&idp.base, None, vec!["alice"], vec![])).await;
    let metadata = send(
        &hub,
        "GET",
        "/.well-known/oauth-protected-resource",
        None,
        None,
    )
    .await;
    assert_eq!(metadata.status, 200, "{}", metadata.body);
    assert_eq!(
        metadata.body,
        json!({
            "resource": "https://hub.example.test",
            "authorization_servers": [idp.base],
            "bearer_methods_supported": ["header"],
        })
    );

    let missing = send(&hub, "POST", "/mcp", None, Some(rpc(1, "ping", None))).await;
    assert_eq!(missing.status, 401);
    let challenge = missing
        .headers
        .get("www-authenticate")
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        challenge,
        "Bearer resource_metadata=\"https://hub.example.test/.well-known/oauth-protected-resource\""
    );

    let invalid = send(
        &hub,
        "POST",
        "/mcp",
        Some("not-a-jwt"),
        Some(rpc(1, "ping", None)),
    )
    .await;
    assert_eq!(invalid.status, 401);
    assert!(invalid.headers.contains_key("www-authenticate"));

    let get_missing = send(&hub, "GET", "/mcp", None, None).await;
    assert_eq!(get_missing.status, 401);
    assert!(get_missing.headers.contains_key("www-authenticate"));
    let get_invalid = send(&hub, "GET", "/mcp", Some("not-a-jwt"), None).await;
    assert_eq!(get_invalid.status, 401);
    assert!(get_invalid.headers.contains_key("www-authenticate"));
    let delete = send(&hub, "DELETE", "/mcp", None, None).await;
    assert_eq!(delete.status, 405);
    assert_eq!(delete.headers.get("allow").unwrap(), "GET, POST");
}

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
    assert_eq!(initialize.status, 200, "{}", initialize.body);
    assert_eq!(initialize.body["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(
        initialize.body["result"]["serverInfo"]["name"],
        "myrlet-hub"
    );
    let instructions = initialize.body["result"]["instructions"]
        .as_str()
        .expect("initialize instructions string");
    assert!(instructions.contains("doc:space:<space>:memory"));
    assert!(instructions.contains("doc:space:<space>:board"));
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
async fn admin_bearer_is_opt_in_only() {
    let idp = mock_idp().await;
    let mut denied = oauth_config(&idp.base, None, vec!["alice"], vec![]);
    denied.allow_admin_token = false;
    let hub = start_mcp(denied).await;
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(ADMIN),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        401
    );

    let denied_stream = reqwest::Client::new()
        .get(format!("{}/mcp", hub.base))
        .bearer_auth(ADMIN)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(denied_stream.status().as_u16(), 401);
    assert!(denied_stream.headers().contains_key("www-authenticate"));

    let allowed = McpConfig {
        enabled: true,
        mode: McpMode::ReadOnly,
        allow_admin_token: true,
        oauth: None,
    };
    let hub = start_mcp(allowed).await;
    let reply = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(1, "ping", None)),
    )
    .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.body["result"], json!({}));
}

fn tool_names(body: &Value) -> Vec<String> {
    body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn scoped_api_credentials_enforce_tier_in_remote_mcp() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let issue = |tier| {
        let store = hub.store().clone();
        async move {
            let (reply, _) = store
                .run_local_admin(
                    protocol::LocalAdminCommand::CredentialIssue { tier, label: None },
                    protocol::now_ms(),
                )
                .await
                .unwrap();
            reply.admin_credential.unwrap().credential
        }
    };
    let readonly = issue(protocol::ApiCredentialTier::Readonly).await;
    let owner = issue(protocol::ApiCredentialTier::Owner).await;

    // Readonly sees only read-only tools even when mcp.mode is full.
    let listed = post_rpc(&hub, &readonly, 1, "tools/list", None).await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    let names = tool_names(&listed.body);
    assert!(names.contains(&"myrlet_list_tasks".to_owned()));
    assert!(!names.contains(&"myrlet_submit_task".to_owned()));
    assert!(!names.contains(&"myrlet_append_task".to_owned()));

    for (id, name, arguments) in [
        (2, "myrlet_submit_task", json!({"title":"T","prompt":"p"})),
        (
            3,
            "myrlet_append_task",
            json!({"task_id":"0000000000000000","message":"x"}),
        ),
    ] {
        let denied = post_rpc(
            &hub,
            &readonly,
            id,
            "tools/call",
            Some(json!({"name": name, "arguments": arguments})),
        )
        .await;
        assert_eq!(denied.status, 200, "{}", denied.body);
        assert!(denied.body.get("error").is_some(), "{}", denied.body);
    }

    // Readonly cannot create events subscriptions; owner may pass the principal check.
    let denied_events = post_rpc(&hub, &readonly, 4, "events/subscribe", None).await;
    assert_eq!(denied_events.status, 200, "{}", denied_events.body);
    assert!(
        denied_events.body.get("error").is_some(),
        "{}",
        denied_events.body
    );
    assert_eq!(
        denied_events.body["error"]["message"],
        "MCP Events are not available to this principal"
    );

    // Owner keeps the full catalog and normal light/full actions.
    let owner_list = post_rpc(&hub, &owner, 5, "tools/list", None).await;
    assert_eq!(owner_list.status, 200, "{}", owner_list.body);
    let owner_names = tool_names(&owner_list.body);
    assert!(owner_names.contains(&"myrlet_submit_task".to_owned()));
    assert!(owner_names.contains(&"myrlet_append_task".to_owned()));
}

#[tokio::test]
async fn mode_enforcement_on_tools_list_and_call() {
    let read_only = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let listed = post_rpc(&read_only, ADMIN, 1, "tools/list", None).await;
    assert_eq!(listed.status, 200);
    let names = tool_names(&listed.body);
    assert!(names.contains(&"myrlet_list_tasks".to_owned()));
    assert!(names.contains(&"myrlet_stats".to_owned()));
    assert!(!names.contains(&"myrlet_append_task".to_owned()));
    assert!(!names.contains(&"myrlet_submit_task".to_owned()));
    for tool in listed.body["result"]["tools"].as_array().unwrap() {
        let annotations = tool["annotations"].as_object().unwrap();
        assert_eq!(annotations["readOnlyHint"], true);
        assert!(annotations.contains_key("destructiveHint"));
        assert!(annotations.contains_key("idempotentHint"));
        assert!(annotations.contains_key("openWorldHint"));
    }
    let disallowed = post_rpc(
        &read_only,
        ADMIN,
        2,
        "tools/call",
        Some(json!({"name": "myrlet_append_task", "arguments": {"task_id": "T", "message": "x"}})),
    )
    .await;
    assert_eq!(disallowed.status, 200);
    assert!(
        disallowed.body.get("error").is_some(),
        "{}",
        disallowed.body
    );
    assert_eq!(disallowed.body["error"]["code"], -32602);
    let stats = post_rpc(
        &read_only,
        ADMIN,
        3,
        "tools/call",
        Some(json!({"name": "myrlet_stats", "arguments": {}})),
    )
    .await;
    assert_eq!(stats.status, 200, "{}", stats.body);
    assert!(stats.body["result"]["content"][0]["text"].is_string());
    assert!(stats.body["result"].get("isError").is_none());

    let light = start_mcp(admin_only(McpMode::LightActions)).await;
    let names = tool_names(&post_rpc(&light, ADMIN, 1, "tools/list", None).await.body);
    for name in [
        "myrlet_answer_message",
        "myrlet_append_task",
        "myrlet_chat_post",
        "myrlet_update_doc",
    ] {
        assert!(names.contains(&name.to_owned()), "missing {name}");
    }
    assert!(!names.contains(&"myrlet_submit_task".to_owned()));
    assert!(!names.contains(&"myrlet_cancel_task".to_owned()));
    let submit_denied = post_rpc(
        &light,
        ADMIN,
        2,
        "tools/call",
        Some(json!({"name": "myrlet_submit_task", "arguments": {"title": "Nope"}})),
    )
    .await;
    assert_eq!(submit_denied.body["error"]["code"], -32602);

    let full = start_mcp(admin_only(McpMode::Full)).await;
    let names = tool_names(&post_rpc(&full, ADMIN, 1, "tools/list", None).await.body);
    for name in [
        "myrlet_submit_task",
        "myrlet_cancel_task",
        "myrlet_close_task",
        "myrlet_retry_task",
    ] {
        assert!(names.contains(&name.to_owned()), "missing {name}");
    }
    let submitted = post_rpc(
        &full,
        ADMIN,
        2,
        "tools/call",
        Some(json!({
            "name": "myrlet_submit_task",
            "arguments": {"title": "Remote MCP task", "prompt": "hello"}
        })),
    )
    .await;
    assert_eq!(submitted.status, 200, "{}", submitted.body);
    assert!(
        submitted.body["result"].get("isError").is_none(),
        "{}",
        submitted.body
    );
    let text = submitted.body["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let receipt: Value = serde_json::from_str(text).unwrap();
    assert_eq!(receipt["status"], "queued");
    let tasks = post_rpc(
        &full,
        ADMIN,
        3,
        "tools/call",
        Some(json!({"name": "myrlet_list_tasks", "arguments": {"limit": 10}})),
    )
    .await;
    let text = tasks.body["result"]["content"][0]["text"].as_str().unwrap();
    let page: Value = serde_json::from_str(text).unwrap();
    assert_eq!(page["totalTasks"], 1);
    assert_eq!(page["tasks"][0]["title"], "Remote MCP task");
}

#[tokio::test]
async fn full_mode_end_to_end_with_oauth_and_docs_and_chat() {
    let idp = mock_idp().await;
    let hub = start_mcp_with_idp(&idp, McpMode::Full).await;
    let bearer = token(&idp, "alice", None);

    let doc = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            1,
            "tools/call",
            Some(json!({"name": "myrlet_update_doc", "arguments": {"doc_id": "hub:memory", "markdown": "hello", "expected_revision": 0}})),
        )),
    )
    .await;
    assert_eq!(doc.status, 200, "{}", doc.body);
    assert!(doc.body["result"].get("isError").is_none(), "{}", doc.body);
    let shown = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({"name": "myrlet_show_doc", "arguments": {"doc_id": "hub:memory"}})),
        )),
    )
    .await;
    let document: Value =
        serde_json::from_str(shown.body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(document["markdown"], "hello");

    let chat = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            3,
            "tools/call",
            Some(json!({"name": "myrlet_chat_post", "arguments": {"space_id": "general", "message": "remote mcp hello"}})),
        )),
    )
    .await;
    assert_eq!(chat.status, 200, "{}", chat.body);
    assert!(
        chat.body["result"].get("isError").is_none(),
        "{}",
        chat.body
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
async fn watch_attention_ends_promptly_when_the_hub_shuts_down() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let request = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(
            1,
            "tools/call",
            Some(json!({
                "name": "myrlet_watch_attention",
                "arguments": {"timeout_seconds": 60},
            })),
        )),
    );
    let shutdown = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        hub.state().begin_shutdown();
    };
    let (reply, ()) = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(request, shutdown)
    })
    .await
    .expect("watch_attention must return instead of waiting out its timeout");
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(reply.body["result"]["isError"], true);
    let text = reply.body["result"]["content"][0]["text"]
        .as_str()
        .expect("tool result text");
    assert!(text.contains("shutting down"), "{text}");
}

#[tokio::test]
async fn owner_brief_tool_is_available_in_every_mode_and_returns_the_cross_space_snapshot() {
    for mode in [McpMode::ReadOnly, McpMode::LightActions, McpMode::Full] {
        let idp = mock_idp().await;
        let hub = start_mcp_with_idp(&idp, mode).await;
        let bearer = token(&idp, "alice", None);

        let space = hub
            .post_admin(
                "/v1/spaces",
                None,
                Some(&json!({"id": "ops", "name": "Operations"}).to_string()),
            )
            .await;
        assert_eq!(space.0, 201, "{}", space.1);
        let (worker_id, credential, mut socket, connection) = hub.enrolled().await;
        let task_id = hub
            .claim_one(&mut socket, &credential, &connection, "brief-task")
            .await;
        let chat = hub
            .request(
                "POST",
                "/v1/spaces/general/messages",
                Some(&credential),
                Some("brief-chat"),
                Some(&json!({"markdown": "need @owner", "fromTaskId": task_id}).to_string()),
            )
            .await;
        assert_eq!(chat.0, 201, "{}", chat.1);
        let decision = hub
            .request(
                "POST",
                "/v1/inbox",
                Some(&credential),
                Some("brief-inbox"),
                Some(
                    &json!({
                        "markdown": "Ship now?",
                        "taskId": task_id,
                        "decision": {"choices": [{"id": "go", "label": "Go"}]}
                    })
                    .to_string(),
                ),
            )
            .await;
        assert_eq!(decision.0, 201, "{}", decision.1);
        let board = hub
            .request(
                "PUT",
                "/v1/documents/space:ops:board",
                Some(ADMIN),
                None,
                Some(&json!({"markdown": "# Board", "expectedRevision": 0}).to_string()),
            )
            .await;
        assert_eq!(board.0, 200, "{}", board.1);

        let listed = post_rpc(&hub, &bearer, 1, "tools/list", None).await;
        assert_eq!(listed.status, 200, "{}", listed.body);
        assert!(
            tool_names(&listed.body).contains(&"myrlet_owner_brief".to_owned()),
            "mode {} must expose myrlet_owner_brief",
            mode.as_str()
        );

        let called = post_rpc(
            &hub,
            &bearer,
            2,
            "tools/call",
            Some(json!({"name": "myrlet_owner_brief", "arguments": {}})),
        )
        .await;
        assert_eq!(called.status, 200, "{}", called.body);
        assert!(
            called.body["result"].get("isError").is_none(),
            "{}",
            called.body
        );
        let brief: Value = serde_json::from_str(
            called.body["result"]["content"][0]["text"]
                .as_str()
                .expect("brief JSON text"),
        )
        .unwrap();
        assert!(brief["generatedAtMs"].as_i64().is_some());
        assert_eq!(brief["tasksTruncated"], false);
        let workers = &brief["workers"]["online"];
        let worker = workers
            .as_array()
            .unwrap()
            .iter()
            .find(|worker| worker["workerId"] == json!(worker_id))
            .expect("online worker in brief");
        assert_eq!(worker["slots"], 1);
        assert_eq!(worker["activeTasks"], 1);
        assert_eq!(worker["availableSlots"], 0);

        let spaces = brief["spaces"].as_array().unwrap();
        let ops = spaces
            .iter()
            .find(|space| space["id"] == "ops")
            .expect("ops space in brief");
        assert_eq!(ops["documents"]["board"]["id"], "space:ops:board");
        assert_eq!(ops["documents"]["board"]["revision"], 1);
        assert!(ops["documents"]["board"]["updatedAtMs"].as_i64().is_some());
        assert_eq!(ops["documents"]["memory"]["id"], "space:ops:memory");
        assert_eq!(ops["documents"]["memory"]["revision"], 0);
        assert!(ops["documents"]["memory"]["updatedAtMs"].is_null());

        let decisions = brief["pendingInboxDecisions"].as_array().unwrap();
        let pending = decisions
            .iter()
            .find(|decision| decision["taskId"] == json!(task_id))
            .expect("pending inbox decision in brief");
        assert_eq!(pending["spaceId"], "general");
        assert_eq!(pending["choices"][0]["id"], "go");
        assert_eq!(pending["markdown"], "Ship now?");

        let mentions = brief["recentOwnerMentions"].as_array().unwrap();
        assert!(mentions.iter().any(|mention| {
            mention["spaceId"] == "general"
                && mention["mentions"] == json!(["owner"])
                && mention["markdown"] == "need @owner"
        }));
    }
}

#[tokio::test]
async fn owner_brief_is_hidden_from_worker_bearers_on_remote_mcp() {
    let hub = start_mcp(McpConfig {
        enabled: true,
        mode: McpMode::Full,
        allow_admin_token: false,
        oauth: None,
    })
    .await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;

    let listed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(1, "tools/list", None)),
    )
    .await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    assert!(!tool_names(&listed.body).contains(&"myrlet_owner_brief".to_owned()));
    let called = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({"name": "myrlet_owner_brief", "arguments": {}})),
        )),
    )
    .await;
    assert_eq!(called.status, 200, "{}", called.body);
    assert_eq!(called.body["error"]["code"], -32602);
}

#[tokio::test]
async fn owner_brief_tool_bounds_inbox_pending_decisions_and_continues_with_cursor() {
    let idp = mock_idp().await;
    let hub = start_mcp_with_idp(&idp, McpMode::ReadOnly).await;
    let bearer = token(&idp, "alice", None);
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "brief-inbox-pages")
        .await;
    for index in 0..25 {
        let created = hub
            .request(
                "POST",
                "/v1/inbox",
                Some(&credential),
                Some(&format!("brief-inbox-{index}")),
                Some(
                    &json!({
                        "markdown": format!("Decision {index}"),
                        "taskId": task_id,
                        "decision": {"choices": [{"id": "go", "label": "Go"}]}
                    })
                    .to_string(),
                ),
            )
            .await;
        assert_eq!(created.0, 201, "{}", created.1);
    }

    let first = post_rpc(
        &hub,
        &bearer,
        1,
        "tools/call",
        Some(json!({"name": "myrlet_owner_brief", "arguments": {}})),
    )
    .await;
    assert_eq!(first.status, 200, "{}", first.body);
    assert!(
        first.body["result"].get("isError").is_none(),
        "{}",
        first.body
    );
    let brief: Value = serde_json::from_str(
        first.body["result"]["content"][0]["text"]
            .as_str()
            .expect("brief JSON text"),
    )
    .unwrap();
    assert_eq!(brief["pendingInboxDecisions"].as_array().unwrap().len(), 20);
    assert_eq!(brief["pendingInboxDecisionsTruncated"], true);
    let cursor = brief["pendingInboxDecisionsNextCursor"]
        .as_str()
        .expect("continuation cursor")
        .to_owned();

    let second = post_rpc(
        &hub,
        &bearer,
        2,
        "tools/call",
        Some(json!({
            "name": "myrlet_owner_brief",
            "arguments": {"inbox_cursor": cursor}
        })),
    )
    .await;
    assert_eq!(second.status, 200, "{}", second.body);
    assert!(
        second.body["result"].get("isError").is_none(),
        "{}",
        second.body
    );
    let rest: Value = serde_json::from_str(
        second.body["result"]["content"][0]["text"]
            .as_str()
            .expect("continued brief JSON text"),
    )
    .unwrap();
    assert_eq!(rest["pendingInboxDecisions"].as_array().unwrap().len(), 5);
    assert_eq!(rest["pendingInboxDecisionsTruncated"], false);
    assert!(rest["pendingInboxDecisionsNextCursor"].is_null());

    let invalid = post_rpc(
        &hub,
        &bearer,
        3,
        "tools/call",
        Some(json!({
            "name": "myrlet_owner_brief",
            "arguments": {"inbox_cursor": "not-a-cursor"}
        })),
    )
    .await;
    assert_eq!(invalid.status, 200, "{}", invalid.body);
    assert_eq!(invalid.body["result"]["isError"], true);
    assert!(invalid.body["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("inbox_cursor"));
}

#[tokio::test]
async fn remote_mcp_advertises_logging_and_events_to_oauth_and_admin_only() {
    let idp = mock_idp().await;
    let hub = start_mcp(oauth_config(&idp.base, None, vec!["alice"], vec![])).await;
    let bearer = token(&idp, "alice", None);
    let initialize = post_rpc(
        &hub,
        &bearer,
        1,
        "initialize",
        Some(json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "events-test", "version": "1"},
        })),
    )
    .await;
    assert_eq!(initialize.status, 200, "{}", initialize.body);
    assert_eq!(
        initialize.body["result"]["capabilities"]["events"],
        json!({})
    );
    assert_eq!(
        initialize.body["result"]["capabilities"]["logging"],
        json!({})
    );
    let listed = post_rpc(&hub, &bearer, 2, "events/list", None).await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    let names: Vec<&str> = listed.body["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|event| event["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "inbox.attention_required",
            "chat.owner_mentioned",
            "task.failed",
            "task.finished",
            "worker.pending_approval",
            "worker.offline",
        ]
    );

    let admin_hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let admin_initialize = post_rpc(&admin_hub, ADMIN, 3, "initialize", None).await;
    assert_eq!(admin_initialize.status, 200, "{}", admin_initialize.body);
    assert_eq!(
        admin_initialize.body["result"]["capabilities"]["events"],
        json!({})
    );
    assert_eq!(
        admin_initialize.body["result"]["capabilities"]["logging"],
        json!({})
    );
    let admin_listed = post_rpc(&admin_hub, ADMIN, 4, "events/list", None).await;
    assert_eq!(admin_listed.status, 200, "{}", admin_listed.body);
    assert_eq!(
        admin_listed.body["result"]["events"]
            .as_array()
            .unwrap()
            .len(),
        6
    );

    let (worker_id, credential) = admin_hub.pair().await;
    admin_hub.approve(&worker_id).await;
    let worker_initialize = post_rpc(&admin_hub, &credential, 5, "initialize", None).await;
    assert_eq!(worker_initialize.status, 200, "{}", worker_initialize.body);
    assert!(
        worker_initialize.body["result"]["capabilities"]
            .get("events")
            .is_none(),
        "{}",
        worker_initialize.body
    );
    assert!(
        worker_initialize.body["result"]["capabilities"]
            .get("logging")
            .is_none(),
        "{}",
        worker_initialize.body
    );
    let worker_logging = post_rpc(
        &admin_hub,
        &credential,
        9,
        "logging/setLevel",
        Some(json!({"level": "warning"})),
    )
    .await;
    assert_eq!(worker_logging.status, 200, "{}", worker_logging.body);
    assert_eq!(
        worker_logging.body["error"]["code"], -32601,
        "{}",
        worker_logging.body
    );
    for (index, method) in ["events/list", "events/subscribe", "events/unsubscribe"]
        .into_iter()
        .enumerate()
    {
        let response = post_rpc(&admin_hub, &credential, 10 + index as u64, method, None).await;
        assert_eq!(response.status, 200, "{method}: {}", response.body);
        assert_eq!(
            response.body["error"]["code"],
            protocol::EVENT_ERROR_FORBIDDEN,
            "{method}: {}",
            response.body
        );
    }
}

#[tokio::test]
async fn events_subscribe_and_unsubscribe_enforce_validation_and_callback_security() {
    let idp = mock_idp().await;
    let hub = start_mcp(oauth_config(&idp.base, None, vec!["alice"], vec![])).await;
    let bearer = token(&idp, "alice", None);
    let secret = format!(
        "whsec_{}",
        base64::engine::general_purpose::STANDARD.encode([7_u8; 32])
    );
    let callback = "https://callback.example.test/hook";
    let subscribe = |name: &str, arguments: Value, url: &str, secret: &str| {
        json!({
            "name": name,
            "arguments": arguments,
            "delivery": { "mode": "webhook", "url": url, "secret": secret },
        })
    };

    let valid = subscribe(
        "inbox.attention_required",
        json!({"space_id": "general"}),
        callback,
        &secret,
    );
    for (field, value, code) in [
        ("cursor", json!("token"), protocol::EVENT_ERROR_UNSUPPORTED),
        ("maxAgeMs", json!(1_000), protocol::EVENT_ERROR_UNSUPPORTED),
        ("ttlMs", json!(-1), -32602),
        ("ttlMs", json!("60000"), -32602),
    ] {
        let mut params = valid.clone();
        params[field] = value;
        let response = post_rpc(&hub, &bearer, 2, "events/subscribe", Some(params)).await;
        assert_eq!(
            response.body["error"]["code"], code,
            "{field}: {}",
            response.body
        );
    }

    let mut missing_secret = valid.clone();
    missing_secret["delivery"]
        .as_object_mut()
        .unwrap()
        .remove("secret");
    let mut bad_secret = valid.clone();
    bad_secret["delivery"]["secret"] = json!("whsec_not-base64");
    let mut bad_mode = valid.clone();
    bad_mode["delivery"]["mode"] = json!("sse");
    for (index, params) in [missing_secret, bad_secret, bad_mode]
        .into_iter()
        .enumerate()
    {
        let response = post_rpc(
            &hub,
            &bearer,
            20 + index as u64,
            "events/subscribe",
            Some(params),
        )
        .await;
        assert_eq!(response.body["error"]["code"], -32602, "{}", response.body);
    }

    let unknown = post_rpc(
        &hub,
        &bearer,
        30,
        "events/subscribe",
        Some(subscribe("not.an.event", json!({}), callback, &secret)),
    )
    .await;
    assert_eq!(
        unknown.body["error"]["code"],
        protocol::EVENT_ERROR_NOT_FOUND,
        "{}",
        unknown.body
    );

    for (url, reason) in [
        ("https://127.0.0.1/hook", "blocked_address"),
        ("https://10.0.0.1/hook", "blocked_address"),
        ("http://callback.example.test/hook", "https_required"),
        (
            "https://callback.example.test/hook#frag",
            "fragment_not_allowed",
        ),
    ] {
        let response = post_rpc(
            &hub,
            &bearer,
            31,
            "events/subscribe",
            Some(subscribe(
                "inbox.attention_required",
                json!({"space_id": "general"}),
                url,
                &secret,
            )),
        )
        .await;
        assert_eq!(
            response.body["error"]["code"],
            protocol::EVENT_ERROR_CALLBACK,
            "{url}: {}",
            response.body
        );
        assert_eq!(
            response.body["error"]["data"]["reason"], reason,
            "{url}: {}",
            response.body
        );
    }

    let listed = post_rpc(
        &hub,
        &bearer,
        41,
        "events/list",
        Some(json!({"cursor": "next"})),
    )
    .await;
    assert_eq!(
        listed.body["error"]["code"],
        protocol::EVENT_ERROR_UNSUPPORTED,
        "{}",
        listed.body
    );

    let unsubscribe = json!({
        "name": "inbox.attention_required",
        "arguments": {"space_id": "general"},
        "delivery": {"mode": "webhook", "url": callback},
    });
    let removed = post_rpc(
        &hub,
        &bearer,
        42,
        "events/unsubscribe",
        Some(unsubscribe.clone()),
    )
    .await;
    assert_eq!(removed.status, 200, "{}", removed.body);
    assert_eq!(
        removed.body["result"],
        json!({}),
        "unsubscribe is idempotent for an absent subscription: {}",
        removed.body
    );

    let missing_target = post_rpc(
        &hub,
        &bearer,
        43,
        "events/unsubscribe",
        Some(json!({
            "name": "inbox.attention_required",
            "arguments": {"space_id": "missing-space"},
            "delivery": {"url": callback},
        })),
    )
    .await;
    assert_eq!(
        missing_target.body["result"],
        json!({}),
        "unsubscribe does not reveal target existence: {}",
        missing_target.body
    );

    let bad_unsubscribe = post_rpc(
        &hub,
        &bearer,
        44,
        "events/unsubscribe",
        Some(json!({
            "name": "inbox.attention_required",
            "arguments": {"space_id": "general"},
            "delivery": {"url": "http://callback.example.test/hook"},
        })),
    )
    .await;
    assert_eq!(
        bad_unsubscribe.body["error"]["code"], -32602,
        "{}",
        bad_unsubscribe.body
    );
}

#[tokio::test]
async fn remote_mcp_rejects_web_cookie_and_malformed_authorization() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let cookie = create_web_cookie(&hub).await;
    assert_eq!(
        hub.request_with_cookie("GET", "/v1/snapshot", &cookie)
            .await
            .0,
        200,
        "the browser session authenticates ordinary Admin API routes"
    );

    // Without a same-origin Origin the cookie-write guard refuses it; with a matching
    // Origin it reaches MCP authentication, which never accepts the Web cookie.
    let without_origin = reqwest::Client::new()
        .post(format!("{}/mcp", hub.base))
        .header("Cookie", &cookie)
        .json(&rpc(1, "ping", None))
        .send()
        .await
        .unwrap();
    let without_origin_status = without_origin.status().as_u16();
    let without_origin_body: Value = without_origin.json().await.unwrap_or(Value::Null);
    assert_eq!(without_origin_status, 403, "{without_origin_body}");
    assert_eq!(without_origin_body["error"], "Forbidden");

    let response = reqwest::Client::new()
        .post(format!("{}/mcp", hub.base))
        .header("Cookie", &cookie)
        .header("Origin", &hub.base)
        .json(&rpc(1, "ping", None))
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    let challenge = response
        .headers()
        .get("www-authenticate")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body: Value = response.json().await.unwrap_or(Value::Null);
    assert_eq!(status, 401, "{body}");
    assert_eq!(challenge.as_deref(), Some("Bearer"));
    assert_eq!(body["error"], "Unauthorized");

    for value in ["Basic abc", "Bearer", "Bearer ", "Bearer two words"] {
        let reply = reqwest::Client::new()
            .post(format!("{}/mcp", hub.base))
            .header("Authorization", value)
            .json(&rpc(2, "ping", None))
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status().as_u16(), 401, "{value}");
        assert!(
            reply.headers().contains_key("www-authenticate"),
            "{value} must carry the discovery challenge"
        );
    }

    assert_eq!(post_rpc(&hub, ADMIN, 3, "ping", None).await.status, 200);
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

#[tokio::test]
async fn remote_mcp_rejects_invalid_jsonrpc_requests_and_oversized_bodies() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;

    let malformed = send_bytes(&hub, "/mcp", Some(ADMIN), b"{not json".to_vec()).await;
    assert_eq!(malformed.status, 400, "{}", malformed.body);
    assert_eq!(malformed.body["error"], "BadRequest");
    assert_eq!(
        post_rpc(&hub, ADMIN, 1, "ping", None).await.status,
        200,
        "the Hub remains usable after malformed JSON"
    );

    let too_large = send_bytes(
        &hub,
        "/mcp",
        Some(ADMIN),
        vec![b'x'; protocol::MAX_REQUEST_BODY_BYTES + 1],
    )
    .await;
    assert_eq!(too_large.status, 413, "{}", too_large.body);
    assert_eq!(too_large.body["error"], "PayloadTooLarge");

    let empty_batch = send(&hub, "POST", "/mcp", Some(ADMIN), Some(json!([]))).await;
    assert_eq!(empty_batch.status, 200, "{}", empty_batch.body);
    assert_eq!(empty_batch.body["error"]["code"], -32600);
    assert!(empty_batch.body["id"].is_null());

    let mixed_batch = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(json!([
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            rpc(2, "ping", None),
        ])),
    )
    .await;
    assert_eq!(mixed_batch.status, 200, "{}", mixed_batch.body);
    let responses = mixed_batch.body.as_array().expect("batch response array");
    assert_eq!(responses.len(), 1, "{}", mixed_batch.body);
    assert_eq!(responses[0]["id"], 2);
    assert_eq!(responses[0]["result"], json!({}));

    for (label, id) in [
        ("null", Value::Null),
        ("fractional", json!(1.5)),
        ("boolean", json!(true)),
        ("object", json!({"id": 1})),
    ] {
        let reply = send(
            &hub,
            "POST",
            "/mcp",
            Some(ADMIN),
            Some(json!({"jsonrpc": "2.0", "id": id, "method": "ping"})),
        )
        .await;
        assert_eq!(reply.status, 200, "{label}: {}", reply.body);
        assert_eq!(
            reply.body["error"]["code"], -32600,
            "{label}: {}",
            reply.body
        );
        assert!(reply.body["id"].is_null(), "{label}: {}", reply.body);
    }
    for id in [json!("string-id"), json!(42)] {
        let reply = send(
            &hub,
            "POST",
            "/mcp",
            Some(ADMIN),
            Some(json!({"jsonrpc": "2.0", "id": id, "method": "ping"})),
        )
        .await;
        assert_eq!(reply.status, 200, "{id}: {}", reply.body);
        assert_eq!(reply.body["id"], id);
        assert_eq!(reply.body["result"], json!({}));
    }

    let unknown = post_rpc(&hub, ADMIN, 10, "unknown/method", None).await;
    assert_eq!(unknown.body["error"]["code"], -32601, "{}", unknown.body);

    let missing_method = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(json!({"jsonrpc": "2.0", "id": 11})),
    )
    .await;
    assert_eq!(missing_method.body["error"]["code"], -32600);
    assert_eq!(missing_method.body["id"], 11);

    let wrong_version = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(json!({"jsonrpc": "1.0", "id": 12, "method": "ping"})),
    )
    .await;
    assert_eq!(wrong_version.body["error"]["code"], -32600);
    assert_eq!(wrong_version.body["id"], 12);

    let bad_initialize =
        post_rpc(&hub, ADMIN, 13, "initialize", Some(json!("not-an-object"))).await;
    assert_eq!(bad_initialize.body["error"]["code"], -32602);

    for params in [
        json!("not-an-object"),
        json!({"arguments": {}}),
        json!({"name": "myrlet_stats", "arguments": []}),
    ] {
        let reply = post_rpc(&hub, ADMIN, 14, "tools/call", Some(params.clone())).await;
        assert_eq!(
            reply.body["error"]["code"], -32602,
            "{params}: {}",
            reply.body
        );
    }

    hub.state().begin_shutdown();
    let shutting_down = post_rpc(&hub, ADMIN, 15, "ping", None).await;
    assert_eq!(shutting_down.status, 503, "{}", shutting_down.body);
}

#[tokio::test]
async fn worker_mcp_rejects_revoked_credential_and_pending_worker_claim() {
    let hub = start_mcp(McpConfig {
        enabled: true,
        mode: McpMode::Full,
        allow_admin_token: false,
        oauth: None,
    })
    .await;
    let (worker_id, credential) = hub.pair().await;
    let task_id = queued_task(&hub, "pending-mcp", "Pending MCP").await;

    let listed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(1, "tools/list", None)),
    )
    .await;
    assert_eq!(listed.status, 200, "{}", listed.body);

    let claim = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({"name": "myrlet_claim_task", "arguments": {}})),
        )),
    )
    .await;
    assert_eq!(claim.status, 200, "{}", claim.body);
    assert_eq!(claim.body["result"]["isError"], true, "{}", claim.body);
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "queued");

    hub.approve(&worker_id).await;
    assert_eq!(
        hub.post_admin(&format!("/v1/workers/{worker_id}/revoke"), None, None)
            .await
            .0,
        204
    );
    let revoked = send(
        &hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(3, "tools/list", None)),
    )
    .await;
    assert_eq!(revoked.status, 401, "{}", revoked.body);
    assert!(revoked.headers.contains_key("www-authenticate"));
}

async fn open_mcp_sse(hub: &Hub, bearer: &str) -> common::SseStream {
    let response = reqwest::Client::new()
        .get(format!("{}/mcp", hub.base))
        .bearer_auth(bearer)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200, "MCP SSE open rejected");
    common::SseStream::from_response(response)
}

#[tokio::test]
async fn get_mcp_authorizes_oauth_and_opted_in_admin_only() {
    let idp = mock_idp().await;
    let mut config = oauth_config(&idp.base, None, vec!["alice"], vec![]);
    config.allow_admin_token = true;
    let hub = start_mcp(config).await;
    let good = token(&idp, "alice", None);

    for bearer in [&good, &ADMIN.to_owned()] {
        let response = reqwest::Client::new()
            .get(format!("{}/mcp", hub.base))
            .bearer_auth(bearer)
            .header("Accept", "text/event-stream")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 200);
        let content_type = response
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(
            content_type.starts_with("text/event-stream"),
            "{content_type}"
        );
    }

    let (worker_id, credential) = hub.pair().await;
    let denied = reqwest::Client::new()
        .get(format!("{}/mcp", hub.base))
        .bearer_auth(&credential)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status().as_u16(), 403);

    // A Worker bearer is rejected with 403 even while it owns a live WSS connection.
    let (_socket, _connection) = hub.connect(&worker_id, &credential).await;
    let denied_with_connection = reqwest::Client::new()
        .get(format!("{}/mcp", hub.base))
        .bearer_auth(&credential)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(denied_with_connection.status().as_u16(), 403);
}

#[tokio::test]
async fn get_mcp_streams_standard_notification_frames() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let mut stream = open_mcp_sse(&hub, ADMIN).await;
    let (worker_id, _credential) = hub.pair().await;
    let frame = stream
        .next(Duration::from_secs(5))
        .await
        .expect("a live notification frame")
        .expect("the stream stays open");
    assert_eq!(frame["jsonrpc"], "2.0");
    assert_eq!(frame["method"], "notifications/message");
    assert_eq!(frame["params"]["level"], "info");
    assert_eq!(frame["params"]["logger"], "myrlet");
    let data = &frame["params"]["data"];
    assert_eq!(data["name"], "worker.pending_approval");
    assert!(data["eventId"].as_str().unwrap().starts_with("evt_"));
    assert!(data["timestamp"].is_string());
    assert_eq!(data["data"]["worker_id"], worker_id);
    assert!(data.get("resyncRequired").is_none());
}

#[tokio::test]
async fn revoking_admin_credential_closes_mcp_stream() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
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
    let issued = reply.admin_credential.expect("issued credential");
    let mut stream = open_mcp_sse(&hub, &issued.credential).await;

    // Prove the stream is delivering before revoking its credential.
    let (worker_id, _credential) = hub.pair().await;
    let frame = stream
        .next(Duration::from_secs(5))
        .await
        .expect("a live frame before revocation")
        .expect("the stream stays open");
    assert_eq!(frame["params"]["data"]["data"]["worker_id"], worker_id);

    let revoked = hub
        .delete_admin(&format!("/v1/admin/credentials/{}", issued.credential_id))
        .await;
    assert_eq!(revoked.0, 204, "{}", revoked.1);
    let frames = common::collect_until_end(&mut stream, Duration::from_secs(5)).await;
    assert!(
        frames.is_empty(),
        "a revoked stream must close without delivering later frames: {frames:?}"
    );
}

#[tokio::test]
async fn watch_attention_paginates_bursts_beyond_one_page_without_loss() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let (_worker_id, credential, mut socket, connection) = hub.enrolled().await;
    let task_id = hub
        .claim_one(&mut socket, &credential, &connection, "attention-burst")
        .await;

    let call_watch = |space: Option<&'static str>| {
        let base = hub.base.clone();
        async move {
            let mut arguments = json!({"timeout_seconds": 20});
            if let Some(space) = space {
                arguments["space_id"] = json!(space);
            }
            reqwest::Client::new()
                .post(format!("{base}/mcp"))
                .bearer_auth(ADMIN)
                .json(&rpc(
                    1,
                    "tools/call",
                    Some(json!({"name": "myrlet_watch_attention", "arguments": arguments})),
                ))
                .send()
                .await
                .unwrap()
        }
    };

    // Inbox burst beyond one 50-message page.
    let watch = call_watch(None);
    let burst = async {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let mut ids = Vec::new();
        for index in 0..60 {
            let (status, body) = hub
                .request(
                    "POST",
                    "/v1/inbox",
                    Some(&credential),
                    Some(&format!("burst-inbox-{index}")),
                    Some(
                        &json!({
                            "markdown": format!("Inbox burst {index}"),
                            "taskId": task_id
                        })
                        .to_string(),
                    ),
                )
                .await;
            assert_eq!(status, 201, "{body}");
            ids.push(body["id"].as_str().unwrap().to_owned());
        }
        ids
    };
    let (reply, expected_ids) = tokio::join!(watch, burst);
    assert_eq!(reply.status().as_u16(), 200);
    let body: Value = reply.json().await.unwrap();
    assert!(body["result"].get("isError").is_none(), "{body}");
    let decision: Value = serde_json::from_str(
        body["result"]["content"][0]["text"]
            .as_str()
            .expect("decision JSON"),
    )
    .unwrap();
    assert_eq!(decision["outcome"], "attention");
    let messages = decision["messages"].as_array().expect("messages array");
    assert_eq!(
        messages.len(),
        expected_ids.len(),
        "missing inbox burst: {decision}"
    );
    let received: std::collections::HashSet<&str> = messages
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    for id in &expected_ids {
        assert!(received.contains(id.as_str()), "missing inbox message {id}");
    }

    // Space Chat mention burst beyond one 50-message page.
    let watch = call_watch(Some("general"));
    let burst = async {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let mut ids = Vec::new();
        for index in 0..60 {
            let (status, body) = hub
                .request(
                    "POST",
                    "/v1/spaces/general/messages",
                    Some(&credential),
                    Some(&format!("burst-chat-{index}")),
                    Some(
                        &json!({
                            "markdown": format!("Chat burst @owner {index}"),
                            "fromTaskId": task_id
                        })
                        .to_string(),
                    ),
                )
                .await;
            assert_eq!(status, 201, "{body}");
            ids.push(body["id"].as_str().unwrap().to_owned());
        }
        ids
    };
    let (reply, expected_ids) = tokio::join!(watch, burst);
    assert_eq!(reply.status().as_u16(), 200);
    let body: Value = reply.json().await.unwrap();
    assert!(body["result"].get("isError").is_none(), "{body}");
    let decision: Value = serde_json::from_str(
        body["result"]["content"][0]["text"]
            .as_str()
            .expect("decision JSON"),
    )
    .unwrap();
    assert_eq!(decision["outcome"], "attention");
    let mentions = decision["chatMentions"]
        .as_array()
        .expect("chatMentions array");
    assert_eq!(
        mentions.len(),
        expected_ids.len(),
        "missing chat burst: {decision}"
    );
    let received: std::collections::HashSet<&str> = mentions
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    for id in &expected_ids {
        assert!(received.contains(id.as_str()), "missing chat message {id}");
    }
}

#[tokio::test]
async fn runtime_settings_update_mcp_mode_admin_token_and_allowlist_without_restart() {
    let idp = mock_idp().await;
    let mut config = oauth_config(&idp.base, None, vec!["alice"], vec![]);
    config.allow_admin_token = true;
    let hub = start_mcp(config).await;
    let alice = token(&idp, "alice", None);
    let bob = token(&idp, "bob", None);

    let listed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&alice),
        Some(rpc(1, "tools/list", None)),
    )
    .await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    assert!(!tool_names(&listed.body).contains(&"myrlet_submit_task".to_owned()));

    // A runtime mode override applies to the very next request without a restart.
    let patched = hub
        .patch_admin("/v1/settings/runtime", Some(r#"{"mcpMode":"full"}"#))
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    let listed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&alice),
        Some(rpc(2, "tools/list", None)),
    )
    .await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    assert!(tool_names(&listed.body).contains(&"myrlet_submit_task".to_owned()));

    // Disabling the Admin bearer gate takes effect immediately.
    let patched = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"mcpAllowAdminToken":false}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    let denied = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(3, "ping", None)),
    )
    .await;
    assert_eq!(denied.status, 401, "{}", denied.body);

    // Replacing the OAuth allowlist takes effect immediately for both old and new subjects.
    let patched = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"mcpOAuthAllowedSubjects":["bob"]}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&alice),
            Some(rpc(4, "ping", None))
        )
        .await
        .status,
        401
    );
    assert_eq!(
        send(&hub, "POST", "/mcp", Some(&bob), Some(rpc(5, "ping", None)))
            .await
            .status,
        200
    );

    // Fail-closed: OAuth is configured, so clearing both allowlists is refused and the
    // current allowlist stays in force.
    let rejected = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"mcpOAuthAllowedSubjects":[],"mcpOAuthAllowedEmails":[]}"#),
        )
        .await;
    assert_eq!(rejected.0, 400, "{}", rejected.1);
    assert_eq!(rejected.1["error"], "InvalidInput");
    assert_eq!(
        send(&hub, "POST", "/mcp", Some(&bob), Some(rpc(6, "ping", None)))
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn runtime_settings_change_closes_mcp_sse_streams_that_lose_authority() {
    let idp = mock_idp().await;
    let mut config = oauth_config(&idp.base, None, vec!["alice"], vec![]);
    config.allow_admin_token = true;
    let hub = start_mcp(config).await;
    let alice = token(&idp, "alice", None);

    let mut admin_stream = open_mcp_sse(&hub, ADMIN).await;
    let mut oauth_stream = open_mcp_sse(&hub, &alice).await;
    let (worker_id, _credential) = hub.pair().await;
    let frame = admin_stream
        .next(Duration::from_secs(5))
        .await
        .expect("admin stream live frame")
        .expect("admin stream stays open");
    assert_eq!(frame["params"]["data"]["data"]["worker_id"], worker_id);
    let frame = oauth_stream
        .next(Duration::from_secs(5))
        .await
        .expect("oauth stream live frame")
        .expect("oauth stream stays open");
    assert_eq!(frame["params"]["data"]["data"]["worker_id"], worker_id);

    // Removing the OAuth subject and disabling the Admin bearer are both authority changes
    // published on the shared settings invalidation; each affected stream closes promptly.
    let patched = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"mcpAllowAdminToken":false,"mcpOAuthAllowedSubjects":["bob"]}"#),
        )
        .await;
    assert_eq!(patched.0, 200, "{}", patched.1);
    let admin_frames = common::collect_until_end(&mut admin_stream, Duration::from_secs(5)).await;
    assert!(admin_frames.is_empty(), "{admin_frames:?}");
    let oauth_frames = common::collect_until_end(&mut oauth_stream, Duration::from_secs(5)).await;
    assert!(oauth_frames.is_empty(), "{oauth_frames:?}");
}

#[tokio::test]
async fn remote_mcp_handles_logging_set_level_and_validates_params() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let valid = post_rpc(
        &hub,
        ADMIN,
        1,
        "logging/setLevel",
        Some(json!({"level": "warning"})),
    )
    .await;
    assert_eq!(valid.status, 200, "{}", valid.body);
    assert_eq!(valid.body["result"], json!({}));

    for (id, params) in [
        (2, json!({})),
        (3, json!({"level": "verbose"})),
        (4, json!({"level": 1})),
    ] {
        let invalid = post_rpc(&hub, ADMIN, id, "logging/setLevel", Some(params)).await;
        assert_eq!(invalid.status, 200, "{}", invalid.body);
        assert_eq!(invalid.body["error"]["code"], -32602, "{}", invalid.body);
    }
    let missing = post_rpc(&hub, ADMIN, 5, "logging/setLevel", None).await;
    assert_eq!(missing.body["error"]["code"], -32602, "{}", missing.body);
}

#[tokio::test]
async fn remote_mcp_limits_batches_before_dispatch_and_preserves_notification_only_status() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let mut rows = vec![
        json!({"jsonrpc":"2.0", "method":"notifications/initialized"});
        protocol::MCP_MAX_BATCH_ITEMS + 1
    ];
    let accepted = send(
        &hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(Value::Array(rows.clone())),
    )
    .await;
    assert_eq!(accepted.status, 202);
    assert!(accepted.body.is_null());
    rows[0] = rpc(
        1,
        "tools/call",
        Some(
            json!({"name":"myrlet_submit_task", "arguments":{"title":"must not submit", "prompt":"no"}}),
        ),
    );
    rows[1] = rpc(2, "tools/list", None);
    let rejected = send(&hub, "POST", "/mcp", Some(ADMIN), Some(Value::Array(rows))).await;
    assert_eq!(rejected.body.as_array().unwrap().len(), 2);
    assert_eq!(rejected.body[0]["id"], 1);
    assert_eq!(rejected.body[1]["id"], 2);
    assert_eq!(rejected.body[0]["error"]["code"], -32600);
    let list = post_rpc(
        &hub,
        ADMIN,
        3,
        "tools/call",
        Some(json!({"name":"myrlet_list_tasks"})),
    )
    .await;
    let page: Value =
        serde_json::from_str(list.body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(page["totalTasks"], 0);
}

#[tokio::test]
async fn remote_mcp_response_budget_retains_the_first_write_and_skips_the_next() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
    let update = |id, revision, markdown: &str| {
        rpc(
            id,
            "tools/call",
            Some(json!({
                "name":"myrlet_update_doc", "arguments":{"doc_id":"hub:memory", "markdown": markdown, "expected_revision":revision}
            })),
        )
    };
    let show = |id| {
        rpc(
            id,
            "tools/call",
            Some(json!({"name":"myrlet_show_doc", "arguments":{"doc_id":"hub:memory"}})),
        )
    };
    let mut calls = vec![update(1, 0, &"\\".repeat(protocol::MAX_DOCUMENT_BYTES))];
    calls.extend((2..31).map(show));
    calls.push(update(31, 1, "must not run"));
    let reply = send(&hub, "POST", "/mcp", Some(ADMIN), Some(Value::Array(calls))).await;
    assert_eq!(reply.status, 200);
    assert!(serde_json::to_vec(&reply.body).unwrap().len() <= protocol::MCP_MAX_RESPONSE_BYTES);
    let responses = reply.body.as_array().unwrap();
    assert_eq!(responses.len(), 31);
    let revision = |response: &Value| {
        let doc: Value =
            serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        doc["revision"].as_u64().unwrap()
    };
    assert_eq!(revision(&responses[0]), 1);
    assert_eq!(responses[30]["id"], 31);
    assert_eq!(
        responses[30]["error"]["code"],
        protocol::MCP_LIMIT_ERROR_CODE
    );
    let current = send(&hub, "POST", "/mcp", Some(ADMIN), Some(show(32))).await;
    assert_eq!(revision(&current.body), 1);
}

fn tool_text(body: &Value) -> Value {
    assert!(body.get("error").is_none(), "{body}");
    assert!(body["result"].get("isError").is_none(), "{body}");
    serde_json::from_str(body["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn admin_bearer_mcp_idempotency_uses_the_credential_id() {
    let hub = start_mcp(admin_only(McpMode::Full)).await;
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
    let other = reply.admin_credential.unwrap().credential;
    let params = json!({
        "name": "myrlet_submit_task",
        "arguments": {
            "title": "scoped",
            "prompt": "p",
            "idempotency_key": "mcp-key"
        }
    });
    let first = post_rpc(&hub, ADMIN, 1, "tools/call", Some(params.clone())).await;
    assert_eq!(first.status, 200, "{}", first.body);
    let first_task = tool_text(&first.body);
    let replay = post_rpc(&hub, ADMIN, 2, "tools/call", Some(params.clone())).await;
    let replay_task = tool_text(&replay.body);
    assert_eq!(replay_task["id"], first_task["id"]);
    let second = post_rpc(&hub, &other, 3, "tools/call", Some(params)).await;
    let second_task = tool_text(&second.body);
    assert_ne!(second_task["id"], first_task["id"]);
}
