//! Canonical command payloads are validated independently of browser read projections.
use protocol::{
    CancelTaskRequest, ControlOperation, ControlOutcome, ControlReason, ErrorResponse,
    PendingTaskUpdate, SubmitTaskResponse, TaskBundleImportRequest, TaskBundleImportResponse,
    TaskControlReply, TaskControlRequest, TaskDefinition, TaskId, TaskKind, TaskReceipt,
    TaskStatus, TaskValidationError, TriggerTaskResponse,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;

fn example(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// One named member of an example object.
fn member(value: &Value, key: &str) -> Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("example is missing {key}"))
        .clone()
}

fn decode<T: DeserializeOwned>(name: &str, value: Value) -> T {
    serde_json::from_value(value)
        .unwrap_or_else(|error| panic!("{name} must deserialize as the Rust DTO: {error}"))
}

/// Deserialize and re-serialize. The result must be structurally identical: same keys,
/// same names, and the same omitted-versus-`null` behavior for every optional field.
fn round_trip<T: Serialize + DeserializeOwned>(name: &str, value: Value) -> T {
    let decoded: T = decode(name, value.clone());
    let encoded = serde_json::to_value(&decoded)
        .unwrap_or_else(|error| panic!("{name} must re-serialize: {error}"));
    assert_eq!(encoded, value, "{name} drifted from the Rust wire shape");
    decoded
}

/// Read one example file and round-trip it through its Rust DTO.
fn load<T: Serialize + DeserializeOwned>(name: &str) -> T {
    round_trip(name, example(name))
}

#[test]
fn command_receipts_are_minimal() {
    let receipts = example("receipts.json");
    let part = |key: &str| member(&receipts, key);
    assert_eq!(receipts.as_object().expect("an object").len(), 8);

    let submit: SubmitTaskResponse = round_trip("submit", part("submit"));
    assert_eq!(submit.task.status, Some(TaskStatus::Held));
    assert!(!submit.eligible);
    // A group has no stored status; its derived state is read, never frozen in a receipt.
    let group: SubmitTaskResponse = round_trip("group", part("submitCoordination"));
    assert_eq!(group.task.status, None);
    assert!(!group.eligible);

    let draft: TaskReceipt = round_trip("draft", part("draft"));
    assert_eq!(draft.status, Some(TaskStatus::Draft));
    let patch: TaskReceipt = round_trip("patch", part("patch"));
    assert_eq!(patch.status, Some(TaskStatus::Held));
    let cancel: TaskReceipt = round_trip("cancel", part("cancel"));
    assert_eq!(cancel.status, Some(TaskStatus::Cancelled));
    let owner: TaskReceipt = round_trip("owner", part("takeOwnership"));
    assert_eq!(owner.status, None);
    assert!(owner.owner_worker_id.is_some());

    let trigger: TriggerTaskResponse = round_trip("trigger", part("trigger"));
    assert_eq!(trigger.task_id, draft.id);
    assert_eq!(trigger.status, TaskStatus::Queued);

    let import: TaskBundleImportResponse = round_trip("import", part("bundleImport"));
    assert_eq!(import.tasks.len(), import.client_ref_to_task_id.len());
    assert_eq!(import.tasks[0].status, None);
    for id in &import.eligible_task_ids {
        let receipt = import.tasks.iter().find(|receipt| &receipt.id == id);
        let receipt = receipt.expect("an eligible ID names a receipt");
        assert_eq!(receipt.status, Some(TaskStatus::Queued));
    }
}

#[test]
fn request_examples_decode_and_validate() {
    let requests = example("requests.json");
    let part = |key: &str| member(&requests, key);
    assert_eq!(requests.as_object().expect("an object").len(), 7);

    let group: TaskDefinition = decode("group", part("submitCoordination"));
    assert_eq!(group.kind, TaskKind::Coordination);
    assert_eq!(group.validate(), Ok(()));
    let invalid = Err(TaskValidationError::InvalidCoordination);
    assert_eq!(group.validate_draft(), invalid);
    let mut dependent = group.clone();
    dependent.dependencies = vec![protocol::Dependency::finished(
        TaskId::new("ABCDEFGHJKMNPQ01").unwrap(),
    )];
    assert_eq!(dependent.validate(), invalid);

    // `kind` defaults to `execution`.
    let task: TaskDefinition = decode("execution", part("submitExecution"));
    assert_eq!(task.kind, TaskKind::Execution);
    assert_eq!(task.validate(), Ok(()));

    let draft: TaskDefinition = decode("draft", part("draft"));
    assert_eq!(draft.validate_draft(), Ok(()));
    assert_eq!(draft.validate(), Err(TaskValidationError::EmptyPrompt));

    let patches: Vec<PendingTaskUpdate> = round_trip("patch", part("patch"));
    assert_eq!(patches.len(), 4);
    // `null` clears a clearable member; an omitted member is unchanged.
    let routing = patches[1].routing.as_ref().expect("routing");
    assert_eq!(routing.required_capabilities, None);
    assert_eq!(routing.preferred_worker_id, None);
    assert!(serde_json::from_value::<PendingTaskUpdate>(
        serde_json::json!({"routing":{"preferredRole":null}})
    )
    .is_err());
    let limits = patches[1].execution.as_ref().expect("execution");
    assert_eq!(limits.timeout_seconds, Some(Some(1800)));
    assert_eq!(limits.preferred_model, None);
    assert_eq!(patches[3].input, Some(None));
    // The kind, identity, and relationships are immutable.
    for field in ["kind", "parentTaskId", "sourceTaskId", "clientRef"] {
        let body = format!(r#"{{"{field}":null}}"#);
        assert!(serde_json::from_str::<PendingTaskUpdate>(&body).is_err());
    }

    let cancel: CancelTaskRequest = round_trip("cancel", part("cancel"));
    assert_eq!(cancel.validate(), Ok(()));

    let import: TaskBundleImportRequest = decode("import", part("bundleImport"));
    assert_eq!(import.validate(), Ok(()));
    assert_eq!(import.tasks[0].kind, TaskKind::Coordination);

    let controls: Vec<TaskControlRequest> = round_trip("control", part("control"));
    assert_eq!(controls[0].operation(), ControlOperation::Append);
    assert_eq!(controls[0].after_round(), Some(2));
    assert_eq!(controls[1].operation(), ControlOperation::Interrupt);
    assert_eq!(controls[2].operation(), ControlOperation::Close);
    for control in &controls {
        assert_eq!(control.validate(), Ok(()));
    }
    let pause: TaskControlRequest =
        serde_json::from_str(r#"{"requestId":"req_p","operation":"interrupt"}"#).unwrap();
    assert_eq!(pause.validate(), Ok(()));
    // No delivery-mode field remains on the wire.
    assert!(serde_json::from_str::<TaskControlRequest>(
        r#"{"requestId":"req_d","operation":"append","message":"x","delivery":"followUp"}"#
    )
    .is_err());
}

#[test]
fn control_replies_use_the_current_vocabulary() {
    let replies: Vec<TaskControlReply> = load("control-replies.json");
    let mut accepted_seen = false;
    for reply in &replies {
        if reply.outcome == ControlOutcome::Accepted {
            assert_eq!(reply.reason, None);
            accepted_seen = true;
        } else {
            assert!(reply.reason.is_some());
        }
    }
    assert!(accepted_seen);
    assert!(replies
        .iter()
        .any(|reply| reply.operation == ControlOperation::Interrupt
            && reply.outcome == ControlOutcome::Accepted));
    // `supersededByInterrupt` is a non-retryable non-delivery proof on the wire.
    assert!(replies
        .iter()
        .any(|reply| reply.reason == Some(ControlReason::SupersededByInterrupt)));
    assert_eq!(replies[0].reason, Some(ControlReason::NotSupported));
    // An accepted idle input anticipates a new Round keyed by its exact request ID.
    let idle_start = replies
        .iter()
        .find(|reply| reply.request_id == "req_idle_1")
        .expect("an accepted idle input");
    assert_eq!(idle_start.round_number, Some(2));
    assert!(idle_start.starts_round);
    // The Worker no longer holds or queues Append messages.
    for removed in [
        r#""heldByWorker""#,
        r#""queueFull""#,
        r#""taskNotDispatched""#,
    ] {
        assert!(serde_json::from_str::<ControlReason>(removed).is_err());
    }
    assert_eq!(
        serde_json::from_str::<ControlReason>(r#""taskNotLive""#).unwrap(),
        ControlReason::TaskNotLive
    );
    assert_eq!(
        serde_json::from_str::<ControlReason>(r#""roundMismatch""#).unwrap(),
        ControlReason::RoundMismatch
    );
}

#[test]
fn error_examples_use_the_stable_body() {
    let errors = example("errors.json");
    let expected = TaskValidationError::InvalidCoordination.to_string();
    let mut coordination_seen = false;
    for entry in errors.as_array().expect("an errors array") {
        let status = entry["status"].as_u64().expect("an HTTP status");
        assert!((400..500).contains(&status));
        assert!(entry["request"].is_string());
        let body: ErrorResponse = round_trip("error body", member(entry, "body"));
        // A `4xx` never carries `requestId`.
        assert_eq!(body.request_id, None);
        coordination_seen |= body.message == expected;
    }
    assert!(coordination_seen, "the coordination message drifted");
}

#[test]
fn lifecycle_reports_and_receipts_have_one_closed_wire_shape() {
    use protocol::{LifecycleEvent, LifecycleReceipt, LifecycleReport, RoundEndReason};

    let report = LifecycleReport {
        seq: 1,
        observed_at_ms: 1_764_070_000_123,
        event: LifecycleEvent::Settle {
            round_number: 2,
            reason: RoundEndReason::Idle,
        },
    };
    assert_eq!(report.validate(), Ok(()));
    let value = serde_json::to_value(&report).unwrap();
    assert_eq!(value["event"]["kind"], "settle");
    assert!(value["event"].get("output").is_none());
    assert!(value["event"].get("usage").is_none());
    assert!(value["event"].get("progress").is_none());
    let decoded: LifecycleReport = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, report);
    assert_eq!(decoded.digest(), report.digest());

    let receipt = LifecycleReceipt {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        seq: 1,
        duplicate: true,
    };
    assert_eq!(
        serde_json::to_value(&receipt).unwrap(),
        serde_json::json!({
            "taskId": "ABCDEFGHJKMNPQRS",
            "seq": 1,
            "duplicate": true
        })
    );
    // The closed event set has no untyped or removed transition.
    for removed in [
        r#"{"kind":"finishRound"}"#.to_string(),
        r#"{"kind":"close"}"#.to_string(),
    ] {
        assert!(serde_json::from_str::<LifecycleEvent>(&removed).is_err());
    }
}
