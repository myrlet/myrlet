//! Remote MCP transport, authentication, tools and event streams.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hub::{McpConfig, McpOAuthConfig};
use protocol::{ApiCredentialTier, McpMode};
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};

use crate::common::{self, *};
use crate::inbox::{create_message, worker_with_claimed_task};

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
    token_with_expiry(idp, subject, email, now_secs() + 300)
}

fn token_with_expiry(
    idp: &MockIdp,
    subject: &str,
    email: Option<&str>,
    expires_at_secs: u64,
) -> String {
    let mut claims = json!({
        "iss": idp.base,
        "exp": expires_at_secs,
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

impl Reply {
    #[track_caller]
    fn assert_status(&self, expected: u16) {
        assert_eq!(self.status, expected, "{}", self.body);
    }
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
    read_reply(request).await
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

async fn start_mcp_with_idp(idp: &MockIdp, mode: McpMode) -> Hub {
    let mut config = oauth_config(&idp.base, None, vec!["alice"], vec![]);
    config.mode = mode;
    start_mcp(config).await
}

fn tool_names(body: &Value) -> Vec<String> {
    body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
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

async fn read_reply(request: reqwest::RequestBuilder) -> Reply {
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

async fn issue_credential(
    hub: &Hub,
    tier: ApiCredentialTier,
) -> protocol::IssueAdminCredentialResponse {
    let (reply, _) = hub
        .store()
        .run_local_admin(
            protocol::LocalAdminCommand::CredentialIssue { tier, label: None },
            protocol::now_ms(),
        )
        .await
        .unwrap();
    reply.admin_credential.expect("issued credential")
}

mod auth;
mod events;
mod oauth;
mod rpc;
mod settings;
mod tools;
mod validation;
