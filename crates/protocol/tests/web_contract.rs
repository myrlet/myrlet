//! Cross-checks the Web's checked-in wire fixtures against the canonical Rust DTOs.
//!
//! `apps/web/src/test/fixtures/protocol/` is the shared contract sample. The Web
//! test assigns each JSON file to its TypeScript interface; this test proves the
//! same bytes deserialize into the Rust DTO and re-serialize unchanged, so a
//! renamed, added, or dropped wire field breaks one side or the other.

use std::path::PathBuf;

use protocol::{
    ActivityItem, ActivityPage, CancelState, CapabilityListResponse, CoordinationState,
    ErrorResponse, ExecutorKind, GlobalSnapshot, HubEventEnvelope, InboxCursor, InboxPage,
    PermissionTier, Prompt, PromptListResponse, RoundDetail, RoundEndReason, RoundPage, RoundStats,
    RoundSummary, RunEndOutcome, SecurityTrustSettings, SnapshotTaskSummary, SpaceAccessLevel,
    SpaceGrantListResponse, SpaceListResponse, TaskCursor, TaskEligibility, TaskKind,
    TaskListResponse, TaskReadResponse, TaskRecord, TaskState, TaskStatus, WorkerApprovalStatus,
    WorkerDetailView, WorkerInventory,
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
    assert_eq!(record.task.kind, TaskKind::Execution);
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
    // The derived Round aggregates and claim-release facts are first-class record members.
    assert_eq!(record.rounds.current, None);
    assert_eq!(record.rounds.observed, 1);
    assert_eq!(record.rounds.settled, 1);
    assert_eq!(record.rounds.completed_steps, 2);
    assert_eq!(record.rounds.known_steps, 2);
    assert_eq!(record.rounds.active_ms, 290_000);
    assert!(record.rounds.usage.is_some());
    assert!(record.claim_released_at_ms.is_some());
    assert!(record.deliverable.result.is_some());
}

#[test]
fn snapshot_fixtures_match_the_rust_wire_shape() {
    let summary: SnapshotTaskSummary = assert_round_trip("snapshot-task-summary.json");
    assert_eq!(
        summary.state,
        protocol::TaskState::Execution(TaskStatus::Running)
    );
    assert_eq!(summary.cancel_state, Some(CancelState::Uncertain));
    assert_eq!(summary.rounds.current, Some(2));
    assert!(summary.worker_online);
    assert!(summary.control_available);
    assert_eq!(
        summary.archived_at_ms, None,
        "the fixture summary is not archived"
    );
    let snapshot: GlobalSnapshot = assert_round_trip("snapshot.json");
    assert_eq!(snapshot.tasks.len(), 4);
    assert_eq!(snapshot.tasks.len() as u64, snapshot.total_tasks);
    let group = snapshot
        .tasks
        .iter()
        .find(|t| t.state == TaskState::Coordination(CoordinationState::Active))
        .unwrap();
    assert_eq!(group.subtree.total, 3);
    assert_eq!(group.claimed_worker_id, None);
    assert_eq!(group.finished_at_ms, None);
    assert_eq!(
        snapshot
            .tasks
            .iter()
            .filter(|t| t.state == TaskState::Execution(TaskStatus::Running))
            .count(),
        1
    );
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
    let active = TaskState::Coordination(CoordinationState::Active);
    let TaskReadResponse::Full { task, related, .. } = &reads[0] else {
        panic!("expected full Task")
    };
    assert_eq!(task.state, TaskState::Execution(TaskStatus::Idle));
    // Live control availability is a record fact now, not a separately sampled state.
    assert!(task.control_available);
    assert!(task.worker_online);
    assert_eq!(related[0].state, active);
    let TaskReadResponse::Related { summary } = &reads[1] else {
        panic!("expected related Task")
    };
    assert_eq!(summary.state, active);
}

#[test]
fn inventory_fixture_matches_the_rust_wire_shape() {
    let inventory: WorkerInventory = assert_round_trip("worker-inventory.json");
    assert_eq!(inventory.slots, 2);
    assert_eq!(inventory.executor_kinds().count(), 2);
    assert_eq!(inventory.os_family, Some(protocol::OsFamily::Linux));
}

#[test]
fn hub_event_fixture_round_trips_and_is_unique() {
    let events: Vec<HubEventEnvelope> = assert_round_trip("hub-event.json");
    for event in &events {
        match event.kind.split_once('.').unwrap().0 {
            "worker" => assert!(event.payload["workerId"].is_string()),
            "task" => assert!(event.payload["taskId"].is_string()),
            _ => {}
        }
    }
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
        "task.lifecycle",
        "settings.security_trust",
        "task.cancel_reported",
    ] {
        assert!(kinds.contains(&kind), "fixture is missing {kind}");
    }
}

#[test]
fn a_finished_group_has_no_execution_or_archival_stamp() {
    let group: TaskRecord = assert_round_trip("task-record-coordination.json");
    assert_eq!(
        group.state,
        TaskState::Coordination(CoordinationState::Finished)
    );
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
    assert_eq!(group.rounds, RoundStats::default());
    assert!(group.claim_released_at_ms.is_none());
    assert!(group.last_rejected_request_id.is_none());
    // Cancelled children are terminal and stay visible in the counts.
    let counts = &group.subtree;
    assert!(counts.cancelled > 0);
    assert_eq!(counts.finished + counts.cancelled, counts.total);
}

#[test]
fn task_list_continues_from_the_last_summary() {
    let list: TaskListResponse = assert_round_trip("task-list.json");
    assert!(list.truncated);
    let last = list.tasks.last().expect("a listed task");
    let next = list.next_cursor.as_deref().expect("a next cursor");
    let cursor = TaskCursor::decode(next).expect("the cursor decodes");
    assert_eq!(cursor.id, last.id);
    assert_eq!(cursor.created_at_ms, last.created_at_ms);
}

#[test]
fn activity_page_covers_every_kind_once() {
    let raw = fixture("activity-page.json");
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
        "output",
        "omitted",
    ];
    assert_eq!(kinds, expected);

    let page: ActivityPage = assert_round_trip("activity-page.json");
    let last = page.items.last().expect("an item");
    assert!(last.is_omitted());
    let output = &page.items[page.items.len() - 2];
    assert!(matches!(
        &output.data,
        protocol::ActivityData::Output(data) if data.text == "Verification complete."
    ));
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
fn round_page_fixtures_match_the_rust_wire_shape() {
    let page: RoundPage = assert_round_trip("round-page.json");
    assert_eq!(page.rounds.len(), 2);
    assert_eq!(page.rounds[0].number, 1);
    assert_eq!(page.rounds[0].reason, Some(RoundEndReason::Idle));
    assert_eq!(page.rounds[1].number, 2);
    assert_eq!(page.rounds[1].ended_at_ms, None);
    assert_eq!(page.next_after, Some(2));
    let summary: RoundSummary = page.rounds[0].clone();
    assert_eq!(summary.task_id, page.rounds[1].task_id);
    assert!(summary.has_result);
}

#[test]
fn round_detail_fixture_matches_the_flattened_rust_wire_shape() {
    let detail: RoundDetail = assert_round_trip("round-detail.json");
    assert_eq!(detail.summary.number, 1);
    assert_eq!(detail.summary.task_id.as_str(), "ABCDEFGHJKMNPQ02");
    assert_eq!(detail.summary.reason, Some(RoundEndReason::Idle));
    assert!(detail.summary.has_result);
    let progress = detail
        .progress
        .as_ref()
        .expect("the fixture Round has progress");
    assert_eq!(
        progress.iter().map(|step| step.index).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(
        detail.result.as_deref(),
        Some("# Round 1\n\nVerification complete.")
    );
}

#[test]
fn inbox_page_fixture_matches_the_rust_wire_shape() {
    let page: InboxPage = assert_round_trip("inbox-page.json");
    assert_eq!(page.messages.len(), 2);
    assert!(page.messages[0].read_at_ms.is_none());
    assert_eq!(page.messages[1].read_at_ms, Some(1_797_120_350_000));
    for message in &page.messages {
        // The current Web contract covers shared notice messages only; decision
        // lifecycle fields stay absent until the Web response surface is added.
        assert!(message.decision.is_none());
        assert!(message.answer.is_none());
        assert!(message.withdrawn_at_ms.is_none());
    }
    let cursor = InboxCursor::decode(page.next_cursor.as_deref().expect("a next cursor"))
        .expect("the Inbox cursor decodes");
    let last = page.messages.last().expect("a last message");
    assert_eq!(cursor.created_at_ms, last.created_at_ms);
    assert_eq!(cursor.id, last.id);
}

#[test]
fn task_eligibility_fixture_matches_the_rust_wire_shape() {
    let eligibility: TaskEligibility = assert_round_trip("task-eligibility.json");
    assert!(!eligibility.claimable);
    assert_eq!(eligibility.blocked_by.len(), 1);
    assert_eq!(eligibility.blocked_by[0].status, TaskStatus::Running);
    assert_eq!(eligibility.diagnostics.online_eligible_worker_count, 1);
    assert_eq!(eligibility.diagnostics.missing_capabilities, ["docker"]);
    assert_eq!(
        eligibility.diagnostics.worker_with_preferred_role_online,
        Some(false)
    );
    assert_eq!(
        eligibility
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(true)
    );
    assert_eq!(eligibility.diagnostics.queued_for_ms, Some(120_000));
}

#[test]
fn worker_detail_fixture_matches_the_rust_wire_shape() {
    let detail: WorkerDetailView = assert_round_trip("worker-detail.json");
    assert_eq!(detail.worker.worker_id.as_str(), "0123456789ABCDEF");
    assert_eq!(detail.worker.permission_tier, PermissionTier::Owner);
    assert_eq!(detail.worker.name.as_deref(), Some("builder"));
    assert_eq!(detail.created_at_ms, Some(1_797_110_000_000));
    assert_eq!(detail.rotated_at_ms, Some(1_797_120_000_000));
    assert_eq!(
        detail.claimable_task_ids,
        [protocol::TaskId::new("ABCDEFGHJKMNPQ03").unwrap()]
    );
}

#[test]
fn space_fixtures_match_the_rust_wire_shape() {
    let spaces: SpaceListResponse = assert_round_trip("space-list.json");
    assert_eq!(spaces.spaces.len(), 2);
    assert_eq!(spaces.spaces[0].id.as_str(), "general");
    assert_eq!(spaces.spaces[1].name, "Release");

    let grants: SpaceGrantListResponse = assert_round_trip("space-grants.json");
    assert_eq!(grants.space_id.as_str(), "release");
    assert_eq!(grants.grants.len(), 2);
    assert_eq!(grants.grants[0].level, SpaceAccessLevel::Collaborate);
    assert_eq!(grants.grants[1].level, SpaceAccessLevel::Read);
    assert!(grants
        .grants
        .iter()
        .all(|grant| grant.space_id == grants.space_id));
}

#[test]
fn management_fixtures_match_the_rust_wire_shape() {
    let capabilities: CapabilityListResponse = assert_round_trip("capabilities.json");
    assert_eq!(capabilities.capabilities.len(), 2);
    assert_eq!(capabilities.capabilities[0].name, "docker");

    let prompts: PromptListResponse = assert_round_trip("prompts.json");
    assert_eq!(prompts.prompts.len(), 2);
    assert_eq!(prompts.prompts[0].id, "hub");
    assert!(prompts.prompts[0].is_default);
    assert_eq!(prompts.prompts[1].byte_length, 64);
    assert!(!prompts.prompts[1].is_default);

    let prompt: Prompt = assert_round_trip("prompt-record.json");
    assert_eq!(prompt.id, "space:release");
    assert_eq!(prompt.text, "Follow the release checklist.");

    let trust: SecurityTrustSettings = assert_round_trip("security-trust.json");
    assert!(trust.require_worker_approval);
}

#[test]
fn error_fixture_matches_the_rust_wire_shape() {
    let error: ErrorResponse = assert_round_trip("error.json");
    assert_eq!(error.error, "Forbidden");
    assert_eq!(
        error.hint.as_deref(),
        Some("Sign in with an Admin credential")
    );
    assert_eq!(error.required_tier.as_deref(), Some("admin"));
    assert_eq!(error.current_tier.as_deref(), Some("owner"));
    assert!(error.field.is_none());
    assert!(error.param.is_none());
    assert!(error.request_id.is_none());
}
