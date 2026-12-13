//! Cross-checks the Web's checked-in wire fixtures against the canonical Rust DTOs.
//!
//! `apps/web/src/test/fixtures/protocol/` is the shared contract sample. The Web
//! test assigns each JSON file to its TypeScript interface; this test proves the
//! same bytes deserialize into the Rust DTO and re-serialize unchanged, so a
//! renamed, added, or dropped wire field breaks one side or the other.

use std::path::PathBuf;

use protocol::{
    CancelState, ExecutorKind, GlobalSnapshot, HubEventEnvelope, PermissionTier, RunEndOutcome,
    SnapshotTaskSummary, TaskReadResponse, TaskRecord, TaskStatus, WorkerApprovalStatus,
    WorkerInventory, SNAPSHOT_SCHEMA_VERSION,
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
        record.task.execution.preferred_model.as_deref(),
        Some("claude-sonnet-5-5")
    );
    // Literal wire values the Web unions model.
    assert_eq!(
        record.state,
        protocol::TaskState::Execution(TaskStatus::Finished)
    );
    assert_eq!(record.executor_kind, Some(ExecutorKind::Claude));
    assert_eq!(record.cancel_state, None);
    assert_eq!(
        record.run.as_ref().and_then(|run| run.end_outcome),
        Some(RunEndOutcome::Completed)
    );
}

#[test]
fn snapshot_fixtures_match_the_rust_wire_shape() {
    let summary: SnapshotTaskSummary = assert_round_trip("snapshot-task-summary.json");
    assert_eq!(
        summary.state,
        protocol::TaskState::Execution(TaskStatus::Dispatched)
    );
    assert_eq!(summary.cancel_state, Some(CancelState::Uncertain));
    assert_eq!(
        summary.archived_at_ms, None,
        "the fixture summary is not archived"
    );
    let snapshot: GlobalSnapshot = assert_round_trip("snapshot.json");
    assert_eq!(snapshot.schema_version, SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(snapshot.tasks.len(), 1);
    assert_eq!(snapshot.workers.len(), 1);
    let worker = &snapshot.workers[0];
    assert_eq!(worker.approval, WorkerApprovalStatus::Approved);
    assert_eq!(worker.permission_tier, PermissionTier::Owner);
    assert_eq!(
        worker
            .inventory
            .as_ref()
            .expect("fixture worker inventory")
            .executor_kinds()
            .collect::<Vec<_>>(),
        [ExecutorKind::Claude, ExecutorKind::Codex]
    );
}

#[test]
fn task_read_fixtures_match_the_untagged_union() {
    let reads: Vec<TaskReadResponse> = assert_round_trip("task-read.json");
    assert_eq!(reads.len(), 2);
    assert!(matches!(reads[0], TaskReadResponse::Full { .. }));
    assert!(matches!(reads[1], TaskReadResponse::Related { .. }));
}

#[test]
fn inventory_fixture_matches_the_rust_wire_shape() {
    let inventory: WorkerInventory = assert_round_trip("worker-inventory.json");
    assert_eq!(inventory.slots, 2);
    assert_eq!(inventory.executor_kinds().count(), 2);
}

#[test]
fn hub_event_fixture_round_trips_and_is_unique() {
    let events: Vec<HubEventEnvelope> = assert_round_trip("hub-event.json");
    let mut kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    kinds.sort_unstable();
    let mut unique = kinds.clone();
    unique.dedup();
    assert_eq!(kinds, unique, "the shared event fixture repeats a kind");
    // Canonical coverage against `store::events::EMITTED_EVENT_KINDS` lives in
    // `crates/store/tests/event_kinds_test.rs`; this test proves the fixture bytes
    // deserialize into the envelope DTO and that the key kinds the Web handles are present.
    for kind in [
        "task.archive",
        "settings.security_trust",
        "task.cancel_reported",
    ] {
        assert!(kinds.contains(&kind), "fixture is missing {kind}");
    }
}
