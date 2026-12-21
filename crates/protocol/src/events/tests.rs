use super::*;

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
        mentions: mentions.iter().map(|mention| (*mention).to_owned()).collect(),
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
        ]
    );
    for event in &catalog {
        assert_eq!(event.delivery, &["webhook"]);
        assert!(!event.description.is_empty());
        assert_eq!(event.input_schema["type"], "object");
        assert_eq!(event.payload_schema["type"], "object");
    }
    assert_eq!(EventName::parse("worker.offline"), Some(EventName::WorkerOffline));
    assert!(!EventName::WorkerOffline.is_supported());
    assert_eq!(EventName::parse("task.updated"), None);
}

#[test]
fn filters_validate_event_scope_and_canonicalize_deterministically() {
    let space = json!({"space_id": "general"});
    let filter = EventFilter::parse(EventName::InboxAttentionRequired, &space).unwrap();
    assert_eq!(
        filter.canonical_json(),
        r#"{"space_id":"general"}"#
    );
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
    let all_workers =
        EventFilter::parse(EventName::WorkerPendingApproval, &json!({})).unwrap();
    assert_eq!(all_workers.canonical_json(), "{}");
}

#[test]
fn subscription_identity_excludes_secret_and_expiry_but_includes_principal_and_filter() {
    let filter =
        EventFilter::parse(EventName::InboxAttentionRequired, &json!({"space_id": "general"}))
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
    let occurrence = EventOccurrence::inbox_attention(
        &message,
        SpaceId::new("general"),
        1_797_843_350_303,
    );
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
fn webhook_body_scope_round_trips_for_delivery_rechecks() {
    let occurrence = EventOccurrence::task_failed(
        SpaceId::new("general"),
        TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        1,
    );
    let body = occurrence.encode_webhook_body().unwrap();
    let (name, scope) = event_scope_from_webhook_body(&body).unwrap();
    assert_eq!(name, EventName::TaskFailed);
    assert_eq!(scope.space_id.as_ref().map(SpaceId::as_str), Some("general"));
    assert_eq!(scope.task_id.as_ref().map(TaskId::as_str), Some("ABCDEFGHJKMNPQRS"));
    assert!(event_scope_from_webhook_body(b"{}").is_err());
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
fn signing_secret_requires_prefix_base64_and_bounded_decoded_length() {
    for bytes in [24_usize, 32, 64] {
        let raw = format!("whsec_{}", STANDARD.encode(vec![7_u8; bytes]));
        assert_eq!(
            WebhookSigningKey::parse(&raw).unwrap().bytes().len(),
            bytes
        );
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
    assert_eq!(clamp_event_subscription_ttl_ms(1), MIN_EVENT_SUBSCRIPTION_TTL_MS);
    assert_eq!(
        clamp_event_subscription_ttl_ms(60_000),
        MIN_EVENT_SUBSCRIPTION_TTL_MS
    );
    assert_eq!(
        clamp_event_subscription_ttl_ms(MAX_EVENT_SUBSCRIPTION_TTL_MS + 1),
        MAX_EVENT_SUBSCRIPTION_TTL_MS
    );
}
