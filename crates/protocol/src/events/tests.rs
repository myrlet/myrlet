use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use sha2::Sha256;

use crate::attention::{
    is_inbox_attention, is_inbox_attention_state, mentions_include_owner_or_admin,
    mentions_owner_or_admin,
};
use crate::chat::SpaceMessage;
use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inbox::{InboxDecision, InboxMessage};

use super::*;

/// Extract the resource scope from one serialized event body for stored-body coverage.
fn event_scope_from_webhook_body(body: &[u8]) -> Result<(EventName, EventScope), String> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|_| "stored event body is not valid JSON".to_owned())?;
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .and_then(EventName::parse)
        .ok_or_else(|| "stored event body has no supported name".to_owned())?;
    let data = value
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| "stored event body has no data object".to_owned())?;
    let space_id =
        parse_optional_id::<SpaceId>(data.get("space_id"), "space_id", SpaceId::is_canonical)?;
    let task_id = parse_optional_id::<TaskId>(data.get("task_id"), "task_id", |id| {
        TaskId::new(id.as_str()).is_ok()
    })?;
    let worker_id = parse_optional_id::<WorkerId>(data.get("worker_id"), "worker_id", |id| {
        WorkerId::new(id.as_str()).is_ok()
    })?;
    let scope = EventScope {
        space_id,
        task_id,
        worker_id,
    };
    let required = match name {
        EventName::InboxAttentionRequired | EventName::TaskFailed | EventName::TaskFinished => {
            scope.space_id.is_some() && scope.task_id.is_some()
        }
        EventName::ChatOwnerMentioned => scope.space_id.is_some(),
        EventName::WorkerPendingApproval | EventName::WorkerOffline => scope.worker_id.is_some(),
    };
    if !required {
        return Err(format!(
            "stored {} body lacks its required scope",
            name.as_str()
        ));
    }
    Ok((name, scope))
}

fn parse_optional_id<T>(
    value: Option<&Value>,
    field: &'static str,
    canonical: impl Fn(&T) -> bool,
) -> Result<Option<T>, String>
where
    T: DeserializeOwned,
{
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let raw = value
        .as_str()
        .ok_or_else(|| format!("stored {field} must be a string"))?;
    let parsed: T = serde_json::from_value(Value::String(raw.to_owned()))
        .map_err(|_| format!("stored {field} is not a canonical identifier"))?;
    if !canonical(&parsed) {
        return Err(format!("stored {field} is not a canonical identifier"));
    }
    Ok(Some(parsed))
}

fn inbox_message(decision: Option<InboxDecision>) -> InboxMessage {
    InboxMessage {
        id: "msg_00000000000000000000000000000001".to_owned(),
        sender_worker_id: WorkerId::new("0000000000000000").unwrap(),
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        markdown: "private body".to_owned(),
        created_at_ms: 1,
        read_at_ms: None,
        decision,
        answer: None,
        withdrawn_at_ms: None,
    }
}

fn space_message(mentions: &[&str], in_inbox: bool) -> SpaceMessage {
    SpaceMessage {
        id: "msg_00000000000000000000000000000001".to_owned(),
        space_id: SpaceId::new("general"),
        sender_kind: crate::chat::MessageSenderKind::Task,
        sender_worker_id: Some(WorkerId::new("0000000000000000").unwrap()),
        task_id: Some(TaskId::new("ABCDEFGHJKMNPQRS").unwrap()),
        markdown: "private body".to_owned(),
        created_at_ms: 1,
        decision: None,
        answer: None,
        withdrawn_at_ms: None,
        mentions: mentions
            .iter()
            .map(|mention| (*mention).to_owned())
            .collect(),
        deliveries: Vec::new(),
        in_inbox,
        visibility: crate::chat::MessageVisibility::Space,
    }
}

#[test]
fn catalog_lists_only_supported_events_with_webhook_delivery() {
    let catalog = EventDefinition::catalog();
    let names: Vec<&str> = catalog.iter().map(|event| event.name.as_str()).collect();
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
    for event in &catalog {
        assert_eq!(event.delivery, &["webhook"]);
        assert!(!event.description.is_empty());
        assert_eq!(event.input_schema["type"], "object");
        assert_eq!(event.payload_schema["type"], "object");
    }
    assert_eq!(
        EventName::parse("worker.offline"),
        Some(EventName::WorkerOffline)
    );
    assert!(EventName::WorkerOffline.is_supported());
    assert_eq!(EventName::parse("task.updated"), None);
}

#[test]
fn filters_validate_event_scope_and_canonicalize_deterministically() {
    let space = json!({"space_id": "general"});
    let filter = EventFilter::parse(EventName::InboxAttentionRequired, &space).unwrap();
    assert_eq!(filter.canonical_json(), r#"{"space_id":"general"}"#);
    let both = EventFilter::parse(
        EventName::TaskFailed,
        &json!({"task_id": "ABCDEFGHJKMNPQRS", "space_id": "general"}),
    )
    .unwrap();
    assert_eq!(
        both.canonical_json(),
        r#"{"space_id":"general","task_id":"ABCDEFGHJKMNPQRS"}"#
    );
    assert!(EventFilter::parse(EventName::InboxAttentionRequired, &json!({})).is_err());
    assert!(EventFilter::parse(
        EventName::ChatOwnerMentioned,
        &json!({"task_id": "ABCDEFGHJKMNPQRS"})
    )
    .is_err());
    assert!(EventFilter::parse(
        EventName::ChatOwnerMentioned,
        &json!({"space_id": "general", "worker_id": "0000000000000000"})
    )
    .is_err());
    assert!(EventFilter::parse(
        EventName::WorkerPendingApproval,
        &json!({"space_id": "general"})
    )
    .is_err());
    assert!(EventFilter::parse(
        EventName::InboxAttentionRequired,
        &json!({"space_id": "not a space"})
    )
    .is_err());
    assert!(EventFilter::parse(
        EventName::InboxAttentionRequired,
        &json!({"space_id": "general", "unknown": 1})
    )
    .is_err());
    let all_workers = EventFilter::parse(EventName::WorkerPendingApproval, &json!({})).unwrap();
    assert_eq!(all_workers.canonical_json(), "{}");
}

#[test]
fn subscription_identity_excludes_secret_and_expiry_but_includes_principal_and_filter() {
    let filter = EventFilter::parse(
        EventName::InboxAttentionRequired,
        &json!({"space_id": "general"}),
    )
    .unwrap();
    let id = subscription_id(
        EventPrincipalKind::OAuth,
        "sub:alice",
        EventName::InboxAttentionRequired,
        &filter,
        "https://example.test/hook",
    );
    let again = subscription_id(
        EventPrincipalKind::OAuth,
        "sub:alice",
        EventName::InboxAttentionRequired,
        &filter,
        "https://example.test/hook",
    );
    assert_eq!(id, again);
    assert!(id.starts_with("sub_"));
    assert_ne!(
        id,
        subscription_id(
            EventPrincipalKind::OAuth,
            "sub:bob",
            EventName::InboxAttentionRequired,
            &filter,
            "https://example.test/hook",
        )
    );
    assert_ne!(
        id,
        subscription_id(
            EventPrincipalKind::OAuth,
            "sub:alice",
            EventName::InboxAttentionRequired,
            &filter,
            "https://example.test/other",
        )
    );
    assert_ne!(
        id,
        subscription_id(
            EventPrincipalKind::Admin,
            "sub:alice",
            EventName::InboxAttentionRequired,
            &filter,
            "https://example.test/hook",
        )
    );
}

#[test]
fn inbox_occurrence_uses_shared_attention_predicate_and_safe_payload() {
    let message = inbox_message(None);
    assert!(is_inbox_attention(&message));
    let occurrence =
        EventOccurrence::inbox_attention(&message, SpaceId::new("general"), 1_797_843_350_303);
    let body: Value = serde_json::from_slice(&occurrence.encode_webhook_body().unwrap()).unwrap();
    assert_eq!(body["eventId"], occurrence.event_id);
    assert_eq!(body["name"], "inbox.attention_required");
    assert_eq!(body["timestamp"], "2026-12-21T08:55:50Z");
    assert_eq!(body["cursor"], Value::Null);
    assert_eq!(body["data"]["message_id"], message.id);
    assert_eq!(body["data"]["space_id"], "general");
    assert_eq!(body["data"]["task_id"], "ABCDEFGHJKMNPQRS");
    assert_eq!(body["data"]["attention_kind"], "unread_message");
    assert!(!body.to_string().contains("private body"));
    let decision = EventOccurrence::inbox_attention(
        &inbox_message(Some(InboxDecision::default())),
        SpaceId::new("general"),
        1,
    );
    let body: Value = serde_json::from_slice(&decision.encode_webhook_body().unwrap()).unwrap();
    assert_eq!(body["data"]["attention_kind"], "decision_request");
}

#[test]
fn task_events_require_non_null_task_ids_and_use_authoritative_timestamps() {
    let failed = EventOccurrence::task_failed(
        SpaceId::new("general"),
        TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        1_797_843_350_303,
    );
    let body: Value = serde_json::from_slice(&failed.encode_webhook_body().unwrap()).unwrap();
    assert_eq!(body["name"], "task.failed");
    assert_eq!(body["data"]["task_id"], "ABCDEFGHJKMNPQRS");
    assert_eq!(body["data"]["failed_at"], "2026-12-21T08:55:50Z");
    assert_eq!(body["data"]["failure_category"], "terminated");
    let finished = EventOccurrence::task_finished(
        SpaceId::new("general"),
        TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        1,
    );
    let body: Value = serde_json::from_slice(&finished.encode_webhook_body().unwrap()).unwrap();
    assert_eq!(body["data"]["task_id"], "ABCDEFGHJKMNPQRS");
    assert_eq!(body["data"]["finished_at"], "1970-01-01T00:00:00Z");
    assert_ne!(failed.event_id, finished.event_id);
}

#[test]
fn chat_occurrence_keeps_null_task_for_standalone_mentions() {
    let message = space_message(&["owner", "review-a"], true);
    let occurrence = EventOccurrence::chat_owner_mentioned(&message, 1);
    let body: Value = serde_json::from_slice(&occurrence.encode_webhook_body().unwrap()).unwrap();
    assert_eq!(body["name"], "chat.owner_mentioned");
    assert_eq!(body["data"]["task_id"], "ABCDEFGHJKMNPQRS");
    assert_eq!(body["data"]["mentions"], json!(["owner", "review-a"]));

    let mut standalone = space_message(&["admin"], false);
    standalone.sender_kind = crate::chat::MessageSenderKind::Owner;
    standalone.task_id = None;
    let occurrence = EventOccurrence::chat_owner_mentioned(&standalone, 1);
    let body: Value = serde_json::from_slice(&occurrence.encode_webhook_body().unwrap()).unwrap();
    assert_eq!(body["data"]["task_id"], Value::Null);
    assert_eq!(body["data"]["mentions"], json!(["admin"]));
}

#[test]
fn worker_offline_occurrence_carries_worker_and_authoritative_timestamp() {
    let worker_id = WorkerId::new("0000000000000000").unwrap();
    let occurrence = EventOccurrence::worker_offline(worker_id.clone(), 1_797_843_350_303);
    assert_eq!(occurrence.data.event_name(), EventName::WorkerOffline);
    let body: Value = serde_json::from_slice(&occurrence.encode_webhook_body().unwrap()).unwrap();
    assert_eq!(body["name"], "worker.offline");
    assert_eq!(body["data"]["worker_id"], worker_id.as_str());
    assert_eq!(body["data"]["offline_at"], "2026-12-21T08:55:50Z");
    assert_eq!(body["data"].as_object().unwrap().len(), 2);

    let (name, scope) =
        event_scope_from_webhook_body(&occurrence.encode_webhook_body().unwrap()).unwrap();
    assert_eq!(name, EventName::WorkerOffline);
    assert_eq!(
        scope.worker_id.as_ref().map(WorkerId::as_str),
        Some(worker_id.as_str())
    );
    assert!(occurrence.data.matches(
        &EventFilter::parse(
            EventName::WorkerOffline,
            &json!({"worker_id": worker_id.as_str()})
        )
        .unwrap()
    ));
    assert!(!occurrence.data.matches(
        &EventFilter::parse(
            EventName::WorkerOffline,
            &json!({"worker_id": "0000000000000001"})
        )
        .unwrap()
    ));
    let later = EventOccurrence::worker_offline(worker_id, 1_797_843_350_304);
    assert_ne!(occurrence.event_id, later.event_id);
}

#[test]
fn webhook_body_scope_round_trips_for_delivery_rechecks() {
    let occurrence = EventOccurrence::task_failed(
        SpaceId::new("general"),
        TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        1,
    );
    let body = occurrence.encode_webhook_body().unwrap();
    let (name, scope) = event_scope_from_webhook_body(&body).unwrap();
    assert_eq!(name, EventName::TaskFailed);
    assert_eq!(
        scope.space_id.as_ref().map(SpaceId::as_str),
        Some("general")
    );
    assert_eq!(
        scope.task_id.as_ref().map(TaskId::as_str),
        Some("ABCDEFGHJKMNPQRS")
    );
    assert!(event_scope_from_webhook_body(b"{}").is_err());

    let mut standalone = space_message(&["owner"], false);
    standalone.task_id = None;
    let chat = EventOccurrence::chat_owner_mentioned(&standalone, 1);
    let (name, scope) =
        event_scope_from_webhook_body(&chat.encode_webhook_body().unwrap()).unwrap();
    assert_eq!(name, EventName::ChatOwnerMentioned);
    assert_eq!(
        scope.space_id.as_ref().map(SpaceId::as_str),
        Some("general")
    );
    assert!(scope.task_id.is_none());

    let pending = EventOccurrence::worker_pending_approval(
        WorkerId::new("0000000000000000").unwrap(),
        "pairing-hash",
        1,
    );
    let (name, scope) =
        event_scope_from_webhook_body(&pending.encode_webhook_body().unwrap()).unwrap();
    assert_eq!(name, EventName::WorkerPendingApproval);
    assert_eq!(
        scope.worker_id.as_ref().map(WorkerId::as_str),
        Some("0000000000000000")
    );
}

#[test]
fn standard_webhooks_signature_uses_exact_body_and_decoded_key() {
    let key_bytes = vec![0x11_u8; 32];
    let secret = format!("whsec_{}", STANDARD.encode(&key_bytes));
    let key = WebhookSigningKey::parse(&secret).unwrap();
    let body = br#"{"eventId":"evt_1","name":"task.failed","timestamp":"1970-01-01T00:00:00Z","data":{},"cursor":null}"#;
    let signature = key.signature_header("evt_1", 1_797_843_350, body);
    let mut mac = Hmac::<Sha256>::new_from_slice(&key_bytes).unwrap();
    mac.update(b"evt_1.1797843350.");
    mac.update(body);
    assert_eq!(
        signature,
        format!("v1,{}", STANDARD.encode(mac.finalize().into_bytes()))
    );
    assert!(signature.starts_with("v1,"));
    assert_eq!(format!("{key:?}"), "<redacted>");
    assert!(key.matches(&WebhookSigningKey::parse(&secret).unwrap()));
    assert!(!key.matches(
        &WebhookSigningKey::parse(&format!("whsec_{}", STANDARD.encode(vec![0x22_u8; 32])))
            .unwrap()
    ));
}

#[test]
fn subscription_diagnostics_redact_the_delivery_secret_and_callback() {
    let params: EventSubscribeParams = serde_json::from_value(json!({
        "name": "task.failed",
        "arguments": {},
        "delivery": {
            "mode": "webhook",
            "url": "https://example.org/private-callback",
            "secret": "test-signing-secret",
        }
    }))
    .unwrap();
    assert_eq!(
        params.delivery.secret.as_deref(),
        Some("test-signing-secret")
    );
    for debug in [format!("{params:?}"), format!("{:#?}", params.delivery)] {
        assert!(!debug.contains("test-signing-secret"));
        assert!(!debug.contains("private-callback"));
    }
}

#[test]
fn signing_secret_requires_prefix_base64_and_bounded_decoded_length() {
    for bytes in [24_usize, 32, 64] {
        let raw = format!("whsec_{}", STANDARD.encode(vec![7_u8; bytes]));
        assert_eq!(WebhookSigningKey::parse(&raw).unwrap().bytes().len(), bytes);
    }
    let unpadded = format!("whsec_{}", STANDARD_NO_PAD.encode(vec![7_u8; 32]));
    assert!(WebhookSigningKey::parse(&unpadded).is_ok());
    for invalid in [
        String::new(),
        "not-a-secret".to_owned(),
        "whsec_".to_owned(),
        format!("whsec_{}", STANDARD.encode(vec![7_u8; 23])),
        format!("whsec_{}", STANDARD.encode(vec![7_u8; 65])),
        "whsec_!!!!".to_owned(),
    ] {
        assert!(WebhookSigningKey::parse(&invalid).is_err(), "{invalid:?}");
    }
}

#[test]
fn subscription_ttl_is_clamped_to_the_documented_window() {
    assert_eq!(
        clamp_event_subscription_ttl_ms(1),
        MIN_EVENT_SUBSCRIPTION_TTL_MS
    );
    assert_eq!(
        clamp_event_subscription_ttl_ms(60_000),
        MIN_EVENT_SUBSCRIPTION_TTL_MS
    );
    assert_eq!(
        clamp_event_subscription_ttl_ms(MAX_EVENT_SUBSCRIPTION_TTL_MS + 1),
        MAX_EVENT_SUBSCRIPTION_TTL_MS
    );
}

#[test]
fn inbox_attention_parity_uses_one_predicate_for_both_views() {
    for read_at_ms in [None, Some(10)] {
        for decision in [None, Some(InboxDecision::default())] {
            for withdrawn_at_ms in [None, Some(20)] {
                let mut message = inbox_message(decision.clone());
                message.read_at_ms = read_at_ms;
                message.withdrawn_at_ms = withdrawn_at_ms;
                assert_eq!(
                    is_inbox_attention(&message),
                    is_inbox_attention_state(read_at_ms, decision.as_ref(), false, withdrawn_at_ms)
                );
            }
        }
    }
    assert!(is_inbox_attention_state(
        Some(10),
        Some(&InboxDecision::default()),
        false,
        None
    ));
    assert!(!is_inbox_attention_state(
        Some(10),
        Some(&InboxDecision::default()),
        true,
        None
    ));
}

#[test]
fn chat_mention_parity_matches_watch_and_occurrence_scope() {
    let mut message = space_message(&["owner", "review-a"], true);
    assert!(mentions_owner_or_admin(&message));
    assert!(mentions_include_owner_or_admin(&message.mentions));
    let occurrence = EventOccurrence::chat_owner_mentioned(&message, 1);
    assert!(occurrence.data.matches(
        &EventFilter::parse(
            EventName::ChatOwnerMentioned,
            &json!({"space_id": "general"})
        )
        .unwrap()
    ));
    assert!(!occurrence.data.matches(
        &EventFilter::parse(
            EventName::ChatOwnerMentioned,
            &json!({"space_id": "general", "task_id": "0000000000000001"})
        )
        .unwrap()
    ));

    message.mentions = vec!["review-a".to_owned()];
    assert!(!mentions_owner_or_admin(&message));
    assert!(!mentions_include_owner_or_admin(&message.mentions));
}

#[test]
fn initialize_advertises_logging_and_events_capabilities() {
    let params = json!({"protocolVersion": "2025-06-18"});
    let plain = crate::initialize_result("server", "instructions", Some(&params)).unwrap();
    assert_eq!(plain["capabilities"]["logging"], json!({}));
    assert!(plain["capabilities"].get("events").is_none());
    assert_eq!(plain["capabilities"]["tools"]["listChanged"], false);
    let remote = crate::initialize_result_with_capabilities(
        "server",
        "instructions",
        Some(&params),
        true,
        true,
    )
    .unwrap();
    assert_eq!(remote["capabilities"]["logging"], json!({}));
    assert_eq!(remote["capabilities"]["events"], json!({}));
    assert_eq!(remote["capabilities"]["tools"]["listChanged"], false);
    assert_eq!(remote["protocolVersion"], "2025-06-18");
    let worker = crate::initialize_result_with_capabilities(
        "server",
        "instructions",
        Some(&params),
        false,
        false,
    )
    .unwrap();
    assert!(worker["capabilities"].get("logging").is_none());
    assert!(worker["capabilities"].get("events").is_none());
    assert_eq!(worker["capabilities"]["tools"]["listChanged"], false);
}

#[test]
fn webhook_body_encoding_enforces_the_256_kib_bound() {
    let mut message = space_message(&[], false);
    message.mentions = vec!["a".repeat(MAX_EVENT_WEBHOOK_BODY_BYTES)];
    let occurrence = EventOccurrence::chat_owner_mentioned(&message, 1);
    let error = occurrence.encode_webhook_body().unwrap_err();
    assert!(error.contains("256 KiB"), "{error}");
}
