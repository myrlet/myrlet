//! Focused tests for Remote MCP Events: callback verification, subscription validation,
//! unified Standard Webhooks dynamic delivery, retries, suppression, and receipts.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    DelayThenEcho(Duration),
    Body { status: u16, body: Vec<u8> },
}

#[derive(Clone)]
struct CapturedRequest {
    headers: HeaderMap,
    body: Vec<u8>,
}

struct MockCallbackState {
    hits: AtomicUsize,
    requests: Mutex<Vec<CapturedRequest>>,
    behavior: Mutex<CallbackBehavior>,
}

async fn handle_mock_callback(
    State(state): State<Arc<MockCallbackState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.hits.fetch_add(1, Ordering::SeqCst);
    state.requests.lock().unwrap().push(CapturedRequest {
        headers,
        body: body.to_vec(),
    });
    let behavior = state.behavior.lock().unwrap().clone();
    match behavior {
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
            hits: AtomicUsize::new(0),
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
        self.state.hits.load(Ordering::SeqCst)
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
    let issued = state
        .store
        .issue_admin_credential(now_ms())
        .await
        .unwrap()
        .0;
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

async fn call(state: &HubState, caller: &McpCaller, method: &str, params: Value) -> Value {
    handle(state, caller, json!(1), method, Some(&params)).await
}

fn admin_subscription_id(
    credential_id: &str,
    name: EventName,
    arguments: &Value,
    url: &str,
) -> String {
    let filter = EventFilter::parse(name, arguments).unwrap();
    subscription_id(EventPrincipalKind::Admin, credential_id, name, &filter, url)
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

async fn claimed_task(
    store: &HubStore,
    key: &str,
    title: &str,
) -> (WorkerId, String, protocol::TaskId) {
    let (worker_id, credential) = enroll_worker(store, ADMIN_WORKER_ID).await;
    let definition: TaskDefinition =
        serde_json::from_value(json!({ "title": title, "prompt": "do the thing" })).unwrap();
    let task_id = store
        .create_task(key.into(), definition, Coordinator::admin(), now_ms())
        .await
        .unwrap()
        .0
        .id;
    store
        .claim_task(
            worker_id.clone(),
            ClaimTaskRequest {
                task_id: task_id.clone(),
                slot_id: "slot-1".into(),
                executor_kind: None,
                capabilities: Vec::new(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    (worker_id, credential, task_id)
}

async fn wait_for_hits(mock: &MockCallback, expected: usize) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while mock.hits() < expected {
        assert!(
            Instant::now() < deadline,
            "expected {expected} callback hits, got {}",
            mock.hits()
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn callback_challenge_verifies_signature_headers_body_and_subscription_identity() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let secret = signing_secret(9);
    let arguments = json!({ "space_id": "general" });
    let mut params = subscribe_params(
        "inbox.attention_required",
        arguments.clone(),
        mock.url(),
        &secret,
    );
    params["ttlMs"] = json!(60_000);
    let response = call(&test.state, &test.admin, "events/subscribe", params).await;
    assert!(response.get("error").is_none(), "{response}");
    let result = &response["result"];
    let expected_id = admin_subscription_id(
        &test.admin_credential_id,
        EventName::InboxAttentionRequired,
        &arguments,
        mock.url(),
    );
    assert_eq!(result["id"], expected_id);
    assert_eq!(result["cursor"], Value::Null);
    assert_eq!(result["truncated"], false);

    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["type"], "verification");
    let challenge = body["challenge"].as_str().unwrap();
    assert_eq!(challenge.len(), 64);
    let webhook_id = request
        .headers
        .get(WEBHOOK_ID_HEADER)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(webhook_id.starts_with("msg_"), "{webhook_id}");
    let timestamp: i64 = request
        .headers
        .get(WEBHOOK_TIMESTAMP_HEADER)
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let now_secs = now_ms() / 1_000;
    assert!(
        (now_secs - timestamp).abs() <= 5,
        "{timestamp} vs {now_secs}"
    );
    let signature = request
        .headers
        .get(WEBHOOK_SIGNATURE_HEADER)
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        signature,
        signing_key(9).signature_header(webhook_id, timestamp, &request.body)
    );
    assert_eq!(
        request
            .headers
            .get(MCP_SUBSCRIPTION_ID_HEADER)
            .unwrap()
            .to_str()
            .unwrap(),
        expected_id
    );

    let stored = test
        .state
        .store
        .mcp_event_subscription(expected_id)
        .await
        .unwrap()
        .unwrap();
    assert!(stored.is_active(now_ms()));
    assert_eq!(
        result["refreshBefore"],
        format_rfc3339_utc(stored.expires_at_ms)
    );
    assert_eq!(stored.expires_at_ms - stored.created_at_ms, 60_000);
}

#[tokio::test]
async fn callback_failures_report_reasons_and_never_activate_a_subscription() {
    let mock = MockCallback::start().await;
    let test = test_state_with(Vec::new(), fast_timing(), Duration::from_millis(80)).await;
    let secret = signing_secret(4);
    let arguments = json!({ "space_id": "general" });
    let id = admin_subscription_id(
        &test.admin_credential_id,
        EventName::InboxAttentionRequired,
        &arguments,
        mock.url(),
    );
    let scenarios = vec![
        (CallbackBehavior::WrongChallenge, "challenge_failed"),
        (CallbackBehavior::Status(500), "http_status"),
        (CallbackBehavior::Status(302), "redirect"),
        (
            CallbackBehavior::DelayThenEcho(Duration::from_millis(250)),
            "timeout",
        ),
        (
            CallbackBehavior::Body {
                status: 200,
                body: b"not-json".to_vec(),
            },
            "challenge_failed",
        ),
        (
            CallbackBehavior::Body {
                status: 200,
                body: vec![b'x'; 20 * 1024],
            },
            "challenge_failed",
        ),
    ];
    for (behavior, reason) in scenarios {
        mock.set_behavior(behavior);
        let response = call(
            &test.state,
            &test.admin,
            "events/subscribe",
            subscribe_params(
                "inbox.attention_required",
                arguments.clone(),
                mock.url(),
                &secret,
            ),
        )
        .await;
        assert_eq!(
            response["error"]["code"], EVENT_ERROR_CALLBACK,
            "{response}"
        );
        assert_eq!(response["error"]["data"]["reason"], reason, "{response}");
        assert!(test
            .state
            .store
            .mcp_event_subscription(id.clone())
            .await
            .unwrap()
            .is_none());
    }
    assert_eq!(mock.hits(), 6);
    let long_url = format!("https://example.test/{}", "a".repeat(2_100));
    for (url, reason) in [
        ("ftp://example.test/hook", "https_required"),
        (
            "https://user:pass@example.test/hook",
            "credentials_not_allowed",
        ),
        ("https://example.test/hook#frag", "fragment_not_allowed"),
        (long_url.as_str(), "url_too_long"),
        ("not-a-url", "invalid_url"),
    ] {
        let response = call(
            &test.state,
            &test.admin,
            "events/subscribe",
            subscribe_params("inbox.attention_required", arguments.clone(), url, &secret),
        )
        .await;
        assert_eq!(
            response["error"]["code"], EVENT_ERROR_CALLBACK,
            "{response}"
        );
        assert_eq!(response["error"]["data"]["reason"], reason, "{response}");
    }
    assert_eq!(mock.hits(), 6);
}

#[tokio::test]
async fn list_and_subscribe_enforce_catalog_validation_and_principal_boundaries() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let worker = McpCaller::Worker {
        worker_id: WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        credential: "worker-secret".to_owned(),
    };
    let listed = call(&test.state, &test.admin, "events/list", Value::Null).await;
    let names: Vec<&str> = listed["result"]["events"]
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
    let oauth_listed = call(
        &test.state,
        &oauth_caller("sub:alice"),
        "events/list",
        Value::Null,
    )
    .await;
    assert_eq!(oauth_listed["result"]["events"], listed["result"]["events"]);
    let cursor = call(
        &test.state,
        &test.admin,
        "events/list",
        json!({ "cursor": "next" }),
    )
    .await;
    assert_eq!(cursor["error"]["code"], EVENT_ERROR_UNSUPPORTED);
    for method in ["events/list", "events/subscribe", "events/unsubscribe"] {
        let response = call(&test.state, &worker, method, Value::Null).await;
        assert_eq!(response["error"]["code"], EVENT_ERROR_FORBIDDEN, "{method}");
    }

    let secret = signing_secret(7);
    let valid = subscribe_params(
        "inbox.attention_required",
        json!({ "space_id": "general" }),
        mock.url(),
        &secret,
    );
    let mut with_cursor = valid.clone();
    with_cursor["cursor"] = json!("token");
    let mut with_max_age = valid.clone();
    with_max_age["maxAgeMs"] = json!(60_000);
    let invalid_secret = subscribe_params(
        "inbox.attention_required",
        json!({ "space_id": "general" }),
        mock.url(),
        "whsec_not-base64",
    );
    let short_secret = subscribe_params(
        "inbox.attention_required",
        json!({ "space_id": "general" }),
        mock.url(),
        &format!("whsec_{}", STANDARD.encode([1_u8; 8])),
    );
    let mut missing_secret = valid.clone();
    missing_secret["delivery"]
        .as_object_mut()
        .unwrap()
        .remove("secret");
    let mut bad_mode = valid.clone();
    bad_mode["delivery"]["mode"] = json!("sse");
    let mut negative_ttl = valid.clone();
    negative_ttl["ttlMs"] = json!(-1);
    let cases: Vec<(Value, i64)> = vec![
        (
            subscribe_params("not.an.event", json!({}), mock.url(), &secret),
            EVENT_ERROR_NOT_FOUND,
        ),
        (
            subscribe_params("inbox.attention_required", json!({}), mock.url(), &secret),
            -32602,
        ),
        (
            subscribe_params("chat.owner_mentioned", json!({}), mock.url(), &secret),
            -32602,
        ),
        (
            subscribe_params(
                "worker.pending_approval",
                json!({ "space_id": "general" }),
                mock.url(),
                &secret,
            ),
            -32602,
        ),
        (with_cursor, EVENT_ERROR_UNSUPPORTED),
        (with_max_age, EVENT_ERROR_UNSUPPORTED),
        (invalid_secret, -32602),
        (short_secret, -32602),
        (missing_secret, -32602),
        (bad_mode, -32602),
        (negative_ttl, -32602),
        (
            subscribe_params(
                "inbox.attention_required",
                json!({ "space_id": "missing-space" }),
                mock.url(),
                &secret,
            ),
            EVENT_ERROR_NOT_FOUND,
        ),
        (
            subscribe_params(
                "worker.pending_approval",
                json!({ "worker_id": ADMIN_WORKER_ID }),
                mock.url(),
                &secret,
            ),
            EVENT_ERROR_NOT_FOUND,
        ),
    ];
    for (params, code) in cases {
        let response = call(&test.state, &test.admin, "events/subscribe", params.clone()).await;
        assert_eq!(response["error"]["code"], code, "{params}: {response}");
    }
    assert_eq!(mock.hits(), 0);

    enroll_worker(&test.state.store, ADMIN_WORKER_ID).await;
    let worker_filtered = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.offline",
            json!({ "worker_id": ADMIN_WORKER_ID }),
            mock.url(),
            &signing_secret(8),
        ),
    )
    .await;
    assert!(worker_filtered.get("error").is_none(), "{worker_filtered}");
    let default_ttl = call(&test.state, &test.admin, "events/subscribe", valid.clone()).await;
    assert!(default_ttl.get("error").is_none(), "{default_ttl}");
    let id = default_ttl["result"]["id"].as_str().unwrap().to_owned();
    let stored = test
        .state
        .store
        .mcp_event_subscription(id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.expires_at_ms - stored.created_at_ms,
        DEFAULT_EVENT_SUBSCRIPTION_TTL_MS
    );
    for (ttl, _expected) in [
        (1_i64, MIN_EVENT_SUBSCRIPTION_TTL_MS),
        (
            MAX_EVENT_SUBSCRIPTION_TTL_MS + 1,
            MAX_EVENT_SUBSCRIPTION_TTL_MS,
        ),
    ] {
        let mut params = valid.clone();
        params["ttlMs"] = json!(ttl);
        params["delivery"]["url"] = json!(mock.url_path(&format!("ttl-{ttl}")));
        let response = call(&test.state, &test.admin, "events/subscribe", params).await;
        assert!(response.get("error").is_none(), "{response}");
    }
}

#[test]
fn verification_cache_expires_and_evicts_the_oldest_entry() {
    let mut cache = VerificationCache::new();
    let start = Instant::now();
    assert!(!cache.is_verified("key", start));
    cache.remember("key".to_owned(), start);
    assert!(cache.is_verified("key", start + Duration::from_secs(1)));
    assert!(!cache.is_verified(
        "key",
        start + VERIFICATION_CACHE_TTL + Duration::from_secs(1)
    ));
    cache.capacity = 2;
    let base = Instant::now();
    cache.remember("a".to_owned(), base);
    cache.remember("b".to_owned(), base + Duration::from_millis(1));
    cache.remember("c".to_owned(), base + Duration::from_millis(2));
    assert!(!cache.is_verified("a", base + Duration::from_millis(2)));
    assert!(cache.is_verified("b", base + Duration::from_millis(2)));
    assert!(cache.is_verified("c", base + Duration::from_millis(2)));
}

#[test]
fn verification_cache_key_includes_principal_callback_url_and_secret_digest() {
    let base = verification_cache_key(
        EventPrincipalKind::Admin,
        "adm_1",
        "https://callback.example.test/hook",
        &signing_key(1),
    );
    assert_eq!(
        base,
        verification_cache_key(
            EventPrincipalKind::Admin,
            "adm_1",
            "https://callback.example.test/hook",
            &signing_key(1),
        )
    );
    for other in [
        verification_cache_key(
            EventPrincipalKind::OAuth,
            "adm_1",
            "https://callback.example.test/hook",
            &signing_key(1),
        ),
        verification_cache_key(
            EventPrincipalKind::Admin,
            "adm_2",
            "https://callback.example.test/hook",
            &signing_key(1),
        ),
        verification_cache_key(
            EventPrincipalKind::Admin,
            "adm_1",
            "https://other.example.test/hook",
            &signing_key(1),
        ),
        verification_cache_key(
            EventPrincipalKind::Admin,
            "adm_1",
            "https://callback.example.test/hook",
            &signing_key(2),
        ),
    ] {
        assert_ne!(base, other);
    }
}

#[tokio::test]
async fn verification_cache_reuses_active_same_key_and_rechallenges_rotation_or_expiry() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let arguments = json!({ "space_id": "general" });
    let base_params = subscribe_params(
        "inbox.attention_required",
        arguments.clone(),
        mock.url(),
        &signing_secret(1),
    );
    let first = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        base_params.clone(),
    )
    .await;
    assert!(first.get("error").is_none(), "{first}");
    let id = first["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(mock.hits(), 1);

    let mut refreshed = base_params.clone();
    refreshed["ttlMs"] = json!(120_000);
    let second = call(&test.state, &test.admin, "events/subscribe", refreshed).await;
    assert!(second.get("error").is_none(), "{second}");
    assert_eq!(mock.hits(), 1, "same key skips a new challenge");
    let rotated = subscribe_params(
        "inbox.attention_required",
        arguments.clone(),
        mock.url(),
        &signing_secret(2),
    );
    let third = call(&test.state, &test.admin, "events/subscribe", rotated).await;
    assert!(third.get("error").is_none(), "{third}");
    assert_eq!(third["result"]["id"], id);
    assert_eq!(mock.hits(), 2);

    let stored = test
        .state
        .store
        .mcp_event_subscription(id.clone())
        .await
        .unwrap()
        .unwrap();
    test.state
        .store
        .put_mcp_event_subscription(
            NewSubscription {
                id: id.clone(),
                principal_kind: stored.principal_kind,
                principal_id: stored.principal_id.clone(),
                event_name: stored.event_name,
                filter: stored.filter.clone(),
                callback_url: stored.callback_url.clone(),
                signing_key: signing_key(2),
                expires_at_ms: now_ms() - 1,
            },
            now_ms(),
        )
        .await
        .unwrap();
    let reactivation = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "inbox.attention_required",
            arguments,
            mock.url(),
            &signing_secret(2),
        ),
    )
    .await;
    assert!(reactivation.get("error").is_none(), "{reactivation}");
    assert_eq!(mock.hits(), 3, "expired subscription re-verifies");
}

#[tokio::test]
async fn unified_dispatcher_delivers_dynamic_standard_webhook_and_records_receipt() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let secret = signing_secret(3);
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &secret),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let subscription_id = response["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(mock.hits(), 1);
    mock.set_behavior(CallbackBehavior::Status(200));

    let worker_id = WorkerId::new(ADMIN_WORKER_ID).unwrap();
    let occurred_at_ms = 1_797_843_350_303_i64;
    test.state.notify(EventOccurrence::worker_offline(
        worker_id.clone(),
        occurred_at_ms,
    ));
    wait_for_hits(&mock, 2).await;
    let requests = mock.requests();
    let delivery = &requests[1];
    assert_eq!(
        delivery
            .headers
            .get(MCP_SUBSCRIPTION_ID_HEADER)
            .unwrap()
            .to_str()
            .unwrap(),
        subscription_id
    );
    let body: Value = serde_json::from_slice(&delivery.body).unwrap();
    assert_eq!(body["name"], "worker.offline");
    assert_eq!(body["timestamp"], format_rfc3339_utc(occurred_at_ms));
    assert_eq!(body["cursor"], Value::Null);
    assert_eq!(body["data"]["worker_id"], worker_id.as_str());
    assert_eq!(
        body["data"]["offline_at"],
        format_rfc3339_utc(occurred_at_ms)
    );
    let webhook_id = delivery
        .headers
        .get(WEBHOOK_ID_HEADER)
        .unwrap()
        .to_str()
        .unwrap();
    let timestamp: i64 = delivery
        .headers
        .get(WEBHOOK_TIMESTAMP_HEADER)
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(webhook_id, body["eventId"].as_str().unwrap());
    assert_eq!(
        delivery
            .headers
            .get(WEBHOOK_SIGNATURE_HEADER)
            .unwrap()
            .to_str()
            .unwrap(),
        signing_key(3).signature_header(webhook_id, timestamp, &delivery.body)
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while test
        .state
        .webhooks
        .recent_deliveries()
        .deliveries
        .is_empty()
    {
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let receipt = &test.state.webhooks.recent_deliveries().deliveries[0];
    assert_eq!(receipt.webhook_id, subscription_id);
    assert_eq!(receipt.event_type, "worker.offline");
    assert_eq!(receipt.attempts, 1);
    assert_eq!(receipt.status_code, Some(200));
}

#[tokio::test]
async fn static_and_dynamic_targets_share_one_dispatcher_and_event_id() {
    let static_mock = MockCallback::start().await;
    let dynamic_mock = MockCallback::start().await;
    let static_entry: RawWebhook = serde_saphyr::from_str(&format!(
        "id: static\nurl: {}\nevents: [worker.offline]\n",
        static_mock.url()
    ))
    .unwrap();
    let static_webhook = validate(vec![static_entry]).unwrap();
    let test = test_state_with(static_webhook, fast_timing(), Duration::from_millis(150)).await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.offline",
            json!({}),
            dynamic_mock.url(),
            &signing_secret(4),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(dynamic_mock.hits(), 1);
    static_mock.set_behavior(CallbackBehavior::Status(200));
    dynamic_mock.set_behavior(CallbackBehavior::Status(200));

    let worker_id = WorkerId::new(ADMIN_WORKER_ID).unwrap();
    test.state.notify(EventOccurrence::worker_offline(
        worker_id,
        1_797_843_350_303,
    ));
    wait_for_hits(&static_mock, 1).await;
    wait_for_hits(&dynamic_mock, 2).await;
    let static_body: Value = serde_json::from_slice(&static_mock.requests()[0].body).unwrap();
    let dynamic_body: Value = serde_json::from_slice(&dynamic_mock.requests()[1].body).unwrap();
    assert_eq!(static_body, dynamic_body);
    assert_eq!(
        static_mock.requests()[0].headers.get(WEBHOOK_ID_HEADER),
        dynamic_mock.requests()[1].headers.get(WEBHOOK_ID_HEADER)
    );
    assert_eq!(
        static_mock.requests()[0]
            .headers
            .get(MCP_SUBSCRIPTION_ID_HEADER),
        None
    );
    assert!(dynamic_mock.requests()[1]
        .headers
        .get(MCP_SUBSCRIPTION_ID_HEADER)
        .is_some());
}

#[tokio::test]
async fn dynamic_delivery_retries_transient_then_resigns_and_suppresses_after_revoke() {
    let mock = MockCallback::start().await;
    let timing = Timing {
        timeout_ms: 150,
        retry_delays_ms: &[30, 30, 30],
    };
    let test = test_state(timing).await;
    let secret = signing_secret(8);
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &secret),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let subscription_id = response["result"]["id"].as_str().unwrap().to_owned();

    mock.set_behavior(CallbackBehavior::Status(500));
    test.state.notify(EventOccurrence::worker_offline(
        WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        1_797_843_350_303,
    ));
    wait_for_hits(&mock, 2).await;
    let first = mock.requests()[1].clone();
    // Revoke before the retry delay elapses; the next attempt must be suppressed.
    test.state
        .store
        .revoke_mcp_event_subscription(
            EventPrincipalKind::Admin,
            test.admin_credential_id.clone(),
            subscription_id.clone(),
            now_ms(),
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(mock.hits(), 2, "revoked subscription is not called again");
    let body: Value = serde_json::from_slice(&first.body).unwrap();
    assert_eq!(body["name"], "worker.offline");
    let webhook_id = first
        .headers
        .get(WEBHOOK_ID_HEADER)
        .unwrap()
        .to_str()
        .unwrap();
    let timestamp: i64 = first
        .headers
        .get(WEBHOOK_TIMESTAMP_HEADER)
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        first
            .headers
            .get(WEBHOOK_SIGNATURE_HEADER)
            .unwrap()
            .to_str()
            .unwrap(),
        signing_key(8).signature_header(webhook_id, timestamp, &first.body)
    );

    // A fresh subscription retries a transient failure and succeeds with the same body/id.
    let mock2 = MockCallback::start().await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.offline",
            json!({}),
            mock2.url(),
            &signing_secret(10),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    mock2.set_behavior(CallbackBehavior::Status(500));
    test.state.notify(EventOccurrence::worker_offline(
        WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        1_797_843_350_304,
    ));
    wait_for_hits(&mock2, 2).await;
    mock2.set_behavior(CallbackBehavior::Status(200));
    wait_for_hits(&mock2, 3).await;
    let requests = mock2.requests();
    assert_eq!(requests[1].body, requests[2].body);
    let body: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(body["name"], "worker.offline");
    for request in [&requests[1], &requests[2]] {
        let id = request
            .headers
            .get(WEBHOOK_ID_HEADER)
            .unwrap()
            .to_str()
            .unwrap();
        let timestamp: i64 = request
            .headers
            .get(WEBHOOK_TIMESTAMP_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(
            request
                .headers
                .get(WEBHOOK_SIGNATURE_HEADER)
                .unwrap()
                .to_str()
                .unwrap(),
            signing_key(10).signature_header(id, timestamp, &request.body)
        );
    }
}

#[tokio::test]
async fn dynamic_delivery_exhausts_transient_attempts_and_never_retries_410() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &signing_secret(5)),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    mock.set_behavior(CallbackBehavior::Status(500));
    test.state.notify(EventOccurrence::worker_offline(
        WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        1_797_843_350_303,
    ));
    wait_for_hits(&mock, 5).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(mock.hits(), 5, "verification plus four total attempts");
    let deadline = Instant::now() + Duration::from_secs(2);
    let receipt = loop {
        if let Some(receipt) = test
            .state
            .webhooks
            .recent_deliveries()
            .deliveries
            .into_iter()
            .find(|receipt| receipt.event_type == "worker.offline")
        {
            break receipt;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    assert_eq!(receipt.attempts, 4);
    assert_eq!(receipt.status_code, Some(500));
    assert_eq!(receipt.error.as_deref(), Some("non-2xx response"));

    let mock = MockCallback::start().await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &signing_secret(6)),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    mock.set_behavior(CallbackBehavior::Status(410));
    test.state.notify(EventOccurrence::worker_offline(
        WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        1_797_843_350_305,
    ));
    wait_for_hits(&mock, 2).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(mock.hits(), 2, "410 is terminal after the first attempt");
}

#[tokio::test]
async fn dynamic_delivery_suppresses_revoked_principal_and_expired_subscription() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.offline", json!({}), mock.url(), &signing_secret(11)),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    assert_eq!(mock.hits(), 1);
    test.state
        .store
        .revoke_admin_credential(test.admin_credential_id.clone(), None, now_ms())
        .await
        .unwrap();
    test.state.notify(EventOccurrence::worker_offline(
        WorkerId::new(ADMIN_WORKER_ID).unwrap(),
        1_797_843_350_303,
    ));
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(mock.hits(), 1, "revoked principal is not called");
}

#[tokio::test]
async fn unsubscribe_is_principal_scoped_and_does_not_reveal_targets() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let arguments = json!({ "space_id": "general" });
    let secret = signing_secret(16);
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "inbox.attention_required",
            arguments.clone(),
            mock.url(),
            &secret,
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let admin_id = response["result"]["id"].as_str().unwrap().to_owned();
    let unsubscribe = json!({
        "name": "inbox.attention_required",
        "arguments": arguments,
        "delivery": { "mode": "webhook", "url": mock.url() },
    });
    let oauth = call(
        &test.state,
        &oauth_caller("sub:alice"),
        "events/unsubscribe",
        unsubscribe.clone(),
    )
    .await;
    assert_eq!(oauth["result"], json!({}));
    let still_active = test
        .state
        .store
        .mcp_event_subscription(admin_id.clone())
        .await
        .unwrap()
        .unwrap();
    assert!(still_active.revoked_at_ms.is_none());
    let missing_target = json!({
        "name": "inbox.attention_required",
        "arguments": { "space_id": "missing-space" },
        "delivery": { "mode": "webhook", "url": mock.url() },
    });
    let response = call(
        &test.state,
        &test.admin,
        "events/unsubscribe",
        missing_target,
    )
    .await;
    assert_eq!(response["result"], json!({}));
    let unknown = call(
        &test.state,
        &test.admin,
        "events/unsubscribe",
        json!({
            "name": "not.an.event",
            "arguments": {},
            "delivery": { "url": mock.url() },
        }),
    )
    .await;
    assert_eq!(unknown["error"]["code"], EVENT_ERROR_NOT_FOUND);
    let bad_url = call(
        &test.state,
        &test.admin,
        "events/unsubscribe",
        json!({
            "name": "inbox.attention_required",
            "arguments": { "space_id": "general" },
            "delivery": { "url": "ftp://example.test/hook" },
        }),
    )
    .await;
    assert_eq!(bad_url["error"]["code"], -32602);
    let response = call(&test.state, &test.admin, "events/unsubscribe", unsubscribe).await;
    assert_eq!(response["result"], json!({}));
    let revoked = test
        .state
        .store
        .mcp_event_subscription(admin_id)
        .await
        .unwrap()
        .unwrap();
    assert!(revoked.revoked_at_ms.is_some());
}

#[tokio::test]
async fn task_failed_delivery_carries_no_diagnostics() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let (_worker_id, _credential, task_id) =
        claimed_task(&test.state.store, "failed-task", "Fail").await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "task.failed",
            json!({ "task_id": task_id.as_str() }),
            mock.url(),
            &signing_secret(17),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    mock.set_behavior(CallbackBehavior::Status(200));
    test.state.notify(EventOccurrence::task_failed(
        SpaceId::new("general"),
        task_id.clone(),
        1_797_843_350_303,
    ));
    wait_for_hits(&mock, 2).await;
    let requests = mock.requests();
    let body: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(body["name"], "task.failed");
    assert_eq!(body["data"]["task_id"], task_id.as_str());
    assert_eq!(body["data"]["space_id"], "general");
    assert_eq!(body["data"]["failure_category"], "terminated");
    assert!(!String::from_utf8_lossy(&requests[1].body).contains("diagnostic"));
}
