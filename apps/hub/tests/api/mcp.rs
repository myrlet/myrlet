#![allow(unused_imports)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::State;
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

async fn start_mcp_with_idp(idp: &MockIdp, mode: McpMode) -> Hub {
    let mut config = oauth_config(&idp.base, None, vec!["alice"], vec![]);
    config.mode = mode;
    start_mcp(config).await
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

    let get = send(&hub, "GET", "/mcp", None, None).await;
    assert_eq!(get.status, 405);
    assert_eq!(get.headers.get("allow").unwrap(), "POST");
    let delete = send(&hub, "DELETE", "/mcp", None, None).await;
    assert_eq!(delete.status, 405);
    assert_eq!(delete.headers.get("allow").unwrap(), "POST");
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
async fn mode_enforcement_on_tools_list_and_call() {
    let admin_only = |mode| McpConfig {
        enabled: true,
        mode,
        allow_admin_token: true,
        oauth: None,
    };

    let read_only = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let listed = send(
        &read_only,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(1, "tools/list", None)),
    )
    .await;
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
    let disallowed = send(
        &read_only,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({"name": "myrlet_append_task", "arguments": {"task_id": "T", "message": "x"}})),
        )),
    )
    .await;
    assert_eq!(disallowed.status, 200);
    assert!(
        disallowed.body.get("error").is_some(),
        "{}",
        disallowed.body
    );
    assert_eq!(disallowed.body["error"]["code"], -32602);
    let stats = send(
        &read_only,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(
            3,
            "tools/call",
            Some(json!({"name": "myrlet_stats", "arguments": {}})),
        )),
    )
    .await;
    assert_eq!(stats.status, 200, "{}", stats.body);
    assert!(stats.body["result"]["content"][0]["text"].is_string());
    assert!(stats.body["result"].get("isError").is_none());

    let light = start_mcp(admin_only(McpMode::LightActions)).await;
    let names = tool_names(
        &send(
            &light,
            "POST",
            "/mcp",
            Some(ADMIN),
            Some(rpc(1, "tools/list", None)),
        )
        .await
        .body,
    );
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
    let submit_denied = send(
        &light,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({"name": "myrlet_submit_task", "arguments": {"title": "Nope"}})),
        )),
    )
    .await;
    assert_eq!(submit_denied.body["error"]["code"], -32602);

    let full = start_mcp(admin_only(McpMode::Full)).await;
    let names = tool_names(
        &send(
            &full,
            "POST",
            "/mcp",
            Some(ADMIN),
            Some(rpc(1, "tools/list", None)),
        )
        .await
        .body,
    );
    for name in [
        "myrlet_submit_task",
        "myrlet_cancel_task",
        "myrlet_close_task",
        "myrlet_retry_task",
    ] {
        assert!(names.contains(&name.to_owned()), "missing {name}");
    }
    let submitted = send(
        &full,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({"name": "myrlet_submit_task", "arguments": {"title": "Remote MCP task", "prompt": "hello"}})),
        )),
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
    let tasks = send(
        &full,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(
            3,
            "tools/call",
            Some(json!({"name": "myrlet_list_tasks", "arguments": {"limit": 10}})),
        )),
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

    let searched = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            9,
            "tools/call",
            Some(json!({"name": "myrlet_search", "arguments": {"query": "hello"}})),
        )),
    )
    .await;
    assert_eq!(searched.status, 200, "{}", searched.body);
    assert!(
        searched.body["result"].get("isError").is_none(),
        "{}",
        searched.body
    );
    let hits: Value = serde_json::from_str(
        searched.body["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert!(hits["results"]
        .as_array()
        .unwrap()
        .iter()
        .any(|hit| hit["kind"] == "doc" && hit["id"] == "hub:memory"));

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
    let hub = start_mcp(McpConfig {
        enabled: true,
        mode: McpMode::ReadOnly,
        allow_admin_token: true,
        oauth: None,
    })
    .await;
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
async fn oauth_concurrent_invalid_tokens_reuse_a_newer_cached_jwks() {
    let old_idp = mock_idp().await;
    let new_idp = mock_idp().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let second_started = Arc::new(tokio::sync::Notify::new());
    let release_second = Arc::new(tokio::sync::Notify::new());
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
                            "jwks_uri": format!("{base}/jwks.json"),
                        }))
                    }
                }
            }),
        )
        .route(
            "/jwks.json",
            get({
                let old_jwks = old_idp.jwks.clone();
                let new_jwks = new_idp.jwks.clone();
                let calls = Arc::clone(&calls);
                let second_started = Arc::clone(&second_started);
                let release_second = Arc::clone(&release_second);
                move || {
                    let old_jwks = old_jwks.clone();
                    let new_jwks = new_jwks.clone();
                    let calls = Arc::clone(&calls);
                    let second_started = Arc::clone(&second_started);
                    let release_second = Arc::clone(&release_second);
                    async move {
                        let call = calls.fetch_add(1, Ordering::SeqCst);
                        if call == 0 {
                            Json(old_jwks)
                        } else {
                            if call == 1 {
                                second_started.notify_one();
                                release_second.notified().await;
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
    let hub = start_mcp(oauth_config(&base, None, vec!["alice"], vec![])).await;
    let header = json!({"alg": "ES256", "kid": "test-key", "typ": "JWT"});
    let claims = || {
        json!({
            "iss": base.clone(),
            "exp": now_secs() + 300,
            "aud": "myrlet-mcp",
            "sub": "alice",
        })
    };
    let old_token = sign(&old_idp, header.clone(), claims());
    let new_token = sign(&new_idp, header, claims());

    assert_eq!(
        send(
            &hub,
            "POST",
            "/mcp",
            Some(&old_token),
            Some(rpc(1, "ping", None))
        )
        .await
        .status,
        200
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    tokio::time::sleep(Duration::from_millis(1_100)).await;

    let (reply_a, reply_b) = tokio::time::timeout(Duration::from_secs(5), async {
        let request_a = send(
            &hub,
            "POST",
            "/mcp",
            Some(&new_token),
            Some(rpc(2, "ping", None)),
        );
        let control = async {
            second_started.notified().await;
            let request_b = send(
                &hub,
                "POST",
                "/mcp",
                Some(&new_token),
                Some(rpc(3, "ping", None)),
            );
            let release = async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                release_second.notify_one();
            };
            let (reply_b, ()) = tokio::join!(request_b, release);
            reply_b
        };
        tokio::join!(request_a, control)
    })
    .await
    .expect("concurrent refresh completes");
    assert_eq!(reply_a.status, 200, "{}", reply_a.body);
    assert_eq!(reply_b.status, 200, "{}", reply_b.body);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "both requests share one outbound JWKS refresh"
    );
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

        let listed = send(
            &hub,
            "POST",
            "/mcp",
            Some(&bearer),
            Some(rpc(1, "tools/list", None)),
        )
        .await;
        assert_eq!(listed.status, 200, "{}", listed.body);
        assert!(
            tool_names(&listed.body).contains(&"myrlet_owner_brief".to_owned()),
            "mode {} must expose myrlet_owner_brief",
            mode.as_str()
        );

        let called = send(
            &hub,
            "POST",
            "/mcp",
            Some(&bearer),
            Some(rpc(
                2,
                "tools/call",
                Some(json!({"name": "myrlet_owner_brief", "arguments": {}})),
            )),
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

    let first = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            1,
            "tools/call",
            Some(json!({"name": "myrlet_owner_brief", "arguments": {}})),
        )),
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

    let second = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            2,
            "tools/call",
            Some(json!({
                "name": "myrlet_owner_brief",
                "arguments": {"inbox_cursor": cursor}
            })),
        )),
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

    let invalid = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            3,
            "tools/call",
            Some(json!({
                "name": "myrlet_owner_brief",
                "arguments": {"inbox_cursor": "not-a-cursor"}
            })),
        )),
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
async fn remote_mcp_advertises_events_to_oauth_and_admin_only() {
    let idp = mock_idp().await;
    let hub = start_mcp(oauth_config(&idp.base, None, vec!["alice"], vec![])).await;
    let bearer = token(&idp, "alice", None);
    let initialize = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            1,
            "initialize",
            Some(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "events-test", "version": "1"},
            })),
        )),
    )
    .await;
    assert_eq!(initialize.status, 200, "{}", initialize.body);
    assert_eq!(
        initialize.body["result"]["capabilities"]["events"],
        json!({})
    );
    let listed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(2, "events/list", None)),
    )
    .await;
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
        ]
    );
    assert!(!names.contains(&"worker.offline"));

    let admin_hub = start_mcp(McpConfig {
        enabled: true,
        mode: McpMode::ReadOnly,
        allow_admin_token: true,
        oauth: None,
    })
    .await;
    let admin_initialize = send(
        &admin_hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(3, "initialize", None)),
    )
    .await;
    assert_eq!(admin_initialize.status, 200, "{}", admin_initialize.body);
    assert_eq!(
        admin_initialize.body["result"]["capabilities"]["events"],
        json!({})
    );
    let admin_listed = send(
        &admin_hub,
        "POST",
        "/mcp",
        Some(ADMIN),
        Some(rpc(4, "events/list", None)),
    )
    .await;
    assert_eq!(admin_listed.status, 200, "{}", admin_listed.body);
    assert_eq!(
        admin_listed.body["result"]["events"]
            .as_array()
            .unwrap()
            .len(),
        5
    );

    let (worker_id, credential) = admin_hub.pair().await;
    admin_hub.approve(&worker_id).await;
    let worker_initialize = send(
        &admin_hub,
        "POST",
        "/mcp",
        Some(&credential),
        Some(rpc(5, "initialize", None)),
    )
    .await;
    assert_eq!(worker_initialize.status, 200, "{}", worker_initialize.body);
    assert!(
        worker_initialize.body["result"]["capabilities"]
            .get("events")
            .is_none(),
        "{}",
        worker_initialize.body
    );
    for (index, method) in ["events/list", "events/subscribe", "events/unsubscribe"]
        .into_iter()
        .enumerate()
    {
        let response = send(
            &admin_hub,
            "POST",
            "/mcp",
            Some(&credential),
            Some(rpc(10 + index as u64, method, None)),
        )
        .await;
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

    let unsupported = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            1,
            "events/subscribe",
            Some(subscribe("worker.offline", json!({}), callback, &secret)),
        )),
    )
    .await;
    assert_eq!(
        unsupported.body["error"]["code"],
        protocol::EVENT_ERROR_UNSUPPORTED,
        "{}",
        unsupported.body
    );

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
        let response = send(
            &hub,
            "POST",
            "/mcp",
            Some(&bearer),
            Some(rpc(2, "events/subscribe", Some(params))),
        )
        .await;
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
        let response = send(
            &hub,
            "POST",
            "/mcp",
            Some(&bearer),
            Some(rpc(20 + index as u64, "events/subscribe", Some(params))),
        )
        .await;
        assert_eq!(response.body["error"]["code"], -32602, "{}", response.body);
    }

    let unknown = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            30,
            "events/subscribe",
            Some(subscribe("not.an.event", json!({}), callback, &secret)),
        )),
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
        let response = send(
            &hub,
            "POST",
            "/mcp",
            Some(&bearer),
            Some(rpc(
                31,
                "events/subscribe",
                Some(subscribe(
                    "inbox.attention_required",
                    json!({"space_id": "general"}),
                    url,
                    &secret,
                )),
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

    let listed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(41, "events/list", Some(json!({"cursor": "next"})))),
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
    let removed = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(42, "events/unsubscribe", Some(unsubscribe.clone()))),
    )
    .await;
    assert_eq!(removed.status, 200, "{}", removed.body);
    assert_eq!(
        removed.body["result"],
        json!({}),
        "unsubscribe is idempotent for an absent subscription: {}",
        removed.body
    );

    let missing_target = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            43,
            "events/unsubscribe",
            Some(json!({
                "name": "inbox.attention_required",
                "arguments": {"space_id": "missing-space"},
                "delivery": {"url": callback},
            })),
        )),
    )
    .await;
    assert_eq!(
        missing_target.body["result"],
        json!({}),
        "unsubscribe does not reveal target existence: {}",
        missing_target.body
    );

    let bad_unsubscribe = send(
        &hub,
        "POST",
        "/mcp",
        Some(&bearer),
        Some(rpc(
            44,
            "events/unsubscribe",
            Some(json!({
                "name": "inbox.attention_required",
                "arguments": {"space_id": "general"},
                "delivery": {"url": "http://callback.example.test/hook"},
            })),
        )),
    )
    .await;
    assert_eq!(
        bad_unsubscribe.body["error"]["code"], -32602,
        "{}",
        bad_unsubscribe.body
    );
}
