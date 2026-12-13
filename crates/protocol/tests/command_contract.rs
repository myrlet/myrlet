//! Canonical command payloads are validated independently of browser read projections.
use protocol::{
    AppendDelivery, CancelTaskRequest, ControlOperation, ControlOutcome, ControlReason,
    ErrorResponse, PendingTaskUpdate, SubmitTaskResponse, TaskBundleImportRequest,
    TaskBundleImportResponse, TaskControlReply, TaskControlRequest, TaskDefinition, TaskId,
    TaskKind, TaskReceipt, TaskStatus, TaskValidationError, TriggerTaskResponse,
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
    dependent.dependencies = vec![TaskId::new("ABCDEFGHJKMNPQ01")];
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
    assert_eq!(routing.preferred_role, Some(None));
    assert_eq!(routing.required_capabilities, None);
    assert_eq!(routing.preferred_worker_id, None);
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
    assert_eq!(controls[0].operation, ControlOperation::Append);
    assert_eq!(controls[1].operation, ControlOperation::Close);
    for control in &controls {
        assert_eq!(control.validate(), Ok(()));
    }
}

#[test]
fn control_replies_use_the_current_vocabulary() {
    let replies: Vec<TaskControlReply> = load("control-replies.json");
    let mut follow_up_accepted = false;
    for reply in &replies {
        if reply.outcome == ControlOutcome::Accepted {
            assert_eq!(reply.reason, None);
            follow_up_accepted |= reply.delivery == Some(AppendDelivery::FollowUp);
        } else {
            assert!(reply.reason.is_some());
            assert_eq!(reply.delivery, None);
        }
    }
    assert!(follow_up_accepted);
    assert_eq!(replies[0].reason, Some(ControlReason::NotSupported));
    // The Worker no longer holds or queues Append messages.
    for removed in [r#""heldByWorker""#, r#""queueFull""#] {
        assert!(serde_json::from_str::<ControlReason>(removed).is_err());
    }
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
