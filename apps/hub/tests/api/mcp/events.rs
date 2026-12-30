use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::Bytes;
use axum::response::{IntoResponse, Response};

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
    reply.assert_status(200);
    assert_eq!(reply.body["result"]["isError"], true);
    let text = reply.body["result"]["content"][0]["text"]
        .as_str()
        .expect("tool result text");
    assert!(text.contains("shutting down"), "{text}");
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
    initialize.assert_status(200);
    assert_eq!(
        initialize.body["result"]["capabilities"]["events"],
        json!({})
    );
    assert_eq!(
        initialize.body["result"]["capabilities"]["logging"],
        json!({})
    );
    let listed = post_rpc(&hub, &bearer, 2, "events/list", None).await;
    listed.assert_status(200);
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
    admin_initialize.assert_status(200);
    assert_eq!(
        admin_initialize.body["result"]["capabilities"]["events"],
        json!({})
    );
    assert_eq!(
        admin_initialize.body["result"]["capabilities"]["logging"],
        json!({})
    );
    let admin_listed = post_rpc(&admin_hub, ADMIN, 4, "events/list", None).await;
    admin_listed.assert_status(200);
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
    worker_initialize.assert_status(200);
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
    worker_logging.assert_status(200);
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
    removed.assert_status(200);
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
    let issued = issue_credential(&hub, ApiCredentialTier::Admin).await;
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
async fn an_expired_oauth_token_closes_the_mcp_stream_on_revalidation() {
    let idp = mock_idp().await;
    let hub = start_mcp(oauth_config(&idp.base, None, vec!["alice"], vec![])).await;
    let expires_at = now_secs() + 3;
    let bearer = token_with_expiry(&idp, "alice", None, expires_at);
    let mut stream = open_mcp_sse(&hub, &bearer).await;

    // Prove the stream is delivering while the token is still valid.
    let (worker_id, _credential) = hub.pair().await;
    let frame = stream
        .next(Duration::from_secs(5))
        .await
        .expect("a live frame before expiry")
        .expect("the stream stays open");
    assert_eq!(frame["params"]["data"]["data"]["worker_id"], worker_id);

    // JWT validation compares against wall-clock seconds, so wait through the token's exp.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while now_secs() < expires_at {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the short-lived test token did not expire in time"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // A real trust-policy update emits an authority-affecting signal. Revalidation rejects
    // the expired bearer and closes the stream without delivering anything further.
    let updated = hub
        .patch_admin(
            "/v1/settings/runtime",
            Some(r#"{"mcpOAuthAllowedSubjects":["alice","bob"]}"#),
        )
        .await;
    assert_eq!(updated.0, 200, "{}", updated.1);
    let frames = common::collect_until_end(&mut stream, Duration::from_secs(5)).await;
    assert!(
        frames.is_empty(),
        "an expired OAuth stream must close without delivering later frames: {frames:?}"
    );
}

#[tokio::test]
async fn watch_attention_paginates_bursts_beyond_one_page_without_loss() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let (worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "attention-burst").await;
    let caller = store::access::Coordinator::worker(
        protocol::WorkerId::new(worker_id).unwrap(),
        &credential,
    );
    let task_id = protocol::TaskId::new(task_id).unwrap();

    let call_watch = |space: Option<&'static str>, continuation: Option<String>| {
        let base = hub.base.clone();
        async move {
            let mut arguments = json!({"timeout_seconds": 20});
            if let Some(space) = space {
                arguments["space_id"] = json!(space);
            }
            if let Some(continuation) = continuation {
                arguments["continuation"] = json!(continuation);
            }
            let reply = reqwest::Client::new()
                .post(format!("{base}/mcp"))
                .bearer_auth(ADMIN)
                .json(&rpc(
                    1,
                    "tools/call",
                    Some(json!({"name": "myrlet_watch_attention", "arguments": arguments})),
                ))
                .send()
                .await
                .unwrap();
            assert_eq!(reply.status().as_u16(), 200);
            let body: Value = reply.json().await.unwrap();
            assert!(body["result"].get("isError").is_none(), "{body}");
            serde_json::from_str::<Value>(
                body["result"]["content"][0]["text"]
                    .as_str()
                    .expect("decision JSON"),
            )
            .unwrap()
        }
    };

    // Inbox burst beyond one 50-message page.
    let watch = call_watch(None, None);
    let burst = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let base = protocol::now_ms();
        let mut ids = Vec::new();
        for index in 0..60 {
            let (message, _, _) = hub
                .store()
                .inbox_create(
                    format!("burst-inbox-{index}"),
                    caller.clone(),
                    protocol::CreateMessageRequest {
                        markdown: format!("Inbox burst {index}"),
                        task_id: task_id.clone(),
                        decision: None,
                    },
                    base + index as i64,
                )
                .await
                .unwrap();
            ids.push(message.id);
        }
        // Direct store commits publish no events; one wake scans the complete burst.
        hub.state().publish_event(Some(protocol::HubEventEnvelope {
            kind: protocol::EventName::InboxAttentionRequired
                .as_str()
                .to_owned(),
            created_at_ms: protocol::now_ms(),
            payload: json!({}),
        }));
        ids
    };
    let (decision, expected_ids) = tokio::join!(watch, burst);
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
    let watch = call_watch(Some("general"), None);
    let burst = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let base = protocol::now_ms();
        let mut ids = Vec::new();
        for index in 0..60 {
            let key = format!("burst-chat-{index}");
            let plan = match hub
                .store()
                .space_message_preflight(
                    key.clone(),
                    caller.clone(),
                    protocol::SpaceId::new("general"),
                    protocol::CreateSpaceMessageRequest {
                        markdown: format!("Chat burst @owner {index}"),
                        from_task_id: Some(task_id.clone()),
                        decision: None,
                    },
                )
                .await
                .unwrap()
            {
                store::chat::SpaceMessagePreparation::Ready(plan) => plan,
                store::chat::SpaceMessagePreparation::Replay(_) => {
                    panic!("unexpected Space Chat replay")
                }
            };
            let (message, _, _) = hub
                .store()
                .space_message_record(key, caller.clone(), plan, Vec::new(), base + index as i64)
                .await
                .unwrap();
            ids.push(message.id);
        }
        hub.state().publish_event(Some(protocol::HubEventEnvelope {
            kind: protocol::EventName::InboxAttentionRequired
                .as_str()
                .to_owned(),
            created_at_ms: protocol::now_ms(),
            payload: json!({}),
        }));
        ids
    };
    let (mut decision, expected_ids) = tokio::join!(watch, burst);
    let mut mentions = Vec::new();
    for _ in 0..10 {
        if let Some(found) = decision["chatMentions"].as_array() {
            mentions.extend(found.iter().cloned());
        }
        let Some(continuation) = decision["continuation"].as_str() else {
            break;
        };
        decision = call_watch(Some("general"), Some(continuation.to_owned())).await;
        assert_eq!(decision["outcome"], "attention");
    }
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
async fn watch_attention_returns_continuation_at_budget_and_resumes_in_order() {
    let hub = start_mcp(admin_only(McpMode::ReadOnly)).await;
    let (worker_id, credential, _socket, _connection, task_id) =
        worker_with_claimed_task(&hub, "attention-budget").await;
    let worker_id = protocol::WorkerId::new(worker_id).unwrap();
    let task_id = protocol::TaskId::new(task_id).unwrap();
    let caller = store::access::Coordinator::worker(worker_id, &credential);

    let call_watch = |arguments: Value| {
        let base = hub.base.clone();
        async move {
            let reply = reqwest::Client::new()
                .post(format!("{base}/mcp"))
                .bearer_auth(ADMIN)
                .json(&rpc(
                    1,
                    "tools/call",
                    Some(json!({"name": "myrlet_watch_attention", "arguments": arguments})),
                ))
                .send()
                .await
                .unwrap();
            assert_eq!(reply.status().as_u16(), 200);
            let body: Value = reply.json().await.unwrap();
            assert!(body["result"].get("isError").is_none(), "{body}");
            serde_json::from_str::<Value>(
                body["result"]["content"][0]["text"]
                    .as_str()
                    .expect("decision JSON"),
            )
            .unwrap()
        }
    };

    // Establish the baseline, then seed more than the 64-match budget before waking the watch.
    // Direct store commits publish no events, so all 65 messages exist before the single wake.
    let first_watch = call_watch(json!({"timeout_seconds": 20}));
    let (first, seeded) = tokio::join!(first_watch, async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let base = protocol::now_ms();
        let mut seeded = Vec::new();
        for index in 0..65 {
            let (message, _, replay) = hub
                .store()
                .inbox_create(
                    format!("budget-inbox-{index}"),
                    caller.clone(),
                    protocol::CreateMessageRequest {
                        markdown: format!("Budget backlog {index}"),
                        task_id: task_id.clone(),
                        decision: None,
                    },
                    base + index as i64,
                )
                .await
                .unwrap();
            assert!(!replay);
            seeded.push(message.id);
        }
        hub.state().publish_event(Some(protocol::HubEventEnvelope {
            kind: protocol::EventName::InboxAttentionRequired
                .as_str()
                .to_owned(),
            created_at_ms: protocol::now_ms(),
            payload: json!({}),
        }));
        seeded
    });

    assert_eq!(first["outcome"], "attention");
    let continuation = first["continuation"]
        .as_str()
        .expect("budget exhaustion must return a continuation")
        .to_owned();
    let first_ids: Vec<&str> = first["messages"]
        .as_array()
        .expect("messages array")
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    let expected_first: Vec<&str> = seeded[1..].iter().rev().map(String::as_str).collect();
    assert_eq!(first_ids, expected_first, "{first}");
    assert!(first.get("inboxCursor").is_none(), "{first}");

    let second = call_watch(json!({
        "timeout_seconds": 20,
        "continuation": continuation,
    }))
    .await;
    assert_eq!(second["outcome"], "attention");
    assert!(second.get("continuation").is_none(), "{second}");
    let second_ids: Vec<&str> = second["messages"]
        .as_array()
        .expect("messages array")
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(second_ids, vec![seeded[0].as_str()]);
    let cursor =
        protocol::InboxCursor::decode(second["inboxCursor"].as_str().expect("inbox cursor"))
            .expect("valid inbox cursor");
    assert_eq!(cursor.id, seeded[64]);

    let seen: std::collections::HashSet<&str> =
        first_ids.iter().chain(second_ids.iter()).copied().collect();
    assert_eq!(seen.len(), 65, "every Inbox message must be delivered once");
    for id in &seeded {
        assert!(seen.contains(id.as_str()), "missing seeded message {id}");
    }
}

struct StallCallbackState {
    hits: AtomicUsize,
    release: tokio::sync::watch::Sender<bool>,
}

struct StallCallback {
    url: String,
    state: Arc<StallCallbackState>,
}

impl StallCallback {
    async fn start() -> Self {
        let (release, _) = tokio::sync::watch::channel(false);
        let state = Arc::new(StallCallbackState {
            hits: AtomicUsize::new(0),
            release,
        });
        let app = Router::new()
            .fallback(stall_callback)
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

    fn url_path(&self, path: &str) -> String {
        format!("{}/{path}", self.url)
    }
}

async fn stall_callback(State(state): State<Arc<StallCallbackState>>, body: Bytes) -> Response {
    state.hits.fetch_add(1, Ordering::SeqCst);
    let mut release = state.release.subscribe();
    let _ = release.wait_for(|released| *released).await;
    let challenge = serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|value| {
            value
                .get("challenge")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .expect("verification challenge");
    Json(json!({ "challenge": challenge })).into_response()
}

async fn start_mcp_with_local_callbacks(config: hub::McpConfig, attempt_timeout: Duration) -> Hub {
    crate::common::start_with_config_and_state(
        move |config_ref| config_ref.mcp = config,
        move |state| state.use_local_mcp_event_callbacks_for_test(attempt_timeout),
    )
    .await
}

#[tokio::test]
async fn stalled_event_subscribe_verification_uses_dedicated_capacity() {
    let mock = StallCallback::start().await;
    let hub =
        start_mcp_with_local_callbacks(admin_only(McpMode::ReadOnly), Duration::from_secs(5)).await;
    let command_capacity = hub.state().command_permits.available_permits();
    let verification_capacity = hub.state().event_verification_permits.available_permits();
    assert!(verification_capacity > 0);
    assert!(verification_capacity < command_capacity);

    let mut requests = tokio::task::JoinSet::new();
    for index in 0..verification_capacity + 1 {
        let base = hub.base.clone();
        let callback_url = mock.url_path(&format!("stalled-{index}"));
        let secret = format!(
            "whsec_{}",
            base64::engine::general_purpose::STANDARD.encode([(index + 1) as u8; 32])
        );
        requests.spawn(async move {
            let response = reqwest::Client::new()
                .post(format!("{base}/mcp"))
                .bearer_auth(ADMIN)
                .json(&rpc(
                    1,
                    "events/subscribe",
                    Some(json!({
                        "name": "inbox.attention_required",
                        "arguments": {"space_id": "general"},
                        "delivery": {
                            "mode": "webhook",
                            "url": callback_url,
                            "secret": secret,
                        },
                    })),
                ))
                .send()
                .await
                .unwrap();
            let status = response.status().as_u16();
            let body: Value = response.json().await.unwrap();
            (index, status, body)
        });
    }

    tokio::time::timeout(Duration::from_secs(3), async {
        while mock.state.hits.load(Ordering::SeqCst) < verification_capacity {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("all admitted verification callbacks must reach the stalled receiver");

    let (overflow_index, overflow_status, overflow_body) =
        tokio::time::timeout(Duration::from_secs(2), requests.join_next())
            .await
            .expect("an overflow subscribe must fail without waiting for callback capacity")
            .expect("overflow subscribe task present")
            .expect("overflow subscribe task completes");
    assert_eq!(overflow_status, 200, "overflow {overflow_index}");
    assert_eq!(
        overflow_body["error"]["code"],
        protocol::EVENT_ERROR_RESOURCE_EXHAUSTED,
        "overflow {overflow_index}: {overflow_body}"
    );
    assert_eq!(
        overflow_body["error"]["data"]["limit"],
        "event_verifications"
    );
    assert_eq!(
        overflow_body["error"]["data"]["max"],
        verification_capacity as u64
    );
    assert_eq!(
        mock.state.hits.load(Ordering::SeqCst),
        verification_capacity,
        "an overflow request must not reach the callback"
    );
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity,
        "stalled verification must not retain command permits"
    );
    assert_eq!(
        hub.state().event_verification_permits.available_permits(),
        0
    );
    let listed = post_rpc(&hub, ADMIN, 2, "tools/list", None).await;
    listed.assert_status(200);
    assert!(listed.body.get("error").is_none(), "{}", listed.body);

    mock.state.release.send_replace(true);
    let mut succeeded = 0;
    while let Some(completed) = tokio::time::timeout(Duration::from_secs(5), requests.join_next())
        .await
        .expect("admitted subscribes must finish after callback release")
    {
        let (index, status, body) = completed.expect("subscribe task completes");
        assert_eq!(status, 200, "subscribe {index}: {body}");
        assert!(body.get("error").is_none(), "subscribe {index}: {body}");
        assert!(body["result"]["id"].is_string(), "{body}");
        succeeded += 1;
    }
    assert_eq!(succeeded, verification_capacity);
    assert_eq!(
        hub.store()
            .list_mcp_event_subscriptions()
            .await
            .unwrap()
            .len(),
        verification_capacity
    );
    assert_eq!(
        hub.state().command_permits.available_permits(),
        command_capacity
    );
    assert_eq!(
        hub.state().event_verification_permits.available_permits(),
        verification_capacity
    );
}
