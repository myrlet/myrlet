use super::*;
use protocol::{HubEventEnvelope, HubStreamEvent};

fn event(kind: &str, payload: serde_json::Value) -> HubStreamEvent {
    HubStreamEvent::new(
        HubEventEnvelope {
            kind: kind.to_owned(),
            created_at_ms: 100,
            payload,
        },
        1,
        "epoch-1".to_owned(),
    )
}

#[test]
fn attention_interest_accepts_the_unified_high_signal_notifications() {
    for kind in [
        "inbox.attention_required",
        "chat.owner_mentioned",
        "task.failed",
        "worker.offline",
        "worker.pending_approval",
    ] {
        assert!(
            ResumeInterest::Attention.accepts(&event(kind, serde_json::json!({}))),
            "attention must wake on {kind}"
        );
    }
    assert!(!ResumeInterest::Attention.accepts(&event("task.finished", serde_json::json!({}))));
}

#[test]
fn unified_notification_ids_are_read_from_the_webhook_body_data() {
    let task_id = "ABCDEFGHJKMNPQRS";
    let worker_id = "0000000000000000";
    assert_eq!(
        failed_event_task_id(&event(
            "task.failed",
            serde_json::json!({"data": {"task_id": task_id}})
        ))
        .unwrap()
        .as_str(),
        task_id
    );
    assert_eq!(
        worker_offline_id(&event(
            "worker.offline",
            serde_json::json!({"data": {"worker_id": worker_id}})
        ))
        .unwrap()
        .as_str(),
        worker_id
    );
    assert_eq!(
        worker_pending_id(&event(
            "worker.pending_approval",
            serde_json::json!({"data": {"worker_id": worker_id}})
        ))
        .unwrap()
        .as_str(),
        worker_id
    );
}

#[test]
fn notification_fields_tolerate_flat_and_camel_case_payloads() {
    let flat = event(
        "chat.owner_mentioned",
        serde_json::json!({"space_id": "myrlet"}),
    );
    assert_eq!(
        notification_field(&flat, "space_id", "spaceId"),
        Some("myrlet")
    );
    let camel = event(
        "chat.owner_mentioned",
        serde_json::json!({"data": {"spaceId": "general"}}),
    );
    assert_eq!(
        notification_field(&camel, "space_id", "spaceId"),
        Some("general")
    );
    let snake = event(
        "chat.owner_mentioned",
        serde_json::json!({"data": {"space_id": "alpha"}}),
    );
    assert_eq!(
        notification_field(&snake, "space_id", "spaceId"),
        Some("alpha")
    );
}
