//! Focused unit tests for Remote MCP Events: callback verification, validation, cache,
//! dispatcher retry/suppression, and one end-to-end occurrence to a local receiver.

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
    format_rfc3339_utc, now_ms, occurrence_id, subscription_id, ClaimTaskRequest,
    CreateMessageRequest, EventFilter, EventName, EventPrincipalKind, LifecycleEvent,
    LifecycleReport, MyrletHome, PairWorkerRequest, TaskDefinition, WebhookSigningKey, WorkerId,
    WorkerInventory, DEFAULT_EVENT_SUBSCRIPTION_TTL_MS, EVENT_ERROR_CALLBACK,
    EVENT_ERROR_FORBIDDEN, EVENT_ERROR_NOT_FOUND, EVENT_ERROR_UNSUPPORTED,
    MAX_EVENT_SUBSCRIPTION_TTL_MS, MCP_SUBSCRIPTION_ID_HEADER, MIN_EVENT_SUBSCRIPTION_TTL_MS,
    WEBHOOK_ID_HEADER, WEBHOOK_SIGNATURE_HEADER, WEBHOOK_TIMESTAMP_HEADER,
};
use serde_json::{json, Value};
use store::access::Coordinator;
use store::{ClaimedDelivery, DeliveryOutcome, HubStore, NewSubscription, StoredSubscription};

use super::callback::CallbackError;
use super::verification::{verification_cache_key, VerificationCache, VERIFICATION_CACHE_TTL};
use super::{handle, EventTiming, McpEvents};
use crate::config::HubConfig;
use crate::mcp::config::{McpConfig, McpOAuthConfig};
use crate::mcp::jwt::AuthenticatedSubject;
use crate::mcp::McpCaller;
use crate::state::HubState;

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
    let behavior = {
        let mut guard = state.behavior.lock().unwrap();
        let current = guard.clone();
        *guard = CallbackBehavior::EchoChallenge;
        current
    };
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

async fn test_state(timing: EventTiming) -> TestState {
    let home = tempfile::tempdir().unwrap();
    let config = HubConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        home: MyrletHome::resolve(Some(home.path())).unwrap(),
        shutdown_timeout_ms: 1_000,
        ui_enabled: false,
        archive_retention_days: None,
        webhooks: Vec::new(),
        mcp: test_mcp_config(),
    };
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let mut state = HubState::new(config, store);
    state.mcp_events = Arc::new(McpEvents::for_test(timing));
    let issued = state
        .store
        .issue_admin_credential(now_ms())
        .await
        .unwrap()
        .0;
    let admin = McpCaller::AdminBearer {
        credential_id: issued.credential_id.clone(),
    };
    TestState {
        _home: home,
        state,
        admin,
        admin_credential_id: issued.credential_id,
    }
}

fn fast_timing() -> EventTiming {
    EventTiming {
        attempt_timeout: Duration::from_millis(150),
        retry_delays_ms: vec![0, 0, 0],
        lease_ms: 5_000,
        poll_interval: Duration::from_millis(25),
        batch_limit: 16,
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
        .create_enrollment_code(Some(600), None, now_ms())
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
        .create_task(key.into(), definition, Coordinator::Admin, now_ms())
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

async fn probe_pending_delivery(store: &HubStore) -> (String, String) {
    let claimed = store
        .claim_due_mcp_event_deliveries(now_ms(), 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1, "expected one pending delivery");
    let delivery = &claimed[0];
    let subscription_id = delivery.subscription_id.clone();
    let event_id = delivery.event_id.clone();
    store
        .record_mcp_event_delivery_outcome(
            subscription_id.clone(),
            event_id.clone(),
            DeliveryOutcome::Retry {
                next_attempt_at_ms: now_ms(),
            },
            now_ms(),
        )
        .await
        .unwrap();
    (subscription_id, event_id)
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
    assert!(challenge.bytes().all(|byte| byte.is_ascii_hexdigit()));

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
    let timing = EventTiming {
        attempt_timeout: Duration::from_millis(80),
        ..fast_timing()
    };
    let test = test_state(timing).await;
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
        assert!(
            test.state
                .store
                .mcp_event_subscription(id.clone())
                .await
                .unwrap()
                .is_none(),
            "a failed challenge must not activate the subscription"
        );
    }
    assert_eq!(mock.hits(), 6);

    let long_url = format!("https://example.test/{}", "a".repeat(2_100));
    let invalid_urls = [
        ("ftp://example.test/hook", "https_required"),
        (
            "https://user:pass@example.test/hook",
            "credentials_not_allowed",
        ),
        ("https://example.test/hook#frag", "fragment_not_allowed"),
        (long_url.as_str(), "url_too_long"),
        ("not-a-url", "invalid_url"),
    ];
    for (url, reason) in invalid_urls {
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
    assert_eq!(mock.hits(), 6, "invalid URLs never reach a callback");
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
    assert!(listed.get("error").is_none(), "{listed}");
    let events = listed["result"]["events"].as_array().unwrap();
    let names: Vec<&str> = events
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
    for event in events {
        assert_eq!(event["delivery"], json!(["webhook"]));
        assert!(event["description"]
            .as_str()
            .is_some_and(|text| !text.is_empty()));
        assert!(event["inputSchema"].is_object());
        assert!(event["payloadSchema"].is_object());
    }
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
    assert_eq!(cursor["error"]["code"], EVENT_ERROR_UNSUPPORTED, "{cursor}");

    for method in ["events/list", "events/subscribe", "events/unsubscribe"] {
        let response = call(&test.state, &worker, method, Value::Null).await;
        assert_eq!(
            response["error"]["code"], EVENT_ERROR_FORBIDDEN,
            "{method}: {response}"
        );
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
    let short_secret = format!("whsec_{}", STANDARD.encode([1_u8; 8]));
    let short_secret = subscribe_params(
        "inbox.attention_required",
        json!({ "space_id": "general" }),
        mock.url(),
        &short_secret,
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
    let mut string_ttl = valid.clone();
    string_ttl["ttlMs"] = json!("60000");

    let cases: Vec<(Value, i64)> = vec![
        (
            subscribe_params("not.an.event", json!({}), mock.url(), &secret),
            EVENT_ERROR_NOT_FOUND,
        ),
        (
            subscribe_params("worker.offline", json!({}), mock.url(), &secret),
            EVENT_ERROR_UNSUPPORTED,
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
        (string_ttl, -32602),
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
    assert_eq!(mock.hits(), 0, "rejected requests must not call a callback");

    let default_ttl = call(&test.state, &test.admin, "events/subscribe", valid.clone()).await;
    assert!(default_ttl.get("error").is_none(), "{default_ttl}");
    let id = default_ttl["result"]["id"].as_str().unwrap().to_owned();
    let stored = test
        .state
        .store
        .mcp_event_subscription(id.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.expires_at_ms - stored.created_at_ms,
        DEFAULT_EVENT_SUBSCRIPTION_TTL_MS
    );

    let mut null_ttl = valid.clone();
    null_ttl["ttlMs"] = Value::Null;
    null_ttl["delivery"]["url"] = json!(mock.url_path("null-ttl"));
    let null_ttl_response = call(&test.state, &test.admin, "events/subscribe", null_ttl).await;
    assert!(
        null_ttl_response.get("error").is_none(),
        "{null_ttl_response}"
    );
    let null_id = null_ttl_response["result"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let null_stored = test
        .state
        .store
        .mcp_event_subscription(null_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        null_stored.expires_at_ms - null_stored.created_at_ms,
        DEFAULT_EVENT_SUBSCRIPTION_TTL_MS,
        "ttlMs: null grants the finite default lifetime"
    );

    for (ttl, expected) in [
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
        let id = response["result"]["id"].as_str().unwrap().to_owned();
        let stored = test
            .state
            .store
            .mcp_event_subscription(id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.expires_at_ms - stored.created_at_ms, expected);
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
    assert_eq!(second["result"]["id"], id);
    assert_eq!(
        mock.hits(),
        1,
        "active reuse of the same key skips a new challenge"
    );
    let stored = test
        .state
        .store
        .mcp_event_subscription(id.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.secret_version, 1);
    let refreshed_ttl = stored.expires_at_ms - stored.created_at_ms;
    assert!(
        (120_000..=120_100).contains(&refreshed_ttl),
        "refresh should grant about 120s, got {refreshed_ttl}"
    );

    let rotated = subscribe_params(
        "inbox.attention_required",
        arguments.clone(),
        mock.url(),
        &signing_secret(2),
    );
    let third = call(&test.state, &test.admin, "events/subscribe", rotated).await;
    assert!(third.get("error").is_none(), "{third}");
    assert_eq!(
        third["result"]["id"], id,
        "secret is excluded from identity"
    );
    assert_eq!(mock.hits(), 2, "a rotated secret re-verifies the callback");
    let rotated_stored = test
        .state
        .store
        .mcp_event_subscription(id.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rotated_stored.secret_version, 2);

    test.state
        .store
        .put_mcp_event_subscription(
            NewSubscription {
                id: id.clone(),
                principal_kind: rotated_stored.principal_kind,
                principal_id: rotated_stored.principal_id.clone(),
                event_name: rotated_stored.event_name,
                filter: rotated_stored.filter.clone(),
                callback_url: rotated_stored.callback_url.clone(),
                signing_key: signing_key(2),
                expires_at_ms: now_ms() - 1,
            },
            now_ms(),
        )
        .await
        .unwrap();
    assert!(!test
        .state
        .store
        .mcp_event_subscription(id.clone())
        .await
        .unwrap()
        .unwrap()
        .is_active(now_ms()));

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
    assert_eq!(
        mock.hits(),
        3,
        "an expired subscription re-verifies even with a cached key"
    );
}

fn stored_subscription() -> StoredSubscription {
    StoredSubscription {
        id: "sub_test".to_owned(),
        principal_kind: EventPrincipalKind::Admin,
        principal_id: "adm_test".to_owned(),
        event_name: EventName::TaskFailed,
        filter: EventFilter::parse(EventName::TaskFailed, &json!({ "space_id": "general" }))
            .unwrap(),
        callback_url: "https://callback.example.test/hook".to_owned(),
        expires_at_ms: i64::MAX,
        revoked_at_ms: None,
        secret_version: 1,
        created_at_ms: 0,
        updated_at_ms: 0,
    }
}

fn claimed_delivery(attempts: i64) -> ClaimedDelivery {
    ClaimedDelivery {
        subscription_id: "sub_test".to_owned(),
        event_id: "evt_test".to_owned(),
        body: b"{}".to_vec(),
        attempts,
        subscription: stored_subscription(),
        signing_key: Some(signing_key(1)),
    }
}

fn retry_timing() -> EventTiming {
    EventTiming {
        attempt_timeout: Duration::from_millis(200),
        retry_delays_ms: vec![1_000, 5_000, 15_000],
        lease_ms: 30_000,
        poll_interval: Duration::from_millis(25),
        batch_limit: 16,
    }
}

#[test]
fn delivery_status_and_error_classification_matches_the_bounded_retry_schedule() {
    let events = McpEvents::for_test(retry_timing());
    for status in [200, 201, 204, 299] {
        assert!(
            matches!(
                events.classify_status(status, &claimed_delivery(1)),
                DeliveryOutcome::Delivered
            ),
            "{status}"
        );
    }
    for status in [408, 425, 429, 500, 502, 503, 599] {
        let before = now_ms();
        match events.classify_status(status, &claimed_delivery(1)) {
            DeliveryOutcome::Retry { next_attempt_at_ms } => {
                assert!(next_attempt_at_ms >= before + 1_000, "{status}");
                assert!(next_attempt_at_ms <= now_ms() + 1_000, "{status}");
            }
            other => panic!("{status} must be transient, got {other:?}"),
        }
        assert!(
            matches!(
                events.classify_status(status, &claimed_delivery(4)),
                DeliveryOutcome::Failed { .. }
            ),
            "{status} must fail after the last retry slot"
        );
    }
    for status in [301, 302, 307, 308, 400, 401, 403, 404, 410, 413, 422] {
        match events.classify_status(status, &claimed_delivery(1)) {
            DeliveryOutcome::Failed { reason } => assert_eq!(reason, format!("http_{status}")),
            other => panic!("{status} must be terminal, got {other:?}"),
        }
    }
    for error in [
        CallbackError::Timeout,
        CallbackError::Dns,
        CallbackError::Transport,
    ] {
        assert!(
            matches!(
                events.classify_error(error, &claimed_delivery(1)),
                DeliveryOutcome::Retry { .. }
            ),
            "{error:?}"
        );
        assert!(
            matches!(
                events.classify_error(error, &claimed_delivery(4)),
                DeliveryOutcome::Failed { .. }
            ),
            "{error:?}"
        );
    }
    for error in [
        CallbackError::BlockedAddress,
        CallbackError::Redirect,
        CallbackError::ChallengeFailed,
        CallbackError::InvalidUrl("https_required"),
        CallbackError::HttpStatus(500),
    ] {
        assert!(
            matches!(
                events.classify_error(error, &claimed_delivery(1)),
                DeliveryOutcome::Failed { .. }
            ),
            "{error:?}"
        );
    }
}

#[tokio::test]
async fn dispatcher_exhausts_transient_attempts_and_does_not_retry_terminal_statuses() {
    let mock = MockCallback::start().await;
    let timing = EventTiming {
        retry_delays_ms: vec![0, 0, 0],
        ..fast_timing()
    };
    let test = test_state(timing).await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.pending_approval",
            json!({}),
            mock.url(),
            &signing_secret(5),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let _ = pair_worker(&test.state.store, ADMIN_WORKER_ID).await;

    for attempt in 1..=4 {
        mock.set_behavior(CallbackBehavior::Status(500));
        test.state.mcp_events.tick(&test.state).await.unwrap();
        assert_eq!(mock.hits(), 1 + attempt, "transient attempt {attempt}");
    }
    test.state.mcp_events.tick(&test.state).await.unwrap();
    assert_eq!(mock.hits(), 5, "retries stop after four total attempts");
    assert!(test
        .state
        .store
        .claim_due_mcp_event_deliveries(now_ms(), 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());

    let mock = MockCallback::start().await;
    let test = test_state(EventTiming {
        retry_delays_ms: vec![0, 0, 0],
        ..fast_timing()
    })
    .await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.pending_approval",
            json!({}),
            mock.url(),
            &signing_secret(6),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let _ = pair_worker(&test.state.store, ADMIN_WORKER_ID).await;
    mock.set_behavior(CallbackBehavior::Status(410));
    test.state.mcp_events.tick(&test.state).await.unwrap();
    test.state.mcp_events.tick(&test.state).await.unwrap();
    assert_eq!(mock.hits(), 2, "410 is terminal after the first attempt");
}

#[tokio::test]
async fn retries_reuse_exact_body_bytes_and_resign_each_attempt() {
    let mock = MockCallback::start().await;
    let timing = EventTiming {
        retry_delays_ms: vec![0, 0, 0],
        ..fast_timing()
    };
    let test = test_state(timing).await;
    let secret = signing_secret(8);
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("worker.pending_approval", json!({}), mock.url(), &secret),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let _ = pair_worker(&test.state.store, ADMIN_WORKER_ID).await;

    mock.set_behavior(CallbackBehavior::Status(500));
    test.state.mcp_events.tick(&test.state).await.unwrap();
    mock.set_behavior(CallbackBehavior::EchoChallenge);
    test.state.mcp_events.tick(&test.state).await.unwrap();
    test.state.mcp_events.tick(&test.state).await.unwrap();

    let requests = mock.requests();
    assert_eq!(
        requests.len(),
        3,
        "verification, failed attempt, delivered retry"
    );
    let first = &requests[1];
    let second = &requests[2];
    assert_eq!(
        first.body, second.body,
        "retry body bytes must be immutable"
    );
    for request in [first, second] {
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
        let signature = request
            .headers
            .get(WEBHOOK_SIGNATURE_HEADER)
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(
            signature,
            signing_key(8).signature_header(id, timestamp, &request.body)
        );
    }
    assert_eq!(
        mock.hits(),
        3,
        "a delivered retry is terminal and is not sent again"
    );
}

#[tokio::test]
async fn dispatcher_suppresses_expired_unauthorized_and_unsubscribed_subscriptions() {
    let mock = MockCallback::start().await;
    let timing = EventTiming {
        retry_delays_ms: vec![0, 0, 0],
        ..fast_timing()
    };

    // Admin credential revoked after the occurrence was queued.
    let test = test_state(timing.clone()).await;
    let arguments = json!({});
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.pending_approval",
            arguments.clone(),
            mock.url(),
            &signing_secret(11),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let baseline = mock.hits();
    let _ = pair_worker(&test.state.store, ADMIN_WORKER_ID).await;
    let _ = probe_pending_delivery(&test.state.store).await;
    test.state
        .store
        .revoke_admin_credential(test.admin_credential_id.clone(), None, now_ms())
        .await
        .unwrap();
    test.state.mcp_events.tick(&test.state).await.unwrap();
    assert_eq!(
        mock.hits(),
        baseline,
        "revoked Admin principal is not called"
    );
    assert!(test
        .state
        .store
        .claim_due_mcp_event_deliveries(now_ms(), 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());

    // Disabled Remote MCP suppresses every queued delivery.
    let test = test_state(timing.clone()).await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.pending_approval",
            arguments.clone(),
            mock.url(),
            &signing_secret(12),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let baseline = mock.hits();
    let _ = pair_worker(&test.state.store, ADMIN_WORKER_ID).await;
    let _ = probe_pending_delivery(&test.state.store).await;
    let mut disabled = test.state.clone();
    disabled.config.mcp.enabled = false;
    test.state.mcp_events.tick(&disabled).await.unwrap();
    assert_eq!(mock.hits(), baseline, "disabled MCP does not deliver");
    assert!(test
        .state
        .store
        .claim_due_mcp_event_deliveries(now_ms(), 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());

    // OAuth principal removed from the allowlist after subscribing.
    let test = test_state(timing.clone()).await;
    let oauth = oauth_caller("sub:alice");
    let response = call(
        &test.state,
        &oauth,
        "events/subscribe",
        subscribe_params(
            "worker.pending_approval",
            arguments.clone(),
            mock.url(),
            &signing_secret(13),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let baseline = mock.hits();
    let _ = pair_worker(&test.state.store, ADMIN_WORKER_ID).await;
    let _ = probe_pending_delivery(&test.state.store).await;
    let mut removed = test.state.clone();
    removed
        .config
        .mcp
        .oauth
        .as_mut()
        .unwrap()
        .allowed_subjects
        .clear();
    test.state.mcp_events.tick(&removed).await.unwrap();
    assert_eq!(
        mock.hits(),
        baseline,
        "an OAuth principal off the allowlist is not called"
    );
    assert!(test
        .state
        .store
        .claim_due_mcp_event_deliveries(now_ms(), 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());

    // Subscription expired after the occurrence was queued.
    let test = test_state(timing.clone()).await;
    let secret = signing_secret(14);
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.pending_approval",
            arguments.clone(),
            mock.url(),
            &secret,
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let baseline = mock.hits();
    let id = response["result"]["id"].as_str().unwrap().to_owned();
    let _ = pair_worker(&test.state.store, ADMIN_WORKER_ID).await;
    let _ = probe_pending_delivery(&test.state.store).await;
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
                id,
                principal_kind: stored.principal_kind,
                principal_id: stored.principal_id.clone(),
                event_name: stored.event_name,
                filter: stored.filter.clone(),
                callback_url: stored.callback_url.clone(),
                signing_key: signing_key(14),
                expires_at_ms: now_ms() - 1,
            },
            now_ms(),
        )
        .await
        .unwrap();
    test.state.mcp_events.tick(&test.state).await.unwrap();
    assert_eq!(
        mock.hits(),
        baseline,
        "an expired subscription is not called"
    );
    assert!(test
        .state
        .store
        .claim_due_mcp_event_deliveries(now_ms(), 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());

    // Unsubscribe suppresses queued deliveries and is idempotent.
    let test = test_state(timing).await;
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "worker.pending_approval",
            arguments.clone(),
            mock.url(),
            &signing_secret(15),
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let baseline = mock.hits();
    let _ = pair_worker(&test.state.store, ADMIN_WORKER_ID).await;
    let _ = probe_pending_delivery(&test.state.store).await;
    let unsubscribe = json!({
        "name": "worker.pending_approval",
        "arguments": arguments,
        "delivery": { "mode": "webhook", "url": mock.url() },
    });
    for _ in 0..2 {
        let response = call(
            &test.state,
            &test.admin,
            "events/unsubscribe",
            unsubscribe.clone(),
        )
        .await;
        assert_eq!(response["result"], json!({}), "{response}");
    }
    test.state.mcp_events.tick(&test.state).await.unwrap();
    assert_eq!(
        mock.hits(),
        baseline,
        "an unsubscribed callback is not called"
    );
    assert!(test
        .state
        .store
        .claim_due_mcp_event_deliveries(now_ms(), 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());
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
    assert_eq!(oauth["result"], json!({}), "{oauth}");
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
    assert_eq!(
        response["result"],
        json!({}),
        "unsubscribe must not reveal target existence"
    );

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
    assert_eq!(unknown["error"]["code"], EVENT_ERROR_NOT_FOUND, "{unknown}");

    let bad_args = call(
        &test.state,
        &test.admin,
        "events/unsubscribe",
        json!({
            "name": "inbox.attention_required",
            "arguments": {},
            "delivery": { "url": mock.url() },
        }),
    )
    .await;
    assert_eq!(bad_args["error"]["code"], -32602, "{bad_args}");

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
    assert_eq!(bad_url["error"]["code"], -32602, "{bad_url}");

    let response = call(&test.state, &test.admin, "events/unsubscribe", unsubscribe).await;
    assert_eq!(response["result"], json!({}), "{response}");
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
async fn inbox_attention_occurrence_reaches_the_callback_once_and_reads_back() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let (worker_id, credential, task_id) = claimed_task(&test.state.store, "e2e-task", "E2E").await;
    let secret = signing_secret(3);
    let arguments = json!({ "task_id": task_id.as_str() });
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params("inbox.attention_required", arguments, mock.url(), &secret),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let subscription_id = response["result"]["id"].as_str().unwrap().to_owned();
    assert_eq!(mock.hits(), 1, "verification precedes activation");

    let caller = Coordinator::worker(worker_id, &credential);
    let request = CreateMessageRequest {
        markdown: "private markdown @owner".to_owned(),
        task_id: task_id.clone(),
        decision: None,
    };
    let (message, _, replay) = test
        .state
        .store
        .inbox_create(
            "inbox-key".into(),
            caller.clone(),
            request.clone(),
            now_ms(),
        )
        .await
        .unwrap();
    assert!(!replay);
    let (again, _, replay) = test
        .state
        .store
        .inbox_create("inbox-key".into(), caller, request, now_ms())
        .await
        .unwrap();
    assert!(replay, "an exact Inbox replay emits no second occurrence");
    assert_eq!(again.id, message.id);

    test.state.mcp_events.tick(&test.state).await.unwrap();
    assert_eq!(mock.hits(), 2, "one verification and one delivery");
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
    assert_eq!(
        body["eventId"],
        occurrence_id(EventName::InboxAttentionRequired, &[message.id.as_str()])
    );
    assert_eq!(body["name"], "inbox.attention_required");
    assert_eq!(body["cursor"], Value::Null);
    assert_eq!(body["data"]["message_id"], message.id);
    assert_eq!(body["data"]["space_id"], "general");
    assert_eq!(body["data"]["task_id"], task_id.as_str());
    assert_eq!(body["data"]["attention_kind"], "unread_message");
    assert!(!String::from_utf8_lossy(&delivery.body).contains("private markdown"));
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

    test.state.mcp_events.tick(&test.state).await.unwrap();
    assert_eq!(mock.hits(), 2, "a delivered occurrence is never re-sent");

    let stored = test
        .state
        .store
        .inbox_get(Coordinator::Admin, message.id.clone())
        .await
        .unwrap();
    assert_eq!(stored.markdown, "private markdown @owner");
    assert_eq!(stored.task_id, task_id);
}

#[tokio::test]
async fn task_failed_occurrence_is_delivered_once_without_diagnostics() {
    let mock = MockCallback::start().await;
    let test = test_state(fast_timing()).await;
    let (worker_id, _credential, task_id) =
        claimed_task(&test.state.store, "failed-task", "Fail").await;
    let secret = signing_secret(17);
    let response = call(
        &test.state,
        &test.admin,
        "events/subscribe",
        subscribe_params(
            "task.failed",
            json!({ "task_id": task_id.as_str() }),
            mock.url(),
            &secret,
        ),
    )
    .await;
    assert!(response.get("error").is_none(), "{response}");
    let report = LifecycleReport {
        seq: 1,
        observed_at_ms: now_ms(),
        event: LifecycleEvent::Terminated {
            diagnostic: "private diagnostic output".to_owned(),
        },
    };
    test.state
        .store
        .report_lifecycle(worker_id.clone(), task_id.clone(), report.clone(), now_ms())
        .await
        .unwrap();
    let duplicate = test
        .state
        .store
        .report_lifecycle(worker_id, task_id.clone(), report, now_ms())
        .await
        .unwrap()
        .0;
    assert!(duplicate.duplicate, "exact lifecycle replay is a duplicate");

    test.state.mcp_events.tick(&test.state).await.unwrap();
    assert_eq!(
        mock.hits(),
        2,
        "one verification and one failed-task delivery"
    );
    let requests = mock.requests();
    let body: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(body["name"], "task.failed");
    assert_eq!(body["data"]["task_id"], task_id.as_str());
    assert_eq!(body["data"]["space_id"], "general");
    assert_eq!(body["data"]["failure_category"], "terminated");
    assert!(!String::from_utf8_lossy(&requests[1].body).contains("private diagnostic"));

    test.state.mcp_events.tick(&test.state).await.unwrap();
    assert_eq!(mock.hits(), 2, "duplicate lifecycle report emits nothing");

    let read_back = test.state.store.get_task(task_id.clone()).await.unwrap();
    assert_eq!(read_back.id, task_id);
}
