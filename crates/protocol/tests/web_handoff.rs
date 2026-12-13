//! Keeps the Web handoff examples equal to the canonical Rust wire shapes.
//!
//! `docs/contributing/web-handoff/` holds the machine-readable examples that
//! `docs/contributing/web-handoff.md` cites. A response example must deserialize into its
//! Rust DTO and re-serialize unchanged, so a renamed, added, or dropped wire field breaks
//! here. A request example must decode and pass the protocol validation the Hub applies.
//! Event `payload` objects and error `message` strings are produced outside this crate and
//! are illustrative; the store and Hub tests own them.

use std::collections::BTreeSet;
use std::path::PathBuf;

use protocol::{
    ActivityItem, ActivityPage, AppendDelivery, CancelTaskRequest, ControlOperation,
    ControlOutcome, ControlReason, CoordinationState, ErrorResponse, ExecutionState,
    GlobalSnapshot, HubEventEnvelope, PendingTaskUpdate, SubmitTaskResponse,
    TaskBundleImportRequest, TaskBundleImportResponse, TaskControlReply, TaskControlRequest,
    TaskCursor, TaskDefinition, TaskId, TaskKind, TaskListResponse, TaskReadResponse, TaskReceipt,
    TaskRecord, TaskState, TaskStatus, TaskValidationError, TriggerTaskResponse,
    SNAPSHOT_SCHEMA_VERSION,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

const EXAMPLES: &[&str] = &[
    "activity-page.json",
    "control-replies.json",
    "errors.json",
    "hub-events.json",
    "receipts.json",
    "requests.json",
    "snapshot.json",
    "task-list.json",
    "task-read.json",
    "task-record-coordination.json",
    "task-record.json",
];

const ACTIVE_GROUP: TaskState = TaskState::Coordination(CoordinationState::Active);
const FINISHED_GROUP: TaskState = TaskState::Coordination(CoordinationState::Finished);

fn execution(status: TaskStatus) -> TaskState {
    TaskState::Execution(status)
}

fn examples_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/contributing/web-handoff")
}

fn example(name: &str) -> Value {
    let raw = std::fs::read_to_string(examples_dir().join(name))
        .unwrap_or_else(|error| panic!("read {name}: {error}"));
    serde_json::from_str(&raw).unwrap_or_else(|error| panic!("parse {name}: {error}"))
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
fn every_example_file_is_verified_here() {
    let mut on_disk = BTreeSet::new();
    for entry in std::fs::read_dir(examples_dir()).expect("examples directory") {
        let name = entry.expect("directory entry").file_name();
        on_disk.insert(name.to_string_lossy().into_owned());
    }
    let listed: BTreeSet<String> = EXAMPLES.iter().map(|name| name.to_string()).collect();
    assert_eq!(on_disk, listed, "list every example file");
}

#[test]
fn task_records_expose_kind_and_status_together() {
    let record: TaskRecord = load("task-record.json");
    assert_eq!(record.state, execution(TaskStatus::Finished));
    assert_eq!(record.task.kind, TaskKind::Execution);
    assert!(record.terminal_at_ms.is_some());
    assert!(record.finished_at_ms.is_some());

    let group: TaskRecord = load("task-record-coordination.json");
    assert_eq!(group.state, FINISHED_GROUP);
    assert_eq!(group.task.kind, TaskKind::Coordination);
    assert_eq!(group.task.validate(), Ok(()));
    // A group has no claim, report, or stored lifecycle stamp, even when it displays finished.
    assert_eq!(group.claimed_worker_id, None);
    assert_eq!(group.slot_id, None);
    assert_eq!(group.executor_kind, None);
    assert_eq!(group.terminal_at_ms, None);
    assert_eq!(group.finished_at_ms, None);
    assert_eq!(group.archived_at_ms, None);
    assert!(group.run.is_none());
    assert!(group.progress.is_none());
    // Cancelled children are terminal and stay visible in the counts.
    let counts = &group.subtree;
    assert!(counts.cancelled > 0);
    assert_eq!(counts.finished + counts.cancelled, counts.total);
}

#[test]
fn snapshot_and_list_carry_no_event_cursor() {
    let raw = example("snapshot.json");
    assert!(raw.get("eventCursor").is_none());
    let snapshot: GlobalSnapshot = round_trip("snapshot.json", raw);
    assert_eq!(snapshot.schema_version, SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(snapshot.total_tasks, snapshot.tasks.len() as u64);
    let mut group = None;
    let mut executions = 0;
    let mut dispatched = 0;
    for task in &snapshot.tasks {
        match task.state {
            TaskState::Coordination(_) => group = Some(task),
            TaskState::Execution(TaskStatus::Dispatched) => {
                executions += 1;
                dispatched += 1;
            }
            TaskState::Execution(_) => executions += 1,
        }
    }
    // A dispatched child makes its group active.
    let group = group.expect("a coordination summary");
    assert_eq!(group.state, ACTIVE_GROUP);
    assert_eq!(dispatched, 1);
    assert_eq!(group.claimed_worker_id, None);
    assert_eq!(group.finished_at_ms, None);
    // Subtree counters count executions only, so the group is not in its own total.
    assert_eq!(group.subtree.total, executions);

    let raw = example("task-list.json");
    assert!(raw.get("eventCursor").is_none());
    let list: TaskListResponse = round_trip("task-list.json", raw);
    assert!(list.truncated);
    let last = list.tasks.last().expect("a listed task");
    let next = list.next_cursor.as_deref().expect("a next cursor");
    let cursor = TaskCursor::decode(next).expect("the cursor decodes");
    assert_eq!(cursor.id, last.id);
    assert_eq!(cursor.created_at_ms, last.created_at_ms);
}

#[test]
fn task_read_example_covers_both_union_variants() {
    let reads: Vec<TaskReadResponse> = load("task-read.json");
    assert_eq!(reads.len(), 2);
    match &reads[0] {
        TaskReadResponse::Full {
            task,
            related,
            execution_state,
            ..
        } => {
            assert_eq!(task.state, execution(TaskStatus::Dispatched));
            assert_eq!(*execution_state, Some(ExecutionState::Idle));
            assert_eq!(related[0].state, ACTIVE_GROUP);
        }
        TaskReadResponse::Related { .. } => panic!("expected a full read"),
    }
    match &reads[1] {
        TaskReadResponse::Related { summary } => assert_eq!(summary.state, ACTIVE_GROUP),
        TaskReadResponse::Full { .. } => panic!("expected a related read"),
    }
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
fn activity_page_covers_every_kind_once() {
    let raw = example("activity-page.json");
    let mut kinds = Vec::new();
    for item in raw["items"].as_array().expect("an items array") {
        kinds.push(item["kind"].as_str().expect("a kind"));
    }
    let expected = [
        "lifecycle",
        "message",
        "reasoning",
        "toolCall",
        "backgroundTask",
        "notification",
        "error",
        "unknown",
        "omitted",
    ];
    assert_eq!(kinds, expected);

    let page: ActivityPage = load("activity-page.json");
    let last = page.items.last().expect("an item");
    assert!(last.is_omitted());
    assert!(page.truncated);
    assert_eq!(page.next_seq, Some(last.seq));
    // `seq` orders the items but is not contiguous.
    let seqs: Vec<u64> = page.items.iter().map(|item| item.seq).collect();
    assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(seqs.windows(2).any(|pair| pair[1] - pair[0] > 1));

    // The specialized tool kinds are gone; such items are `toolCall` now.
    for kind in ["command", "fileRead", "fileChange"] {
        let item = format!(r#"{{"seq":1,"kind":"{kind}","data":{{}}}}"#);
        assert!(serde_json::from_str::<ActivityItem>(&item).is_err());
    }
}

#[test]
fn hub_events_have_no_sequence() {
    let raw = example("hub-events.json");
    let mut kinds = BTreeSet::new();
    for event in raw.as_array().expect("an events array") {
        assert!(event.get("seq").is_none());
        let kind = event["kind"].as_str().expect("a kind");
        assert!(kinds.insert(kind), "{kind} is repeated");
        let key = match kind.split_once('.').expect("a dotted kind").0 {
            "task" => "taskId",
            "worker" => "workerId",
            _ => continue,
        };
        assert!(event["payload"][key].is_string(), "{kind}");
    }
    let _: Vec<HubEventEnvelope> = load("hub-events.json");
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
