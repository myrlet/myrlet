//! Focused protocol contracts for event occurrences, MCP event frames, webhook payloads,
//! and canonical URL/origin validation.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use protocol::{
    canonical_origin, clamp_event_subscription_ttl_ms, format_rfc3339_utc,
    is_event_subscription_id, is_webhook_header_name, is_webhook_header_value,
    load_admin_hub_origin, mcp_notification_frame, mcp_resync_frame, occurrence_id,
    subscription_id, validate_webhook_headers, CreateWebhookRequest, DeleteWebhookResponse,
    EventFilter, EventName, EventOccurrence, EventPrincipalKind, EventWebhookBody,
    EventWebhookData, HubStreamEvent, InboxDecision, InboxMessage, MessageSenderKind,
    MessageVisibility, SpaceId, SpaceMessage, TaskId, UpdateWebhookRequest, WebhookHeadersPatch,
    WorkerId, EVENT_RESYNC_REQUIRED, MAX_EVENT_SUBSCRIPTION_TTL_MS, MAX_WEBHOOK_HEADER_NAME_BYTES,
    MAX_WEBHOOK_HEADER_VALUE_BYTES, MIN_EVENT_SUBSCRIPTION_TTL_MS,
};
use serde_json::{json, Value};

const TASK: &str = "0000000000000001";
const WORKER: &str = "0000000000000002";
const MESSAGE: &str = "msg_00000000000000000000000000000001";
const TS_MS: i64 = 1_797_843_350_303;

fn task_id() -> TaskId {
    TaskId::new(TASK).unwrap()
}

fn worker_id() -> WorkerId {
    WorkerId::new(WORKER).unwrap()
}

fn space_id() -> SpaceId {
    SpaceId::new("general")
}

fn inbox_message(decision: Option<InboxDecision>) -> InboxMessage {
    InboxMessage {
        id: MESSAGE.to_owned(),
        sender_worker_id: worker_id(),
        task_id: task_id(),
        markdown: "private body".to_owned(),
        created_at_ms: 1,
        read_at_ms: None,
        decision,
        answer: None,
        withdrawn_at_ms: None,
    }
}

fn space_message(mentions: &[&str], task: Option<TaskId>, in_inbox: bool) -> SpaceMessage {
    SpaceMessage {
        id: MESSAGE.to_owned(),
        space_id: space_id(),
        sender_kind: MessageSenderKind::Task,
        sender_worker_id: Some(worker_id()),
        task_id: task,
        markdown: "private body".to_owned(),
        created_at_ms: 1,
        decision: None,
        answer: None,
        withdrawn_at_ms: None,
        mentions: mentions.iter().map(|m| (*m).to_owned()).collect(),
        deliveries: Vec::new(),
        in_inbox,
        visibility: MessageVisibility::Space,
    }
}

fn standalone_owner_message() -> SpaceMessage {
    let mut message = space_message(&["admin"], None, false);
    message.sender_kind = MessageSenderKind::Owner;
    message
}

fn sample_occurrences() -> Vec<EventOccurrence> {
    vec![
        EventOccurrence::inbox_attention(&inbox_message(None), space_id(), TS_MS),
        EventOccurrence::inbox_attention(
            &inbox_message(Some(InboxDecision::default())),
            space_id(),
            TS_MS,
        ),
        EventOccurrence::inbox_attention_from_space_message(
            &space_message(&["owner"], Some(task_id()), true),
            TS_MS,
        )
        .unwrap(),
        EventOccurrence::chat_owner_mentioned(
            &space_message(&["owner"], Some(task_id()), false),
            TS_MS,
        ),
        EventOccurrence::chat_owner_mentioned(&standalone_owner_message(), TS_MS),
        EventOccurrence::task_failed(space_id(), task_id(), TS_MS),
        EventOccurrence::task_finished(space_id(), task_id(), TS_MS),
        EventOccurrence::worker_pending_approval(worker_id(), "pairing-a", TS_MS),
        EventOccurrence::worker_offline(worker_id(), TS_MS),
    ]
}

fn occurrence_body(occurrence: &EventOccurrence) -> Value {
    serde_json::from_slice(&occurrence.encode_webhook_body().unwrap()).unwrap()
}

fn assert_event_id_shape(id: &str) {
    let hex = id.strip_prefix("evt_").expect("evt_ prefix");
    assert_eq!(hex.len(), 32);
    assert!(hex
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')));
}

fn assert_webhook_envelope(body: &Value, event_id: &str, name: &str, timestamp: &str) {
    assert_event_id_shape(event_id);
    let object = body.as_object().expect("webhook body object");
    assert_eq!(object.len(), 6);
    for field in [
        "eventId",
        "name",
        "timestamp",
        "data",
        "cursor",
        "onboardingHint",
    ] {
        assert!(object.contains_key(field), "missing {field}");
    }
    assert_eq!(body["eventId"], event_id);
    assert_eq!(body["name"], name);
    assert_eq!(body["timestamp"], timestamp);
    assert_eq!(body["cursor"], Value::Null);
    assert!(body["onboardingHint"]
        .as_str()
        .is_some_and(|hint| hint.contains("prompt:hub")));
}

fn webhook_data_event_name(data: &EventWebhookData) -> &'static str {
    match data {
        EventWebhookData::InboxAttentionRequired { .. } => "inbox.attention_required",
        EventWebhookData::ChatOwnerMentioned { .. } => "chat.owner_mentioned",
        EventWebhookData::TaskFailed { .. } => "task.failed",
        EventWebhookData::TaskFinished { .. } => "task.finished",
        EventWebhookData::WorkerPendingApproval { .. } => "worker.pending_approval",
        EventWebhookData::WorkerOffline { .. } => "worker.offline",
    }
}

fn subscription_id_for(
    kind: EventPrincipalKind,
    principal: &str,
    name: EventName,
    filter: &EventFilter,
    url: &str,
) -> String {
    subscription_id(kind, principal, name, filter, url)
}

#[test]
fn occurrence_ids_are_deterministic_canonical_and_boundary_safe() {
    let id = occurrence_id(EventName::TaskFailed, &[TASK]);
    assert_eq!(id, "evt_9ba26811e8507c06ff08e4bfdd305606");
    assert_event_id_shape(&id);
    assert_eq!(id, occurrence_id(EventName::TaskFailed, &[TASK]));
    assert_ne!(id, occurrence_id(EventName::TaskFinished, &[TASK]));
    assert_ne!(
        occurrence_id(EventName::TaskFailed, &["ab", "c"]),
        occurrence_id(EventName::TaskFailed, &["a", "bc"])
    );
}

#[test]
fn subscription_ids_cover_identity_inputs_and_ttl_clamps_exactly() {
    let filter =
        EventFilter::parse(EventName::TaskFailed, &json!({"space_id": "general"})).unwrap();
    let id = subscription_id_for(
        EventPrincipalKind::OAuth,
        "sub:alice",
        EventName::TaskFailed,
        &filter,
        "https://example.test/hook",
    );
    assert_eq!(id, "sub_2bb3a32edb10dc7ba4717b774162e789");
    assert!(is_event_subscription_id(&id));
    assert_eq!(
        id,
        subscription_id_for(
            EventPrincipalKind::OAuth,
            "sub:alice",
            EventName::TaskFailed,
            &filter,
            "https://example.test/hook",
        )
    );
    assert_ne!(
        id,
        subscription_id_for(
            EventPrincipalKind::OAuth,
            "sub:alice",
            EventName::TaskFinished,
            &filter,
            "https://example.test/hook",
        )
    );

    let narrowed = EventFilter::parse(
        EventName::TaskFailed,
        &json!({"space_id": "general", "task_id": TASK}),
    )
    .unwrap();
    let reordered = EventFilter::parse(
        EventName::TaskFailed,
        &json!({"task_id": TASK, "space_id": "general"}),
    )
    .unwrap();
    assert_eq!(narrowed.canonical_json(), reordered.canonical_json());
    assert_ne!(
        id,
        subscription_id_for(
            EventPrincipalKind::OAuth,
            "sub:alice",
            EventName::TaskFailed,
            &narrowed,
            "https://example.test/hook",
        )
    );
    assert_ne!(
        id,
        subscription_id_for(
            EventPrincipalKind::Admin,
            "sub:alice",
            EventName::TaskFailed,
            &filter,
            "https://example.test/hook",
        )
    );
    assert_ne!(
        id,
        subscription_id_for(
            EventPrincipalKind::OAuth,
            "sub:bob",
            EventName::TaskFailed,
            &filter,
            "https://example.test/hook",
        )
    );
    assert_ne!(
        id,
        subscription_id_for(
            EventPrincipalKind::OAuth,
            "sub:alice",
            EventName::TaskFailed,
            &filter,
            "https://example.test/other",
        )
    );

    for invalid in [
        "sub_".to_owned(),
        format!("sub_{}", "0".repeat(31)),
        format!("sub_{}", "0".repeat(33)),
        format!("sub_{}", "A".repeat(32)),
        format!("sub_{}", "g".repeat(32)),
        format!("msg_{}", "0".repeat(32)),
        format!("sub_{}\n", "0".repeat(32)),
    ] {
        assert!(!is_event_subscription_id(&invalid), "{invalid:?}");
    }
    for (requested, clamped) in [
        (i64::MIN, MIN_EVENT_SUBSCRIPTION_TTL_MS),
        (
            MIN_EVENT_SUBSCRIPTION_TTL_MS - 1,
            MIN_EVENT_SUBSCRIPTION_TTL_MS,
        ),
        (MIN_EVENT_SUBSCRIPTION_TTL_MS, MIN_EVENT_SUBSCRIPTION_TTL_MS),
        (MAX_EVENT_SUBSCRIPTION_TTL_MS, MAX_EVENT_SUBSCRIPTION_TTL_MS),
        (
            MAX_EVENT_SUBSCRIPTION_TTL_MS + 1,
            MAX_EVENT_SUBSCRIPTION_TTL_MS,
        ),
        (i64::MAX, MAX_EVENT_SUBSCRIPTION_TTL_MS),
    ] {
        assert_eq!(clamp_event_subscription_ttl_ms(requested), clamped);
    }
}

#[test]
fn occurrences_cover_all_six_events_with_minimal_deterministic_payloads() {
    let ts = format_rfc3339_utc(TS_MS);
    let ts_ms = TS_MS.to_string();
    let inbox = EventOccurrence::inbox_attention(&inbox_message(None), space_id(), TS_MS);
    let decision = EventOccurrence::inbox_attention(
        &inbox_message(Some(InboxDecision::default())),
        space_id(),
        TS_MS,
    );
    let from_space = EventOccurrence::inbox_attention_from_space_message(
        &space_message(&["owner"], Some(task_id()), true),
        TS_MS,
    )
    .unwrap();
    assert_eq!(from_space.event_id, inbox.event_id);
    assert_eq!(occurrence_body(&from_space), occurrence_body(&inbox));
    assert!(EventOccurrence::inbox_attention_from_space_message(
        &space_message(&["owner"], None, false),
        TS_MS,
    )
    .is_none());
    let chat = EventOccurrence::chat_owner_mentioned(&standalone_owner_message(), TS_MS);
    let failed = EventOccurrence::task_failed(space_id(), task_id(), TS_MS);
    let finished = EventOccurrence::task_finished(space_id(), task_id(), TS_MS);
    let pending = EventOccurrence::worker_pending_approval(worker_id(), "pairing-a", TS_MS);
    let offline = EventOccurrence::worker_offline(worker_id(), TS_MS);

    let expected = [
        (
            &inbox,
            "inbox.attention_required",
            json!({"message_id": MESSAGE, "space_id": "general", "task_id": TASK, "attention_kind": "unread_message"}),
        ),
        (
            &decision,
            "inbox.attention_required",
            json!({"message_id": MESSAGE, "space_id": "general", "task_id": TASK, "attention_kind": "decision_request"}),
        ),
        (
            &chat,
            "chat.owner_mentioned",
            json!({"message_id": MESSAGE, "space_id": "general", "task_id": null, "mentions": ["admin"]}),
        ),
        (
            &failed,
            "task.failed",
            json!({"space_id": "general", "task_id": TASK, "failed_at": ts.as_str(), "failure_category": "terminated"}),
        ),
        (
            &finished,
            "task.finished",
            json!({"space_id": "general", "task_id": TASK, "finished_at": ts.as_str()}),
        ),
        (
            &pending,
            "worker.pending_approval",
            json!({"worker_id": WORKER}),
        ),
        (
            &offline,
            "worker.offline",
            json!({"worker_id": WORKER, "offline_at": ts.as_str()}),
        ),
    ];
    for (occurrence, name, data) in &expected {
        let body = occurrence_body(occurrence);
        assert_webhook_envelope(&body, &occurrence.event_id, name, &ts);
        assert_eq!(&body["data"], data);
        assert!(!body.to_string().contains("private body"));
    }

    assert_eq!(
        inbox.event_id,
        occurrence_id(EventName::InboxAttentionRequired, &[MESSAGE])
    );
    assert_eq!(
        chat.event_id,
        occurrence_id(EventName::ChatOwnerMentioned, &[MESSAGE])
    );
    assert_eq!(
        failed.event_id,
        occurrence_id(EventName::TaskFailed, &[TASK])
    );
    assert_eq!(
        finished.event_id,
        occurrence_id(EventName::TaskFinished, &[TASK])
    );
    assert_eq!(
        pending.event_id,
        occurrence_id(EventName::WorkerPendingApproval, &[WORKER, "pairing-a"])
    );
    assert_eq!(
        offline.event_id,
        occurrence_id(EventName::WorkerOffline, &[WORKER, &ts_ms])
    );
    assert_ne!(
        pending.event_id,
        EventOccurrence::worker_pending_approval(worker_id(), "pairing-b", TS_MS).event_id
    );
    assert_ne!(
        offline.event_id,
        EventOccurrence::worker_offline(worker_id(), TS_MS + 1).event_id
    );

    let mut names: Vec<_> = expected
        .iter()
        .map(|(occurrence, _, _)| occurrence.data.event_name().as_str())
        .collect();
    names.sort_unstable();
    names.dedup();
    let mut all = EventName::ALL.map(EventName::as_str).to_vec();
    all.sort_unstable();
    assert_eq!(names, all);
}

#[test]
fn occurrence_scopes_match_documented_filters() {
    let filter = |event, value| EventFilter::parse(event, &value).unwrap();
    let inbox = EventOccurrence::inbox_attention(&inbox_message(None), space_id(), TS_MS);
    assert!(inbox.data.matches(&filter(
        EventName::InboxAttentionRequired,
        json!({"space_id": "general"})
    )));
    assert!(inbox.data.matches(&filter(
        EventName::InboxAttentionRequired,
        json!({"task_id": TASK})
    )));
    assert!(!inbox.data.matches(&filter(
        EventName::InboxAttentionRequired,
        json!({"task_id": "0000000000000009"})
    )));

    let chat = EventOccurrence::chat_owner_mentioned(
        &space_message(&["owner"], Some(task_id()), false),
        TS_MS,
    );
    assert!(chat.data.matches(&filter(
        EventName::ChatOwnerMentioned,
        json!({"space_id": "general"})
    )));
    assert!(!chat.data.matches(&filter(
        EventName::ChatOwnerMentioned,
        json!({"space_id": "general", "task_id": "0000000000000009"})
    )));

    let pending = EventOccurrence::worker_pending_approval(worker_id(), "pairing-a", TS_MS);
    assert!(pending.data.matches(&filter(
        EventName::WorkerPendingApproval,
        json!({"worker_id": WORKER})
    )));
    assert!(!pending.data.matches(&filter(
        EventName::WorkerPendingApproval,
        json!({"worker_id": "0000000000000003"})
    )));
}

#[test]
fn webhook_bodies_round_trip_through_serde_for_every_occurrence_variant() {
    for occurrence in &sample_occurrences() {
        let body = EventWebhookBody::from_occurrence(occurrence);
        let encoded = serde_json::to_value(&body).unwrap();
        let decoded: EventWebhookBody = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(decoded.event_id, occurrence.event_id);
        assert_eq!(decoded.name, occurrence.data.event_name());
        assert_eq!(decoded.cursor, None);
        assert_eq!(
            webhook_data_event_name(&decoded.data),
            occurrence.data.event_name().as_str()
        );
        assert_eq!(serde_json::to_value(&decoded).unwrap(), encoded);
    }
}

#[test]
fn webhook_onboarding_hint_adds_space_context_only_when_present() {
    let scoped = EventOccurrence::task_failed(space_id(), task_id(), TS_MS);
    let body: EventWebhookBody = EventWebhookBody::from_occurrence(&scoped);
    assert_eq!(
        body.onboarding_hint,
        "Before acting, read prompt:hub, prompt:space:general, doc:space:general:memory, and doc:space:general:board. For Owner Agents, run myrlet brief --space general and myrlet show prompt:owner."
    );

    let worker = EventOccurrence::worker_offline(worker_id(), TS_MS);
    let body: EventWebhookBody = EventWebhookBody::from_occurrence(&worker);
    assert_eq!(body.onboarding_hint, "Before acting, read prompt:hub.");
}

#[test]
fn mcp_event_frames_wrap_complete_occurrences_and_mark_gaps() {
    for occurrence in &sample_occurrences() {
        let body = EventWebhookBody::from_occurrence(occurrence);
        let payload = serde_json::to_value(&body).unwrap();
        let event = HubStreamEvent {
            kind: body.name.as_str().to_owned(),
            created_at_ms: occurrence.occurred_at_ms,
            payload: payload.clone(),
            event_seq: 7,
            epoch_id: "epoch".to_owned(),
        };
        let frame = mcp_notification_frame(&event, false).unwrap();
        assert_eq!(frame["jsonrpc"], "2.0");
        assert_eq!(frame["method"], "notifications/message");
        assert_eq!(frame["params"]["level"], "info");
        assert_eq!(frame["params"]["logger"], "myrlet");
        assert_eq!(frame["params"]["data"]["eventId"], payload["eventId"]);
        assert_eq!(frame["params"]["data"]["name"], payload["name"]);
        assert_eq!(frame["params"]["data"]["timestamp"], payload["timestamp"]);
        assert_eq!(frame["params"]["data"]["data"], payload["data"]);
        assert!(frame["params"]["data"].get("cursor").is_none());
        assert!(frame["params"]["data"].get("resyncRequired").is_none());
        assert_eq!(
            mcp_notification_frame(&event, true).unwrap()["params"]["data"]["resyncRequired"],
            true
        );
        assert_eq!(event.payload, payload);
    }

    for (kind, payload) in [
        (
            "task.failed",
            json!({"name": "task.failed", "timestamp": "t", "data": {}}),
        ),
        (
            "task.failed",
            json!({"eventId": "", "name": "task.failed", "timestamp": "t", "data": {}}),
        ),
        (
            "task.failed",
            json!({"eventId": "evt_1", "name": "task.failed", "timestamp": "", "data": {}}),
        ),
        (
            "task.failed",
            json!({"eventId": "evt_1", "name": "task.finished", "timestamp": "t", "data": {}}),
        ),
        (
            "task.failed",
            json!({"eventId": "evt_1", "name": "task.failed", "timestamp": "t", "data": []}),
        ),
        (
            "task.failed",
            json!({"eventId": "evt_1", "name": "task.failed", "timestamp": "t"}),
        ),
        (
            "task.failed",
            json!({"eventId": 1, "name": "task.failed", "timestamp": "t", "data": {}}),
        ),
        (
            "task.updated",
            json!({"eventId": "evt_1", "name": "task.failed", "timestamp": "t", "data": {}}),
        ),
    ] {
        let event = HubStreamEvent {
            kind: kind.to_owned(),
            created_at_ms: TS_MS,
            payload,
            event_seq: 1,
            epoch_id: "epoch".to_owned(),
        };
        assert!(mcp_notification_frame(&event, false).is_none(), "{kind}");
    }
}

#[test]
fn mcp_resync_frames_use_the_explicit_envelope_without_inventing_an_event_id() {
    let timestamp = format_rfc3339_utc(TS_MS);
    assert_eq!(
        mcp_resync_frame(TS_MS),
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/message",
            "params": {
                "level": "info",
                "logger": "myrlet",
                "data": {
                    "eventId": null,
                    "name": EVENT_RESYNC_REQUIRED,
                    "timestamp": timestamp,
                    "data": {"resyncRequired": true},
                    "resyncRequired": true
                }
            }
        })
    );

    let payload = json!({
        "resyncRequired": true,
        "reason": "evicted",
        "currentEventSeq": 9
    });
    let event = HubStreamEvent {
        kind: EVENT_RESYNC_REQUIRED.to_owned(),
        created_at_ms: TS_MS,
        payload: payload.clone(),
        event_seq: 9,
        epoch_id: "epoch".to_owned(),
    };
    let frame = mcp_notification_frame(&event, false).unwrap();
    assert_eq!(frame["params"]["data"]["eventId"], Value::Null);
    assert_eq!(frame["params"]["data"]["name"], EVENT_RESYNC_REQUIRED);
    assert_eq!(frame["params"]["data"]["timestamp"], timestamp);
    assert_eq!(frame["params"]["data"]["data"], payload);
    assert_eq!(frame["params"]["data"]["resyncRequired"], true);
}

#[test]
fn webhook_admin_requests_distinguish_omitted_null_and_present_fields() {
    let minimal: CreateWebhookRequest = serde_json::from_value(json!({
        "id": "ops-alerts",
        "url": "https://hooks.example.test/myrlet",
        "events": ["task.failed", "task.finished"]
    }))
    .unwrap();
    assert!(minimal.enabled);
    assert!(minimal.space_id.is_none());
    assert!(minimal.task_id.is_none());
    assert!(minimal.worker_id.is_none());
    assert!(minimal.secret.is_none());
    assert!(minimal.bearer_token.is_none());
    assert!(minimal.headers.is_none());
    let encoded = serde_json::to_value(&minimal).unwrap();
    assert_eq!(encoded["enabled"], true);
    for absent in [
        "spaceId",
        "taskId",
        "workerId",
        "secret",
        "bearerToken",
        "headers",
    ] {
        assert!(encoded.get(absent).is_none(), "{absent}");
    }
    assert_eq!(
        serde_json::from_value::<CreateWebhookRequest>(encoded).unwrap(),
        minimal
    );
    let disabled: CreateWebhookRequest = serde_json::from_value(json!({
        "id": "ops",
        "url": "https://hooks.example.test/hook",
        "events": [],
        "enabled": false
    }))
    .unwrap();
    assert!(!disabled.enabled);

    assert!(serde_json::from_value::<CreateWebhookRequest>(
        json!({"id": "ops", "url": "https://hooks.example.test", "events": [], "future": true})
    )
    .is_err());
    assert!(serde_json::from_value::<UpdateWebhookRequest>(json!({"future": true})).is_err());
    assert!(serde_json::from_value::<WebhookHeadersPatch>(json!({"future": true})).is_err());

    let empty: UpdateWebhookRequest = serde_json::from_value(json!({})).unwrap();
    assert!(empty.is_empty());
    assert_eq!(serde_json::to_value(&empty).unwrap(), json!({}));
    let cleared_json = json!({
        "spaceId": null,
        "taskId": null,
        "workerId": null,
        "secret": null,
        "bearerToken": null,
        "headers": null
    });
    let cleared: UpdateWebhookRequest = serde_json::from_value(cleared_json.clone()).unwrap();
    assert_eq!(cleared.space_id, Some(None));
    assert_eq!(cleared.task_id, Some(None));
    assert_eq!(cleared.worker_id, Some(None));
    assert_eq!(cleared.secret, Some(None));
    assert_eq!(cleared.bearer_token, Some(None));
    assert_eq!(cleared.headers, Some(None));
    assert!(!cleared.is_empty());
    assert_eq!(serde_json::to_value(&cleared).unwrap(), cleared_json);

    let patched: UpdateWebhookRequest = serde_json::from_value(json!({
        "headersPatch": {"set": {"X-API-Key": "value"}, "clear": ["X-Old"]}
    }))
    .unwrap();
    let patch = patched.headers_patch.as_ref().unwrap();
    assert_eq!(
        patch.set.get("X-API-Key").map(String::as_str),
        Some("value")
    );
    assert_eq!(patch.clear, vec!["X-Old"]);
    assert!(!patch.is_empty());
    assert_eq!(
        serde_json::to_value(&patched).unwrap(),
        json!({"headersPatch": {"set": {"X-API-Key": "value"}, "clear": ["X-Old"]}})
    );
    let blank_patch: UpdateWebhookRequest =
        serde_json::from_value(json!({"headersPatch": {}})).unwrap();
    assert!(blank_patch.headers_patch.as_ref().unwrap().is_empty());
    assert!(!blank_patch.is_empty());
    assert_eq!(
        serde_json::to_value(&blank_patch).unwrap(),
        json!({"headersPatch": {}})
    );
    assert_eq!(
        serde_json::to_value(DeleteWebhookResponse {
            id: "ops".to_owned(),
            removed: true
        })
        .unwrap(),
        json!({"id": "ops", "removed": true})
    );
}

#[test]
fn webhook_header_values_and_errors_enforce_exact_boundaries() {
    assert!(is_webhook_header_name(
        &"a".repeat(MAX_WEBHOOK_HEADER_NAME_BYTES)
    ));
    assert!(!is_webhook_header_name(
        &"a".repeat(MAX_WEBHOOK_HEADER_NAME_BYTES + 1)
    ));
    assert!(is_webhook_header_value(
        &"v".repeat(MAX_WEBHOOK_HEADER_VALUE_BYTES)
    ));
    assert!(!is_webhook_header_value(
        &"v".repeat(MAX_WEBHOOK_HEADER_VALUE_BYTES + 1)
    ));
    let exact_utf8 = "é".repeat(MAX_WEBHOOK_HEADER_VALUE_BYTES / 2);
    assert_eq!(exact_utf8.len(), MAX_WEBHOOK_HEADER_VALUE_BYTES);
    assert!(is_webhook_header_value(&exact_utf8));
    assert!(!is_webhook_header_value(&format!("{exact_utf8}é")));
    for invalid in ["", "a\r\nb", "a\0b", "a\tb", "a\u{7f}b", "a\u{85}b"] {
        assert!(!is_webhook_header_value(invalid), "{invalid:?}");
    }

    let invalid_value =
        BTreeMap::from([("X-Key".to_owned(), "private-header-value\r\n".to_owned())]);
    let error = validate_webhook_headers(&invalid_value).unwrap_err();
    assert!(!error.contains("private-header-value") && !error.contains('\r'));
    let invalid_name = BTreeMap::from([("Bad Name".to_owned(), "private-header-value".to_owned())]);
    let error = validate_webhook_headers(&invalid_name).unwrap_err();
    assert!(!error.contains("Bad Name") && !error.contains("private-header-value"));
    let valid = BTreeMap::from([("X-API-Key".to_owned(), "private-header-value".to_owned())]);
    assert!(validate_webhook_headers(&valid).is_ok());
}

#[test]
fn canonical_origin_and_admin_origin_loader_enforce_origin_binding() {
    for (raw, expected) in [
        (
            "  HTTPS://Hub.Example:443/path?q=1#frag  ",
            "https://hub.example",
        ),
        ("http://Hub.Example:80/", "http://hub.example"),
        ("http://127.0.0.1:4140", "http://127.0.0.1:4140"),
        ("https://[::1]:8443/path", "https://[::1]:8443"),
        ("https://[2001:DB8::1]:443/", "https://[2001:db8::1]"),
        ("https://hub.example/path@literal", "https://hub.example"),
    ] {
        assert_eq!(canonical_origin(raw).as_deref(), Some(expected), "{raw:?}");
    }
    for invalid in [
        "",
        "   ",
        "hub.example",
        "//hub.example",
        "not a url",
        "ws://hub.example",
        "wss://hub.example",
        "ftp://hub.example",
        "file:///tmp/hub",
        "https://user:pass@hub.example",
        "https://user@hub.example",
        "http://",
        "https://hub.example:99999",
        "https://hub.example:abc",
    ] {
        assert_eq!(canonical_origin(invalid), None, "{invalid:?}");
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("credentials.json");
    assert_eq!(load_admin_hub_origin(&path), None);
    fs::write(&path, br#"{"hubOrigin":"https://hub.example"}"#).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        load_admin_hub_origin(&path).as_deref(),
        Some("https://hub.example")
    );
    fs::write(&path, br#"{"hubOrigin":"wss://hub.example"}"#).unwrap();
    assert_eq!(load_admin_hub_origin(&path), None);
    fs::write(&path, b"not json").unwrap();
    assert_eq!(load_admin_hub_origin(&path), None);
    fs::write(&path, br#"{"hubOrigin":"https://hub.example"}"#).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(load_admin_hub_origin(&path), None);
}
