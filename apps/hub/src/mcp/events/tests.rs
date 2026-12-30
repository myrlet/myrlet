//! Focused tests for Remote MCP Events: callback verification, subscription validation,
//! unified Standard Webhooks dynamic delivery, retries, suppression, and receipts.

mod delivery;
mod retries;
mod subscriptions;
mod verification;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use protocol::{
    format_rfc3339_utc, now_ms, subscription_id, ClaimTaskRequest, EventFilter, EventName,
    EventOccurrence, EventPrincipalKind, MyrletHome, PairWorkerRequest, SpaceId, TaskDefinition,
    WebhookSigningKey, WorkerId, WorkerInventory, DEFAULT_EVENT_SUBSCRIPTION_TTL_MS,
    EVENT_ERROR_CALLBACK, EVENT_ERROR_FORBIDDEN, EVENT_ERROR_NOT_FOUND, EVENT_ERROR_UNSUPPORTED,
    MAX_EVENT_SUBSCRIPTION_TTL_MS, MCP_SUBSCRIPTION_ID_HEADER, MIN_EVENT_SUBSCRIPTION_TTL_MS,
    WEBHOOK_ID_HEADER, WEBHOOK_SIGNATURE_HEADER, WEBHOOK_TIMESTAMP_HEADER,
};
use serde_json::{json, Value};
use store::access::Coordinator;
use store::{HubStore, NewSubscription};

use super::verification::{verification_cache_key, VerificationCache, VERIFICATION_CACHE_TTL};
use super::{handle, McpEvents};
use crate::config::HubConfig;
use crate::mcp::config::{McpConfig, McpOAuthConfig};
use crate::mcp::jwt::AuthenticatedSubject;
use crate::mcp::McpCaller;
use crate::state::HubState;
use crate::webhooks::config::{validate, RawWebhook, Webhook};
use crate::webhooks::{Timing, Webhooks};

const ADMIN_WORKER_ID: &str = "0000000000000000";

#[derive(Clone)]
enum CallbackBehavior {
    EchoChallenge,
    WrongChallenge,
    Status(u16),
    FailWhenReleased(Arc<Notify>),
    EchoWhenReleased(Arc<Notify>),
    DelayThenEcho(Duration),
    Body { status: u16, body: Vec<u8> },
}

#[derive(Clone)]
struct CapturedRequest {
    headers: HeaderMap,
    body: Vec<u8>,
}

impl CapturedRequest {
    fn assert_signature(&self, key_byte: u8) -> &str {
        let id = self
            .headers
            .get(WEBHOOK_ID_HEADER)
            .unwrap()
            .to_str()
            .unwrap();
        let timestamp = self
            .headers
            .get(WEBHOOK_TIMESTAMP_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let signature = self
            .headers
            .get(WEBHOOK_SIGNATURE_HEADER)
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(
            signature,
            signing_key(key_byte).signature_header(id, timestamp, &self.body)
        );
        id
    }
}

struct MockCallbackState {
    received: Notify,
    requests: Mutex<Vec<CapturedRequest>>,
    behavior: Mutex<CallbackBehavior>,
}

async fn handle_mock_callback(
    State(state): State<Arc<MockCallbackState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let behavior = state.behavior.lock().unwrap().clone();
    state.requests.lock().unwrap().push(CapturedRequest {
        headers,
        body: body.to_vec(),
    });
    state.received.notify_one();
    match behavior {
        CallbackBehavior::FailWhenReleased(release) => {
            release.notified().await;
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        CallbackBehavior::EchoWhenReleased(release) => {
            release.notified().await;
            echo_challenge(&body)
        }
        CallbackBehavior::EchoChallenge => echo_challenge(&body),
        CallbackBehavior::WrongChallenge => {
            (StatusCode::OK, Json(json!({"challenge": "wrong"}))).into_response()
        }
        CallbackBehavior::Status(status) => StatusCode::from_u16(status)
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
            .into_response(),
        CallbackBehavior::DelayThenEcho(delay) => {
            tokio::time::sleep(delay).await;
            echo_challenge(&body)
        }
        CallbackBehavior::Body { status, body } => (
            StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            [(axum::http::header::CONTENT_TYPE, "application/json")],
            body,
        )
            .into_response(),
    }
}

fn echo_challenge(body: &[u8]) -> Response {
    let challenge = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("challenge")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    match challenge {
        Some(challenge) => (StatusCode::OK, Json(json!({"challenge": challenge}))).into_response(),
        None => StatusCode::BAD_REQUEST.into_response(),
    }
}

struct MockCallback {
    url: String,
    state: Arc<MockCallbackState>,
}

impl MockCallback {
    async fn start() -> Self {
        let state = Arc::new(MockCallbackState {
            received: Notify::new(),
            requests: Mutex::new(Vec::new()),
            behavior: Mutex::new(CallbackBehavior::EchoChallenge),
        });
        let app = Router::new()
            .fallback(handle_mock_callback)
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Self {
            url: format!("http://{address}/callback"),
            state,
        }
    }

    fn url(&self) -> &str {
        &self.url
    }

    fn url_path(&self, path: &str) -> String {
        format!("{}/{path}", self.url)
    }

    fn hits(&self) -> usize {
        self.state.requests.lock().unwrap().len()
    }

    fn set_behavior(&self, behavior: CallbackBehavior) {
        *self.state.behavior.lock().unwrap() = behavior;
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.state.requests.lock().unwrap().clone()
    }
}

struct TestState {
    _home: tempfile::TempDir,
    state: HubState,
    admin: McpCaller,
    admin_credential_id: String,
    admin_token: String,
    webhook_task: tokio::task::JoinHandle<()>,
}

impl Drop for TestState {
    fn drop(&mut self) {
        self.webhook_task.abort();
    }
}

fn test_oauth_config() -> McpOAuthConfig {
    McpOAuthConfig {
        issuer: "https://identity.example.test".to_owned(),
        public_resource_url: "https://hub.example.test".to_owned(),
        audience: Some("myrlet-mcp".to_owned()),
        jwks_url: None,
        allowed_subjects: vec!["alice".to_owned()],
        allowed_emails: vec!["bob@example.test".to_owned()],
    }
}

fn test_mcp_config() -> McpConfig {
    McpConfig {
        enabled: true,
        mode: protocol::McpMode::Full,
        allow_admin_token: true,
        oauth: Some(test_oauth_config()),
    }
}

async fn test_state_with(webhooks: Vec<Webhook>, timing: Timing, timeout: Duration) -> TestState {
    let home = tempfile::tempdir().unwrap();
    let config = HubConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        home: MyrletHome::resolve(Some(home.path())).unwrap(),
        shutdown_timeout_ms: 1_000,
        ui_enabled: false,
        archive_retention_days: None,
        webhooks: webhooks.clone(),
        mcp: test_mcp_config(),
    };
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let mut state = HubState::new(config, store.clone());
    state.mcp_events = Arc::new(McpEvents::for_test(timeout));
    state.webhooks = Arc::new(Webhooks::for_test(
        webhooks,
        store,
        state.config.mcp.clone(),
        timing,
        crate::mcp::events::callback::CallbackSender::local_http(),
    ));
    let (issued, _) = state.store.issue_admin_credential(now_ms()).await.unwrap();
    let admin = McpCaller::AdminBearer {
        credential_id: issued.credential_id.clone(),
        tier: protocol::ApiCredentialTier::Admin,
    };
    let webhook_task = crate::spawn_webhook_loop(&state);
    TestState {
        _home: home,
        state,
        admin,
        admin_credential_id: issued.credential_id,
        admin_token: issued.credential,
        webhook_task,
    }
}

async fn test_state(timing: Timing) -> TestState {
    test_state_with(Vec::new(), timing, Duration::from_millis(150)).await
}

fn fast_timing() -> Timing {
    Timing {
        timeout_ms: 150,
        retry_delays_ms: &[0, 0, 0],
    }
}

fn oauth_caller(principal_id: &str) -> McpCaller {
    let (kind, value) = principal_id
        .split_once(':')
        .expect("principal has a prefix");
    McpCaller::OAuth(AuthenticatedSubject {
        subject: (kind == "sub").then(|| value.to_owned()),
        email: (kind == "email").then(|| value.to_owned()),
        principal_id: principal_id.to_owned(),
    })
}

fn signing_key(byte: u8) -> WebhookSigningKey {
    WebhookSigningKey::from_bytes(vec![byte; 32]).unwrap()
}

fn signing_secret(byte: u8) -> String {
    format!("whsec_{}", STANDARD.encode([byte; 32]))
}

fn subscribe_params(name: &str, arguments: Value, url: &str, secret: &str) -> Value {
    json!({
        "name": name,
        "arguments": arguments,
        "delivery": { "mode": "webhook", "url": url, "secret": secret },
    })
}

fn authorization_header(token: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    headers
}

async fn call(test: &TestState, caller: &McpCaller, method: &str, params: Value) -> Value {
    let headers = match caller {
        McpCaller::AdminBearer { .. } => authorization_header(&test.admin_token),
        _ => HeaderMap::new(),
    };
    handle(
        &test.state,
        &headers,
        caller,
        protocol::McpMode::Full,
        json!(1),
        method,
        Some(&params),
    )
    .await
    .expect("events RPC")
}

async fn pair_worker(store: &HubStore, worker_id: &str) -> (WorkerId, String) {
    let issued = store
        .create_enrollment_code(Some(600), None, false, now_ms())
        .await
        .unwrap();
    let request: PairWorkerRequest = serde_json::from_value(json!({
        "enrollmentCode": issued.enrollment_code,
        "workerId": worker_id,
    }))
    .unwrap();
    let (paired, _) = store.redeem_pairing_code(request, now_ms()).await.unwrap();
    (paired.worker_id, paired.credential)
}

async fn enroll_worker(store: &HubStore, worker_id: &str) -> (WorkerId, String) {
    let (worker_id, credential) = pair_worker(store, worker_id).await;
    let inventory: WorkerInventory = serde_json::from_value(json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap();
    store
        .record_inventory(worker_id.clone(), inventory, now_ms())
        .await
        .unwrap();
    store
        .approve_worker(worker_id.clone(), now_ms())
        .await
        .unwrap();
    (worker_id, credential)
}

async fn wait_for_hits(mock: &MockCallback, expected: usize) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while mock.hits() < expected {
            mock.state.received.notified().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("expected {expected} callback hits, got {}", mock.hits()));
}

async fn wait_for_receipt(
    test: &TestState,
    subscription_id: &str,
) -> protocol::WebhookDeliveryReceipt {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(receipt) = test
            .state
            .webhooks
            .recent_deliveries()
            .deliveries
            .into_iter()
            .find(|receipt| receipt.webhook_id == subscription_id)
        {
            return receipt;
        }
        assert!(
            Instant::now() < deadline,
            "missing receipt for {subscription_id}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
