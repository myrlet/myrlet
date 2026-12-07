//! Cross-checks the Web's checked-in wire fixtures against the canonical Rust DTOs.
//!
//! `apps/web/src/test/fixtures/protocol/` is the shared contract sample. The Web
//! test assigns each JSON file to its TypeScript interface; this test proves the
//! same bytes deserialize into the Rust DTO and re-serialize unchanged, so a
//! renamed, added, or dropped wire field breaks one side or the other.

use std::path::PathBuf;

use myrlet_protocol::{
    CancelTaskRequest, GlobalSnapshot, HubEventEnvelope, SnapshotTaskSummary, TaskReadResponse,
    TaskRecord, TaskStatus, WorkerInventory, SNAPSHOT_SCHEMA_VERSION,
};
use serde::de::DeserializeOwned;
use serde::Serialize;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/web/src/test/fixtures/protocol")
        .join(name)
}

fn fixture(name: &str) -> serde_json::Value {
    let raw = std::fs::read_to_string(fixture_path(name))
        .unwrap_or_else(|error| panic!("read {name}: {error}"));
    serde_json::from_str(&raw).unwrap_or_else(|error| panic!("parse {name}: {error}"))
}

/// Deserialize the fixture into its Rust DTO and re-serialize it. The result must
/// be structurally identical: same keys, same camelCase names, and the same
/// omitted-versus-`null` behavior for every optional field.
fn assert_round_trip<T>(name: &str) -> T
where
    T: Serialize + DeserializeOwned,
{
    let value = fixture(name);
    let decoded: T = serde_json::from_value(value.clone())
        .unwrap_or_else(|error| panic!("{name} must deserialize as the Rust DTO: {error}"));
    let encoded = serde_json::to_value(&decoded)
        .unwrap_or_else(|error| panic!("{name} must re-serialize as the Rust DTO: {error}"));
    assert_eq!(encoded, value, "{name} drifted from the Rust wire shape");
    decoded
}

#[test]
fn task_record_fixture_matches_the_rust_wire_shape() {
    let record: TaskRecord = assert_round_trip("task-record.json");
    assert!(record.terminal_at_ms.is_some());
    assert!(record.archived_at_ms.is_some());
    assert_eq!(
        record.task.execution.preferred_session_id.as_deref(),
        Some("01a24ec8-5108-72c3-b127-dcf5aca3d2ee")
    );
}

#[test]
fn snapshot_fixtures_match_the_rust_wire_shape() {
    let summary: SnapshotTaskSummary = assert_round_trip("snapshot-task-summary.json");
    assert_eq!(summary.status, TaskStatus::Dispatched);
    let snapshot: GlobalSnapshot = assert_round_trip("snapshot.json");
    assert_eq!(snapshot.schema_version, SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(snapshot.tasks.len(), 1);
    assert_eq!(snapshot.workers.len(), 1);
}

#[test]
fn task_read_fixtures_match_the_untagged_union() {
    let reads: Vec<TaskReadResponse> = assert_round_trip("task-read.json");
    assert_eq!(reads.len(), 2);
    assert!(matches!(reads[0], TaskReadResponse::Full { .. }));
    assert!(matches!(reads[1], TaskReadResponse::Related { .. }));
}

#[test]
fn cancel_request_and_inventory_fixtures_match_the_rust_wire_shape() {
    let cancel: CancelTaskRequest = assert_round_trip("cancel-request.json");
    assert_eq!(
        cancel.reason.as_deref(),
        Some("Operator cancelled after review.")
    );
    let inventory: WorkerInventory = assert_round_trip("worker-inventory.json");
    assert_eq!(inventory.slots, 2);
    assert_eq!(inventory.executor_kinds().count(), 2);
}

#[test]
fn hub_event_fixture_covers_every_emitted_kind() {
    let events: Vec<HubEventEnvelope> = assert_round_trip("hub-event.json");
    let mut kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    kinds.sort_unstable();
    assert_eq!(
        kinds,
        [
            "admin.credential_revoked",
            "admin.web_token_changed",
            "capability.changed",
            "settings.security_trust",
            "space.changed",
            "task.activity",
            "task.archive",
            "task.cancel_reported",
            "task.cancelled",
            "task.created",
            "task.deliverable",
            "task.dispatched",
            "task.finished",
            "task.owner_changed",
            "task.progress",
            "task.queued",
            "task.updated",
            "worker.approved",
            "worker.inventory_reported",
            "worker.paired",
            "worker.revoked",
            "worker.rotated",
            "worker.updated",
        ]
    );
}
