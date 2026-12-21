//! Durable MCP Events subscriptions, occurrences, delivery state, and signing-secret storage.

use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;

use flate2::read::GzDecoder;
use protocol::{
    CreateMessageRequest, CreateSpaceMessageRequest, CreateSpaceRequest, EventFilter, EventName,
    EventPrincipalKind, EventScope, InboxChoice, InboxDecision, LifecycleEvent, RoundEndReason,
    SpaceId, TaskDefinition, UpdateSecurityTrustRequest, WebhookSigningKey, WorkerId,
};
use serde_json::{json, Value};
use store::access::Coordinator;
use store::chat::SpaceMessagePreparation;
use store::{DeliveryOutcome, HubStore, NewSubscription, StoreError};
use tar::Archive;

use crate::support::*;

const EVENT_TTL_MS: i64 = 86_400_000;
const CALLBACK_URL: &str = "https://receiver.example.test/mcp-events/callback";
const PRINCIPAL_ID: &str = "adm_events";

fn signing_key(byte: u8) -> WebhookSigningKey {
    WebhookSigningKey::from_bytes(vec![byte; 32]).unwrap()
}

fn def(choices: bool) -> InboxDecision {
    InboxDecision {
        choices: if choices {
            vec![InboxChoice {
                id: "go".to_owned(),
                label: "Go".to_owned(),
            }]
        } else {
            Vec::new()
        },
    }
}

async fn subscribe_at(
    store: &HubStore,
    event: EventName,
    arguments: Value,
    url: &str,
    signing_key: WebhookSigningKey,
    expires_at_ms: i64,
    now_ms: i64,
) -> String {
    let filter = EventFilter::parse(event, &arguments).unwrap();
    let id =
        protocol::subscription_id(EventPrincipalKind::Admin, PRINCIPAL_ID, event, &filter, url);
    store
        .put_mcp_event_subscription(
            NewSubscription {
                id: id.clone(),
                principal_kind: EventPrincipalKind::Admin,
                principal_id: PRINCIPAL_ID.to_owned(),
                event_name: event,
                filter,
                callback_url: url.to_owned(),
                signing_key,
                expires_at_ms,
            },
            now_ms,
        )
        .await
        .unwrap();
    id
}

async fn claimed_task_in_general(store: &HubStore, key: &str) -> (WorkerId, String, TaskId) {
    let (worker_id, credential) = enrolled(store).await;
    let mut definition: TaskDefinition = definition("MCP Events source Task");
    definition.space_id = SpaceId::new("general");
    let task = submit(store, key, definition).await;
    store
        .claim_task(worker_id.clone(), claim(&task.id), T0)
        .await
        .unwrap();
    (worker_id, credential, task.id)
}

async fn post_chat(
    store: &HubStore,
    caller: Coordinator,
    markdown: &str,
    from_task_id: Option<TaskId>,
    decision: Option<InboxDecision>,
    key: &str,
    now_ms: i64,
) -> protocol::SpaceMessage {
    let request = CreateSpaceMessageRequest {
        markdown: markdown.to_owned(),
        from_task_id,
        decision,
    };
    let plan = match store
        .space_message_preflight(
            key.to_owned(),
            caller.clone(),
            SpaceId::new("general"),
            request,
        )
        .await
        .unwrap()
    {
        SpaceMessagePreparation::Ready(plan) => plan,
        SpaceMessagePreparation::Replay(message) => return message,
    };
    store
        .space_message_record(
            key.to_owned(),
            caller,
            protocol::generate_message_id(),
            plan,
            Vec::new(),
            now_ms,
        )
        .await
        .unwrap()
        .0
}

async fn deliver_all(store: &HubStore, now_ms: i64) -> Vec<(String, Value)> {
    let claimed = store
        .claim_due_mcp_event_deliveries(now_ms, 16, 30_000, 4)
        .await
        .unwrap();
    let mut deliveries = Vec::new();
    for delivery in claimed {
        let subscription_id = delivery.subscription_id.clone();
        let body: Value = serde_json::from_slice(&delivery.body).unwrap();
        store
            .record_mcp_event_delivery_outcome(
                delivery.subscription_id.clone(),
                delivery.event_id.clone(),
                DeliveryOutcome::Delivered,
                now_ms,
            )
            .await
            .unwrap();
        deliveries.push((subscription_id, body));
    }
    deliveries
}

#[tokio::test]
async fn inbox_occurrence_is_atomic_deduplicated_and_readable() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential, task_id) = claimed_task_in_general(&store, "inbox-task").await;
    let subscription = subscribe_at(
        &store,
        EventName::InboxAttentionRequired,
        json!({"space_id": "general"}),
        CALLBACK_URL,
        signing_key(1),
        T0 + EVENT_TTL_MS,
        T0,
    )
    .await;
    let request = CreateMessageRequest {
        markdown: "private markdown body".to_owned(),
        task_id: task_id.clone(),
        decision: Some(def(true)),
    };
    let caller = Coordinator::worker(worker_id.clone(), &credential);
    let (message, _, replay) = store
        .inbox_create("inbox-key".into(), caller.clone(), request.clone(), T0)
        .await
        .unwrap();
    assert!(!replay);
    let (again, _, replay) = store
        .inbox_create("inbox-key".into(), caller, request, T0)
        .await
        .unwrap();
    assert!(replay, "an exact Inbox replay emits no second occurrence");
    assert_eq!(again.id, message.id);

    let claimed = store
        .claim_due_mcp_event_deliveries(T0, 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    let delivery = &claimed[0];
    assert_eq!(delivery.subscription_id, subscription);
    assert_eq!(
        delivery.event_id,
        protocol::occurrence_id(EventName::InboxAttentionRequired, &[message.id.as_str()])
    );
    let body: Value = serde_json::from_slice(&delivery.body).unwrap();
    assert_eq!(body["name"], "inbox.attention_required");
    assert_eq!(body["data"]["message_id"], message.id);
    assert_eq!(body["data"]["task_id"], task_id.as_str());
    assert_eq!(body["data"]["space_id"], "general");
    assert_eq!(body["data"]["attention_kind"], "decision_request");
    assert_eq!(body["cursor"], Value::Null);
    assert!(!String::from_utf8_lossy(&delivery.body).contains("private markdown body"));

    // The safe message ID read-back path reaches the existing Admin Inbox read API.
    let read_back = store
        .inbox_get(Coordinator::Admin, message.id.clone())
        .await
        .unwrap();
    assert_eq!(read_back.markdown, "private markdown body");
    assert_eq!(read_back.task_id, task_id);

    store
        .record_mcp_event_delivery_outcome(
            delivery.subscription_id.clone(),
            delivery.event_id.clone(),
            DeliveryOutcome::Delivered,
            T0,
        )
        .await
        .unwrap();
    assert!(store
        .claim_due_mcp_event_deliveries(T0 + 1, 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn chat_owner_mention_emits_distinct_chat_and_inbox_occurrences() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential, task_id) = claimed_task_in_general(&store, "chat-task").await;
    let chat_sub = subscribe_at(
        &store,
        EventName::ChatOwnerMentioned,
        json!({"space_id": "general"}),
        CALLBACK_URL,
        signing_key(2),
        T0 + EVENT_TTL_MS,
        T0,
    )
    .await;
    let inbox_sub = subscribe_at(
        &store,
        EventName::InboxAttentionRequired,
        json!({"space_id": "general"}),
        CALLBACK_URL,
        signing_key(2),
        T0 + EVENT_TTL_MS,
        T0,
    )
    .await;
    let caller = Coordinator::worker(worker_id.clone(), &credential);
    let message = post_chat(
        &store,
        caller,
        "please @owner review this",
        Some(task_id.clone()),
        Some(def(true)),
        "chat-key-1",
        T0,
    )
    .await;

    let deliveries = deliver_all(&store, T0).await;
    assert_eq!(
        deliveries.len(),
        2,
        "a Task-sender mention that enters the Inbox emits one occurrence of each event name"
    );
    let mut by_name: HashMap<String, Value> = HashMap::new();
    let mut subscriptions = Vec::new();
    for (subscription_id, body) in deliveries {
        subscriptions.push(subscription_id);
        by_name.insert(body["name"].as_str().unwrap().to_owned(), body);
    }
    assert!(subscriptions.contains(&chat_sub), "{subscriptions:?}");
    assert!(subscriptions.contains(&inbox_sub), "{subscriptions:?}");
    let chat = &by_name["chat.owner_mentioned"];
    assert_eq!(chat["data"]["message_id"], message.id);
    assert_eq!(chat["data"]["task_id"], task_id.as_str());
    assert_eq!(chat["data"]["mentions"], json!(["owner"]));
    assert!(!chat.to_string().contains("please @owner review this"));
    let inbox = &by_name["inbox.attention_required"];
    assert_eq!(inbox["data"]["message_id"], message.id);
    assert_eq!(inbox["data"]["attention_kind"], "decision_request");

    // Read-back path: the Space Chat page exposes the safe message ID.
    let page = store
        .space_message_list(Coordinator::Admin, SpaceId::new("general"), 20, None)
        .await
        .unwrap();
    assert!(page.messages.iter().any(|entry| entry.id == message.id));

    // A standalone Admin @admin mention emits Chat only, with a null Task ID.
    let standalone = post_chat(
        &store,
        Coordinator::Admin,
        "standalone @admin ping",
        None,
        None,
        "chat-key-2",
        T0 + 1,
    )
    .await;
    let deliveries = deliver_all(&store, T0 + 1).await;
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].1["name"], "chat.owner_mentioned");
    assert_eq!(deliveries[0].1["data"]["message_id"], standalone.id);
    assert_eq!(deliveries[0].1["data"]["task_id"], Value::Null);
}

#[tokio::test]
async fn task_lifecycle_events_emit_once_on_the_first_terminal_transition() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential, task_id) = claimed_task_in_general(&store, "fail-task").await;
    let failed_sub = subscribe_at(
        &store,
        EventName::TaskFailed,
        json!({"task_id": task_id.as_str()}),
        CALLBACK_URL,
        signing_key(3),
        T0 + EVENT_TTL_MS,
        T0,
    )
    .await;
    let _finished_sub = subscribe_at(
        &store,
        EventName::TaskFinished,
        json!({"task_id": task_id.as_str()}),
        CALLBACK_URL,
        signing_key(3),
        T0 + EVENT_TTL_MS,
        T0,
    )
    .await;
    let terminated = report(
        1,
        T0,
        LifecycleEvent::Terminated {
            diagnostic: "worker exited".to_owned(),
        },
    );
    store
        .report_lifecycle(worker_id.clone(), task_id.clone(), terminated.clone(), T0)
        .await
        .unwrap();
    let duplicate = store
        .report_lifecycle(worker_id.clone(), task_id.clone(), terminated, T0)
        .await
        .unwrap()
        .0;
    assert!(duplicate.duplicate, "exact retry is a duplicate report");
    store
        .report_lifecycle(worker_id.clone(), task_id.clone(), finish_at(2, T0), T0)
        .await
        .unwrap();

    let claimed = store
        .claim_due_mcp_event_deliveries(T0, 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(
        claimed.len(),
        1,
        "failed emits; a later Finish emits nothing"
    );
    assert_eq!(claimed[0].subscription_id, failed_sub);
    let body: Value = serde_json::from_slice(&claimed[0].body).unwrap();
    assert_eq!(body["name"], "task.failed");
    assert_eq!(body["data"]["task_id"], task_id.as_str());
    assert_eq!(body["data"]["space_id"], "general");
    assert_eq!(body["data"]["failure_category"], "terminated");
    store
        .record_mcp_event_delivery_outcome(
            claimed[0].subscription_id.clone(),
            claimed[0].event_id.clone(),
            DeliveryOutcome::Delivered,
            T0,
        )
        .await
        .unwrap();

    // A finished Task emits task.finished once on its authoritative Finish transition.
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential, task_id) = claimed_task_in_general(&store, "finish-task").await;
    let finished_sub = subscribe_at(
        &store,
        EventName::TaskFinished,
        json!({"task_id": task_id.as_str()}),
        CALLBACK_URL,
        signing_key(3),
        T0 + EVENT_TTL_MS,
        T0,
    )
    .await;
    store
        .report_lifecycle(worker_id.clone(), task_id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker_id.clone(),
            task_id.clone(),
            report(
                2,
                T0,
                LifecycleEvent::Settle {
                    round_number: 1,
                    reason: RoundEndReason::Closed,
                },
            ),
            T0,
        )
        .await
        .unwrap();
    let finish = finish_at(3, T0);
    store
        .report_lifecycle(worker_id.clone(), task_id.clone(), finish.clone(), T0)
        .await
        .unwrap();
    let duplicate = store
        .report_lifecycle(worker_id, task_id.clone(), finish, T0)
        .await
        .unwrap()
        .0;
    assert!(duplicate.duplicate);
    let claimed = store
        .claim_due_mcp_event_deliveries(T0, 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].subscription_id, finished_sub);
    let body: Value = serde_json::from_slice(&claimed[0].body).unwrap();
    assert_eq!(body["name"], "task.finished");
    assert_eq!(body["data"]["task_id"], task_id.as_str());
}

#[tokio::test]
async fn worker_pending_approval_emits_for_pending_pairing_only() {
    let store = HubStore::open_in_memory().unwrap();
    let subscription = subscribe_at(
        &store,
        EventName::WorkerPendingApproval,
        json!({}),
        CALLBACK_URL,
        signing_key(4),
        T0 + EVENT_TTL_MS,
        T0,
    )
    .await;
    let (worker_id, _credential) = pair(&store).await;
    let claimed = store
        .claim_due_mcp_event_deliveries(T0, 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].subscription_id, subscription);
    let first: Value = serde_json::from_slice(&claimed[0].body).unwrap();
    assert_eq!(first["name"], "worker.pending_approval");
    assert_eq!(first["data"]["worker_id"], worker_id.as_str());
    let first_event_id = first["eventId"].as_str().unwrap().to_owned();
    store
        .record_mcp_event_delivery_outcome(
            claimed[0].subscription_id.clone(),
            claimed[0].event_id.clone(),
            DeliveryOutcome::Delivered,
            T0,
        )
        .await
        .unwrap();

    store
        .approve_worker(worker_id.clone(), T0 + 1)
        .await
        .unwrap();
    assert!(store
        .claim_due_mcp_event_deliveries(T0 + 1, 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());

    // Re-pairing an already enrolled Worker is refused and emits nothing.
    let issued = store
        .create_enrollment_code(Some(600), None, T0 + 2)
        .await
        .unwrap();
    let error = store
        .redeem_pairing_code(
            pair_request_for(issued.enrollment_code, worker_id.as_str()),
            T0 + 2,
        )
        .await;
    assert!(
        matches!(error, Err(StoreError::InvalidInput(_))),
        "{error:?}"
    );
    assert!(store
        .claim_due_mcp_event_deliveries(T0 + 2, 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());

    // A revoked Worker may pair again; the fresh pairing is a distinct occurrence.
    store
        .revoke_worker(worker_id.clone(), T0 + 3)
        .await
        .unwrap();
    let issued = store
        .create_enrollment_code(Some(600), None, T0 + 3)
        .await
        .unwrap();
    store
        .redeem_pairing_code(
            pair_request_for(issued.enrollment_code, worker_id.as_str()),
            T0 + 3,
        )
        .await
        .unwrap();
    let claimed = store
        .claim_due_mcp_event_deliveries(T0 + 3, 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    let second: Value = serde_json::from_slice(&claimed[0].body).unwrap();
    assert_ne!(second["eventId"].as_str().unwrap(), first_event_id);
    store
        .record_mcp_event_delivery_outcome(
            claimed[0].subscription_id.clone(),
            claimed[0].event_id.clone(),
            DeliveryOutcome::Delivered,
            T0 + 3,
        )
        .await
        .unwrap();

    // When approval is not required, pairing emits no pending-approval occurrence.
    store
        .update_settings(
            UpdateSecurityTrustRequest {
                require_worker_approval: Some(false),
            },
            T0 + 4,
        )
        .await
        .unwrap();
    let issued = store
        .create_enrollment_code(Some(600), None, T0 + 4)
        .await
        .unwrap();
    store
        .redeem_pairing_code(pair_request_for(issued.enrollment_code, OTHER), T0 + 4)
        .await
        .unwrap();
    assert!(store
        .claim_due_mcp_event_deliveries(T0 + 4, 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn subscriptions_refresh_expire_revoke_and_recheck_visibility() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential, task_id) = claimed_task_in_general(&store, "visible-task").await;
    store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("other"),
                name: "Other".to_owned(),
            },
            T0,
        )
        .await
        .unwrap();

    let event = EventName::InboxAttentionRequired;
    let filter = EventFilter::parse(event, &json!({"space_id": "general"})).unwrap();
    let id = protocol::subscription_id(
        EventPrincipalKind::Admin,
        PRINCIPAL_ID,
        event,
        &filter,
        CALLBACK_URL,
    );
    let input = |expires_at_ms: i64, key: WebhookSigningKey| NewSubscription {
        id: id.clone(),
        principal_kind: EventPrincipalKind::Admin,
        principal_id: PRINCIPAL_ID.to_owned(),
        event_name: event,
        filter: filter.clone(),
        callback_url: CALLBACK_URL.to_owned(),
        signing_key: key,
        expires_at_ms,
    };
    let created = store
        .put_mcp_event_subscription(input(T0 + 1_000, signing_key(5)), T0)
        .await
        .unwrap();
    assert_eq!(created.secret_version, 1);
    assert_eq!(created.created_at_ms, T0);
    let refreshed = store
        .put_mcp_event_subscription(input(T0 + 2_000, signing_key(5)), T0 + 100)
        .await
        .unwrap();
    assert_eq!(
        refreshed.secret_version, 1,
        "same key keeps the secret version"
    );
    assert_eq!(refreshed.expires_at_ms, T0 + 2_000);
    assert_eq!(refreshed.created_at_ms, T0);
    assert!(store
        .mcp_event_subscription_secret_matches(id.clone(), signing_key(5), T0 + 100)
        .await
        .unwrap());
    assert!(!store
        .mcp_event_subscription_secret_matches(id.clone(), signing_key(6), T0 + 100)
        .await
        .unwrap());

    let rotated = store
        .put_mcp_event_subscription(input(T0 + 3_000, signing_key(6)), T0 + 200)
        .await
        .unwrap();
    assert_eq!(rotated.secret_version, 2);
    assert!(!store
        .mcp_event_subscription_secret_matches(id.clone(), signing_key(5), T0 + 200)
        .await
        .unwrap());
    assert!(store
        .mcp_event_subscription_secret_matches(id.clone(), signing_key(6), T0 + 200)
        .await
        .unwrap());

    assert!(store
        .mcp_event_filter_targets_visible(filter.clone())
        .await
        .unwrap());
    let space_and_task = EventFilter::parse(
        event,
        &json!({"space_id": "general", "task_id": task_id.as_str()}),
    )
    .unwrap();
    assert!(store
        .mcp_event_filter_targets_visible(space_and_task.clone())
        .await
        .unwrap());
    let mismatched = EventFilter::parse(
        event,
        &json!({"space_id": "other", "task_id": task_id.as_str()}),
    )
    .unwrap();
    assert!(!store
        .mcp_event_filter_targets_visible(mismatched)
        .await
        .unwrap());
    assert!(!store
        .mcp_event_filter_targets_visible(
            EventFilter::parse(event, &json!({"space_id": "missing"})).unwrap()
        )
        .await
        .unwrap());
    assert!(!store
        .mcp_event_filter_targets_visible(
            EventFilter::parse(
                EventName::WorkerPendingApproval,
                &json!({"worker_id": "9999999999999999"})
            )
            .unwrap()
        )
        .await
        .unwrap());

    let scope = |space: Option<&str>, task: Option<&str>, worker: Option<&WorkerId>| EventScope {
        space_id: space.map(SpaceId::new),
        task_id: task.map(|id| TaskId::new(id).unwrap()),
        worker_id: worker.cloned(),
    };
    assert!(store
        .mcp_event_scope_visible(scope(Some("general"), None, None))
        .await
        .unwrap());
    assert!(store
        .mcp_event_scope_visible(scope(Some("general"), Some(task_id.as_str()), None))
        .await
        .unwrap());
    assert!(!store
        .mcp_event_scope_visible(scope(Some("other"), Some(task_id.as_str()), None))
        .await
        .unwrap());
    assert!(store
        .mcp_event_scope_visible(scope(None, None, Some(&worker_id)))
        .await
        .unwrap());
    assert!(!store
        .mcp_event_scope_visible(EventScope::default())
        .await
        .unwrap());

    // Revoked Workers remain readable in the Admin roster, so their scope stays visible.
    store
        .revoke_worker(worker_id.clone(), T0 + 300)
        .await
        .unwrap();
    assert!(store
        .mcp_event_scope_visible(scope(None, None, Some(&worker_id)))
        .await
        .unwrap());

    // Expiry is evaluated against the occurrence commit time when matching.
    let expiring = subscribe_at(
        &store,
        EventName::ChatOwnerMentioned,
        json!({"space_id": "general"}),
        CALLBACK_URL,
        signing_key(7),
        T0 + 100,
        T0,
    )
    .await;
    assert!(!expiring.is_empty());
    post_chat(
        &store,
        Coordinator::Admin,
        "too late @owner",
        None,
        None,
        "late-chat",
        T0 + 101,
    )
    .await;
    assert!(store
        .claim_due_mcp_event_deliveries(T0 + 101, 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());

    // Unsubscribe revokes and suppresses pending deliveries idempotently and owner-scoped.
    post_chat(
        &store,
        Coordinator::Admin,
        "pending @owner",
        None,
        None,
        "pending-chat",
        T0 + 50,
    )
    .await;
    // The expiring subscription is active at T0+50, so this occurrence is pending.
    let pending = store
        .claim_due_mcp_event_deliveries(T0 + 50, 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].subscription_id, expiring);
    store
        .record_mcp_event_delivery_outcome(
            pending[0].subscription_id.clone(),
            pending[0].event_id.clone(),
            DeliveryOutcome::Retry {
                next_attempt_at_ms: T0 + 200,
            },
            T0 + 50,
        )
        .await
        .unwrap();

    let wrong_owner = store
        .revoke_mcp_event_subscription(
            EventPrincipalKind::Admin,
            "someone_else".to_owned(),
            expiring.clone(),
            T0 + 60,
        )
        .await
        .unwrap();
    assert!(!wrong_owner);
    assert!(store
        .revoke_mcp_event_subscription(
            EventPrincipalKind::Admin,
            PRINCIPAL_ID.to_owned(),
            expiring.clone(),
            T0 + 60,
        )
        .await
        .unwrap());
    assert!(!store
        .revoke_mcp_event_subscription(
            EventPrincipalKind::Admin,
            PRINCIPAL_ID.to_owned(),
            expiring.clone(),
            T0 + 61,
        )
        .await
        .unwrap());
    assert!(store
        .claim_due_mcp_event_deliveries(T0 + 61, 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());
    post_chat(
        &store,
        Coordinator::Admin,
        "after revoke @owner",
        None,
        None,
        "revoked-chat",
        T0 + 70,
    )
    .await;
    assert!(store
        .claim_due_mcp_event_deliveries(T0 + 70, 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());

    // Re-subscribing reactivates the deterministic identity after unsubscribe.
    let reactivated = store
        .put_mcp_event_subscription(input(T0 + 10_000, signing_key(8)), T0 + 80)
        .await
        .unwrap();
    assert!(reactivated.revoked_at_ms.is_none());
    assert_eq!(reactivated.secret_version, 3);
}

#[tokio::test]
async fn delivery_leases_retries_attempts_and_immutable_body() {
    let store = HubStore::open_in_memory().unwrap();
    let subscription = subscribe_at(
        &store,
        EventName::ChatOwnerMentioned,
        json!({"space_id": "general"}),
        CALLBACK_URL,
        signing_key(9),
        T0 + EVENT_TTL_MS,
        T0,
    )
    .await;
    post_chat(
        &store,
        Coordinator::Admin,
        "immutable @owner",
        None,
        None,
        "immutable-chat",
        T0,
    )
    .await;

    let first = store
        .claim_due_mcp_event_deliveries(T0, 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].subscription_id, subscription);
    assert_eq!(first[0].attempts, 1);
    let original_body = first[0].body.clone();
    let original_event_id = first[0].event_id.clone();
    assert!(first[0].signing_key.is_some());
    assert!(
        store
            .claim_due_mcp_event_deliveries(T0, 16, 30_000, 4)
            .await
            .unwrap()
            .is_empty(),
        "the active lease prevents a second claim"
    );
    store
        .record_mcp_event_delivery_outcome(
            subscription.clone(),
            original_event_id.clone(),
            DeliveryOutcome::Retry {
                next_attempt_at_ms: T0 + 1_000,
            },
            T0,
        )
        .await
        .unwrap();
    assert!(store
        .claim_due_mcp_event_deliveries(T0 + 999, 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());
    let second = store
        .claim_due_mcp_event_deliveries(T0 + 1_000, 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].attempts, 2);
    assert_eq!(
        second[0].body, original_body,
        "retries reuse exact body bytes"
    );
    assert_eq!(second[0].event_id, original_event_id);

    // Claims 3 and 4 exhaust the bounded four-attempt schedule.
    for (attempt, now_ms) in [(3, T0 + 2_000), (4, T0 + 3_000)] {
        store
            .record_mcp_event_delivery_outcome(
                subscription.clone(),
                original_event_id.clone(),
                DeliveryOutcome::Retry {
                    next_attempt_at_ms: now_ms,
                },
                now_ms,
            )
            .await
            .unwrap();
        let claimed = store
            .claim_due_mcp_event_deliveries(now_ms, 16, 30_000, 4)
            .await
            .unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].attempts, attempt);
        assert_eq!(claimed[0].body, original_body);
    }
    store
        .record_mcp_event_delivery_outcome(
            subscription.clone(),
            original_event_id.clone(),
            DeliveryOutcome::Retry {
                next_attempt_at_ms: T0 + 4_000,
            },
            T0 + 3_000,
        )
        .await
        .unwrap();
    assert!(
        store
            .claim_due_mcp_event_deliveries(T0 + 4_000, 16, 30_000, 4)
            .await
            .unwrap()
            .is_empty(),
        "attempt 5 is refused and the row becomes terminal failed"
    );
    assert!(store
        .claim_due_mcp_event_deliveries(T0 + 5_000, 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());

    // A success or explicit suppression ends all further delivery attempts.
    let store = HubStore::open_in_memory().unwrap();
    let subscription = subscribe_at(
        &store,
        EventName::ChatOwnerMentioned,
        json!({"space_id": "general"}),
        CALLBACK_URL,
        signing_key(9),
        T0 + EVENT_TTL_MS,
        T0,
    )
    .await;
    post_chat(
        &store,
        Coordinator::Admin,
        "first @owner",
        None,
        None,
        "first-chat",
        T0,
    )
    .await;
    post_chat(
        &store,
        Coordinator::Admin,
        "second @owner",
        None,
        None,
        "second-chat",
        T0,
    )
    .await;
    let claimed = store
        .claim_due_mcp_event_deliveries(T0, 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 2);
    store
        .record_mcp_event_delivery_outcome(
            claimed[0].subscription_id.clone(),
            claimed[0].event_id.clone(),
            DeliveryOutcome::Delivered,
            T0,
        )
        .await
        .unwrap();
    let suppressed = store
        .suppress_mcp_event_subscription_deliveries(subscription, "test_suppressed".to_owned(), T0)
        .await
        .unwrap();
    assert_eq!(suppressed, 1);
    assert!(store
        .claim_due_mcp_event_deliveries(T0 + 1, 16, 30_000, 4)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn secrets_are_encrypted_excluded_from_backups_and_reopen_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let hub_dir = root.path().join("hub");
    let db_path = hub_dir.join("hub.sqlite");
    let store = HubStore::open(&db_path).unwrap();
    let key_path = hub_dir.join("mcp-events.key");
    assert_eq!(
        std::fs::metadata(&key_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let master_key = std::fs::read(&key_path).unwrap();
    assert_eq!(master_key.len(), 32);

    let raw_secret = vec![0x5a_u8; 32];
    let key = WebhookSigningKey::from_bytes(raw_secret.clone()).unwrap();
    let subscription = subscribe_at(
        &store,
        EventName::ChatOwnerMentioned,
        json!({"space_id": "general"}),
        CALLBACK_URL,
        key.clone(),
        protocol::now_ms() + EVENT_TTL_MS,
        protocol::now_ms(),
    )
    .await;
    post_chat(
        &store,
        Coordinator::Admin,
        "secret at rest @owner",
        None,
        None,
        "secret-chat",
        protocol::now_ms(),
    )
    .await;

    {
        let connection = rusqlite::Connection::open(&db_path).unwrap();
        let (nonce, ciphertext, version): (Vec<u8>, Vec<u8>, i64) = connection
            .query_row(
                "SELECT secret_nonce, secret_ciphertext, secret_version \
                 FROM mcp_event_subscriptions WHERE id = ?1",
                [subscription.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(nonce.len(), 12);
        assert_ne!(ciphertext, raw_secret, "the signing key is sealed at rest");
        assert!(ciphertext.len() >= raw_secret.len() + 16);
        assert_eq!(version, 1);
        assert!(
            !String::from_utf8_lossy(&ciphertext)
                .contains("WlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlpaWlp"),
            "the encoded signing key must not appear in the sealed row"
        );
    }

    let backup_path = root.path().join("hub-backup.tar.gz");
    let summary = store::backup::create_backup(&hub_dir, &backup_path, T0).unwrap();
    assert!(summary.files >= 1);
    let mut entries: HashMap<String, Vec<u8>> = HashMap::new();
    let decoder = GzDecoder::new(std::fs::File::open(&backup_path).unwrap());
    let mut archive = Archive::new(decoder);
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        entries.insert(path, bytes);
    }
    assert!(entries.contains_key("hub.sqlite"), "{:?}", entries.keys());
    assert!(
        !entries.contains_key("mcp-events.key"),
        "{:?}",
        entries.keys()
    );
    for bytes in entries.values() {
        assert_ne!(bytes, &master_key, "the master key must not enter a backup");
    }
    let manifest: Value = serde_json::from_slice(&entries["manifest.json"]).unwrap();
    let excluded: Vec<&str> = manifest["excluded"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert!(excluded.contains(&"mcp-events.key"), "{excluded:?}");

    // Restart recovery: the persisted key reopens the pending delivery exactly.
    drop(store);
    let store = HubStore::open(&db_path).unwrap();
    let claimed = store
        .claim_due_mcp_event_deliveries(protocol::now_ms(), 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    let delivery = claimed.into_iter().next().unwrap();
    assert!(delivery.signing_key.as_ref().unwrap().matches(&key));
    let body = delivery.body.clone();
    store
        .record_mcp_event_delivery_outcome(
            delivery.subscription_id.clone(),
            delivery.event_id.clone(),
            DeliveryOutcome::Delivered,
            protocol::now_ms(),
        )
        .await
        .unwrap();

    // A pending delivery under a lost/replaced master key retains its body but yields no key.
    post_chat(
        &store,
        Coordinator::Admin,
        "wrong key @owner",
        None,
        None,
        "wrong-key-chat",
        protocol::now_ms(),
    )
    .await;
    drop(store);
    std::fs::write(&key_path, [0x77_u8; 32]).unwrap();
    let store = HubStore::open(&db_path).unwrap();
    let claimed = store
        .claim_due_mcp_event_deliveries(protocol::now_ms(), 16, 30_000, 4)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    assert!(claimed[0].signing_key.is_none());
    assert_ne!(claimed[0].body, body);
    let body: Value = serde_json::from_slice(&claimed[0].body).unwrap();
    assert_eq!(body["name"], "chat.owner_mentioned");
    assert!(body["data"]["message_id"].as_str().is_some());
}
