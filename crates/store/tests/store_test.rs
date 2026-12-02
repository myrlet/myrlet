//! End-to-end store tests over an in-memory Hub database.

use std::collections::HashSet;
use std::sync::Arc;

use myrlet_protocol::{
    ActivityItem, ActivityKind, ActivityStatus, ActivityUploadRequest, CancelTaskRequest,
    ClaimTaskRequest, FinishReportRequest, FinishTaskRequest, PairWorkerRequest, PendingTaskUpdate,
    PermissionTier, ProgressReportRequest, ResultReportRequest, RunRecord, TaskBundleImportRequest,
    TaskCancelledPayload, TaskDefinition, TaskId, TaskOwnerChangedPayload, TaskRecord, TaskStatus,
    TaskTreeDirection, Usage, WorkerId, WorkerInventory,
};
use myrlet_store::{HubStore, StoreError};

/// A no-filter list query bounded to `limit` summaries.
fn list_limit(limit: usize) -> myrlet_protocol::TaskListQuery {
    myrlet_protocol::TaskListQuery {
        limit: Some(limit),
        ..Default::default()
    }
}

const T0: i64 = 1_764_070_000_000;
const WORKER: &str = "wkr_000000000000";
const OTHER: &str = "wkr_111111111111";
const SLOT: &str = "slot-1";

fn worker() -> WorkerId {
    WorkerId::from(WORKER)
}

fn other() -> WorkerId {
    WorkerId::from(OTHER)
}

fn definition(title: &str) -> TaskDefinition {
    serde_json::from_value(serde_json::json!({ "title": title, "prompt": "do the thing" })).unwrap()
}

fn child(title: &str, parent: &TaskId) -> TaskDefinition {
    let mut definition = definition(title);
    definition.parent_task_id = Some(parent.clone());
    definition
}

fn cancel_request() -> CancelTaskRequest {
    serde_json::from_value(serde_json::json!({})).unwrap()
}

fn finish_request() -> FinishTaskRequest {
    serde_json::from_value(serde_json::json!({})).unwrap()
}

fn update_request(dependencies: Vec<TaskId>) -> PendingTaskUpdate {
    serde_json::from_value(serde_json::json!({ "dependencies": dependencies })).unwrap()
}

/// One step snapshot: `text` is the single step title, with an optional Task estimate.
fn progress(observed_at_ms: i64, text: &str) -> ProgressReportRequest {
    serde_json::from_value(serde_json::json!({
        "observedAtMs": observed_at_ms,
        "progress": [{ "index": 1, "title": text, "status": "running" }],
    }))
    .unwrap()
}

fn finish() -> FinishReportRequest {
    serde_json::from_value(serde_json::json!({})).unwrap()
}

fn result(observed_at_ms: i64, text: Option<&str>) -> ResultReportRequest {
    serde_json::from_value(serde_json::json!({ "observedAtMs": observed_at_ms, "text": text }))
        .unwrap()
}

fn inventory(capabilities: &[&str], slots: u16) -> WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": slots,
        "capabilities": capabilities,
        "executorKinds": ["claude"],
    }))
    .unwrap()
}

/// Pair a Worker, report an inventory, and approve it so ordinary claim tests can proceed.
async fn enrolled(store: &HubStore) -> WorkerId {
    enrolled_capabilities(store, &["shell"]).await
}

async fn enrolled_capabilities(store: &HubStore, capabilities: &[&str]) -> WorkerId {
    for name in capabilities {
        let request: myrlet_protocol::CreateCapabilityRequest = serde_json::from_value(
            serde_json::json!({ "name": name, "description": "test capability" }),
        )
        .unwrap();
        match store.add_capability(request, T0).await {
            Ok(_) | Err(StoreError::CapabilityExists) => {}
            Err(error) => panic!("register capability {name}: {error}"),
        }
    }
    pair(store).await;
    store
        .record_inventory(worker(), inventory(capabilities, 1), T0)
        .await
        .unwrap();
    store.approve_worker(worker(), T0).await.unwrap();
    worker()
}

async fn pair(store: &HubStore) -> (WorkerId, String) {
    let issued = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request = pair_request_for(issued.enrollment_code, WORKER);
    let (paired, _) = store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
    (paired.worker_id, paired.credential)
}

fn pair_request_for(enrollment_code: String, worker_id: &str) -> PairWorkerRequest {
    let body = serde_json::json!({ "enrollmentCode": enrollment_code, "workerId": worker_id });
    serde_json::from_value(body).unwrap()
}

/// Pair a second Worker so a test can exercise two distinct coordination callers.
async fn enrolled_other(store: &HubStore) -> WorkerId {
    let issued = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request = pair_request_for(issued.enrollment_code, OTHER);
    store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
    other()
}

/// Promote a Worker to the `owner` tier Task coordination requires.
async fn promote(store: &HubStore, worker_id: WorkerId) {
    store
        .update_worker_attributes(
            worker_id,
            myrlet_protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
}

async fn submit(store: &HubStore, key: &str, definition: TaskDefinition) -> TaskRecord {
    submit_as(store, key, definition, None).await
}

async fn submit_as(
    store: &HubStore,
    key: &str,
    definition: TaskDefinition,
    owner: Option<WorkerId>,
) -> TaskRecord {
    let (record, _, _) = store
        .create_task(key.into(), definition, owner, T0)
        .await
        .unwrap();
    record
}

fn claim(task_id: &TaskId) -> ClaimTaskRequest {
    ClaimTaskRequest {
        task_id: task_id.clone(),
        slot_id: SLOT.into(),
        executor_kind: None,
    }
}

fn claim_slot(task_id: &TaskId, slot_id: &str) -> ClaimTaskRequest {
    ClaimTaskRequest {
        task_id: task_id.clone(),
        slot_id: slot_id.into(),
        executor_kind: None,
    }
}

/// Submit one Task and claim it, returning the dispatched record.
async fn claimed(store: &HubStore, definition: TaskDefinition, key: &str) -> TaskRecord {
    let record = submit(store, key, definition).await;
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap()
        .0
        .task
}

#[tokio::test]
async fn submission_authorizes_ready_tasks_and_holds_blocked_ones() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    assert_eq!(root.status, TaskStatus::Queued);

    let first = submit(&store, "a", child("a", &root.id)).await;
    assert_eq!(first.status, TaskStatus::Queued, "no prerequisites yet");

    let mut blocked_definition = child("b", &root.id);
    blocked_definition.dependencies = vec![first.id.clone()];
    let blocked = submit(&store, "b", blocked_definition).await;
    assert_eq!(blocked.status, TaskStatus::Held);
    assert_eq!(blocked.blocked_by.len(), 1);
    assert_eq!(blocked.blocked_by[0].task_id, first.id);
    assert_eq!(blocked.blocked_by[0].status, TaskStatus::Queued);
}

#[tokio::test]
async fn a_mutation_returns_every_event_its_transaction_committed_in_sequence_order() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;

    // Creation of a ready Task commits both `task.created` (seq 1) and `task.queued` (seq 2).
    let (root, events, replay) = store
        .create_task("multi".into(), definition("root"), None, T0)
        .await
        .unwrap();
    assert!(!replay);
    let kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(kinds, ["task.created", "task.queued"]);
    assert_eq!(events[0].payload["status"], "queued");
    assert_eq!(events[0].payload["taskId"], root.id.as_str());
    let seqs: Vec<u64> = events.iter().map(|event| event.seq).collect();
    assert_eq!(
        seqs[1],
        seqs[0] + 1,
        "events arrive in durable sequence order, none overwritten"
    );

    // A dependency completed by `/finish` promotes it and returns its `task.queued` event
    // after the `task.finished` one, so the live stream sees the promoted Task too.
    let prerequisite = submit(&store, "prereq", child("prereq", &root.id)).await;
    let dispatched = store
        .claim_task(worker(), claim(&prerequisite.id), T0)
        .await
        .unwrap()
        .0
        .task;
    assert_eq!(dispatched.status, TaskStatus::Dispatched);
    let mut dependent_definition = child("dependent", &root.id);
    dependent_definition.dependencies = vec![prerequisite.id.clone()];
    let dependent = submit(&store, "dependent", dependent_definition).await;
    assert_eq!(dependent.status, TaskStatus::Held);

    let (_, finish_events) = store
        .record_finish(worker(), dispatched.id.clone(), finish(), T0)
        .await
        .unwrap();
    let finish_kinds: Vec<&str> = finish_events
        .iter()
        .map(|event| event.kind.as_str())
        .collect();
    assert_eq!(finish_kinds, ["task.finished", "task.queued"]);
    assert!(
        finish_events[1].seq > finish_events[0].seq,
        "the promotion event follows the finish event in durable order"
    );
    assert_eq!(
        finish_events[1].payload["taskId"].as_str(),
        Some(dependent.id.as_str()),
        "the promoted dependent's queued event is published"
    );

    // An idempotent replay publishes nothing: the transaction wrote no new events.
    let (_, replay_events, replay) = store
        .create_task("multi".into(), definition("root"), None, T0)
        .await
        .unwrap();
    assert!(replay);
    assert!(replay_events.is_empty());
}

#[tokio::test]
async fn a_duplicate_cancellation_report_is_recorded_without_a_second_event() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("cancel-report"), "cancel-report").await;
    store
        .cancel_task(
            "cancel-op".into(),
            record.id.clone(),
            cancel_request(),
            None,
            T0,
        )
        .await
        .unwrap();
    let report = TaskCancelledPayload {
        task_id: record.id.clone(),
        state: myrlet_protocol::CancelState::Confirmed,
        reason: Some("operator".into()),
    };

    let (recorded, event) = store
        .record_cancellation_report(worker(), report.clone(), T0 + 1)
        .await
        .unwrap();
    assert!(recorded, "the first report is recorded");
    assert!(
        event.is_some(),
        "the first report changes state and emits an event"
    );

    // A lost-ACK replay of the same state is acknowledged but changes nothing.
    let (recorded, event) = store
        .record_cancellation_report(worker(), report, T0 + 2)
        .await
        .unwrap();
    assert!(recorded, "an already-durable state is acknowledged");
    assert!(
        event.is_none(),
        "a duplicate report emits no second state-change event"
    );

    // The Snapshot summary carries the cancellation answer, so an uncertain
    // cancellation stays visible without a second full Task read.
    let snapshot = store
        .list_snapshot(HashSet::new(), 10, T0 + 3)
        .await
        .unwrap();
    let summary = snapshot
        .tasks
        .iter()
        .find(|task| task.id == record.id)
        .expect("the cancelled Task is in the Snapshot");
    assert_eq!(
        summary.cancel_state,
        Some(myrlet_protocol::CancelState::Confirmed)
    );
}

#[tokio::test]
async fn a_cancellation_report_for_a_non_cancelled_task_is_not_recorded() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(
        &store,
        definition("cancel-unrequested"),
        "cancel-unrequested",
    )
    .await;
    let report = TaskCancelledPayload {
        task_id: record.id.clone(),
        state: myrlet_protocol::CancelState::Uncertain,
        reason: None,
    };

    let (recorded, event) = store
        .record_cancellation_report(worker(), report, T0 + 1)
        .await
        .unwrap();
    assert!(
        !recorded,
        "an answer the Hub never requested is not recorded"
    );
    assert!(event.is_none(), "an ignored answer emits no event");
    let task = store.get_task(record.id).await.unwrap();
    assert_eq!(task.status, TaskStatus::Dispatched);
    assert_eq!(
        task.cancel_state, None,
        "the stored cancellation answer is untouched"
    );
}

#[tokio::test]
async fn idempotency_is_scoped_to_the_effective_caller() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    promote(&store, worker()).await;
    let _ = enrolled_other(&store).await;
    promote(&store, other()).await;

    // Same caller, same key, same request replays the original Task.
    let (first, _, replay) = store
        .create_task("shared".into(), definition("one"), Some(worker()), T0)
        .await
        .unwrap();
    assert!(!replay);
    let (again, _, replay) = store
        .create_task("shared".into(), definition("one"), Some(worker()), T0)
        .await
        .unwrap();
    assert!(replay);
    assert_eq!(again.id, first.id);

    // A different Owner reusing the key must NOT receive the first caller's cached success:
    // its own submission is a distinct, performed operation with a new Task.
    let (other_task, _, replay) = store
        .create_task("shared".into(), definition("one"), Some(other()), T0)
        .await
        .unwrap();
    assert!(!replay, "another caller's key reuse is not a replay");
    assert_ne!(other_task.id, first.id);
    assert_eq!(other_task.owner_worker_id, Some(other()));

    // The Admin principal is a distinct caller from every Worker too.
    let (admin_task, _, replay) = store
        .create_task("shared".into(), definition("one"), None, T0)
        .await
        .unwrap();
    assert!(!replay);
    assert_ne!(admin_task.id, first.id);
    assert_eq!(admin_task.owner_worker_id, None);
}

#[tokio::test]
async fn takeover_idempotency_never_leaks_a_cross_caller_success() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    promote(&store, worker()).await;
    let _ = enrolled_other(&store).await;
    promote(&store, other()).await;
    let task = submit(&store, "take-scope", definition("take-scope")).await;

    // Worker A takes ownership under a key; replaying it returns the same result.
    let (taken, _, replay) = store
        .take_ownership("take-key".into(), task.id.clone(), Some(worker()), T0)
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(taken.owner_worker_id, Some(worker()));
    let (replayed, _, replay) = store
        .take_ownership("take-key".into(), task.id.clone(), Some(worker()), T0)
        .await
        .unwrap();
    assert!(replay);
    assert_eq!(replayed.owner_worker_id, Some(worker()));

    // Worker B reusing the same key actually performs its own (unconditional) takeover
    // instead of being handed Worker A's cached response.
    let (b_takeover, events, replay) = store
        .take_ownership("take-key".into(), task.id.clone(), Some(other()), T0 + 1)
        .await
        .unwrap();
    assert!(!replay, "a different caller performs its own takeover");
    assert_eq!(b_takeover.owner_worker_id, Some(other()));
    assert_eq!(events.len(), 1, "its own takeover emits its own event");
}

#[tokio::test]
async fn coordination_finish_closes_held_and_queued_tasks() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let prerequisite = submit(&store, "prereq", child("prereq", &root.id)).await;

    let mut held_definition = child("held", &root.id);
    held_definition.dependencies = vec![prerequisite.id.clone()];
    let held = submit(&store, "held", held_definition).await;
    assert_eq!(held.status, TaskStatus::Held);

    // A queued coordination-only Task is the ordinary case.
    let queued = submit(&store, "queued", child("queued", &root.id)).await;
    assert_eq!(queued.status, TaskStatus::Queued);

    for (key, task) in [("held-finish", held), ("queued-finish", queued)] {
        let (finished, events, replay) = store
            .finish_coordination_task(key.into(), task.id.clone(), finish_request(), None, T0)
            .await
            .unwrap();
        assert!(!replay);
        assert_eq!(finished.status, TaskStatus::Finished);
        assert_eq!(finished.finished_at_ms, Some(T0));
        assert_eq!(events[0].kind, "task.finished");
    }
}

#[tokio::test]
async fn finishing_a_prerequisite_promotes_only_its_ready_dependents() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let first = submit(&store, "a", child("a", &root.id)).await;
    let mut second_definition = child("b", &root.id);
    second_definition.dependencies = vec![first.id.clone()];
    let second = submit(&store, "b", second_definition).await;
    assert_eq!(second.status, TaskStatus::Held);

    store
        .finish_coordination_task("f1".into(), first.id.clone(), finish_request(), None, T0)
        .await
        .unwrap();
    let promoted = store.get_task(second.id.clone()).await.unwrap();
    assert_eq!(promoted.status, TaskStatus::Queued);
    assert!(promoted.blocked_by.is_empty());
}

#[tokio::test]
async fn a_multi_dependency_dependent_waits_for_every_prerequisite() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let first = submit(&store, "a", child("a", &root.id)).await;
    let second = submit(&store, "b", child("b", &root.id)).await;
    let mut dependent_definition = child("c", &root.id);
    dependent_definition.dependencies = vec![first.id.clone(), second.id.clone()];
    let dependent = submit(&store, "c", dependent_definition).await;
    assert_eq!(dependent.status, TaskStatus::Held);

    // The reverse dependency index finds the dependent for either prerequisite, but the
    // readiness gate keeps it held until both are finished.
    store
        .finish_coordination_task("f1".into(), first.id.clone(), finish_request(), None, T0)
        .await
        .unwrap();
    let waiting = store.get_task(dependent.id.clone()).await.unwrap();
    assert_eq!(waiting.status, TaskStatus::Held);
    assert_eq!(waiting.blocked_by.len(), 1);
    assert_eq!(waiting.blocked_by[0].task_id, second.id);

    store
        .finish_coordination_task("f2".into(), second.id, finish_request(), None, T0)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(dependent.id).await.unwrap().status,
        TaskStatus::Queued
    );
}

#[tokio::test]
async fn cancelled_prerequisite_keeps_dependents_held_until_the_owner_edits() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let prerequisite = submit(&store, "a", child("a", &root.id)).await;
    let mut dependent_definition = child("b", &root.id);
    dependent_definition.dependencies = vec![prerequisite.id.clone()];
    let dependent = submit(&store, "b", dependent_definition).await;
    assert_eq!(dependent.status, TaskStatus::Held);

    store
        .cancel_task(
            "c1".into(),
            prerequisite.id.clone(),
            cancel_request(),
            None,
            T0,
        )
        .await
        .unwrap();
    // Cancellation never edits the graph or cascades on its own.
    let still_held = store.get_task(dependent.id.clone()).await.unwrap();
    assert_eq!(still_held.status, TaskStatus::Held);
    assert_eq!(still_held.blocked_by[0].status, TaskStatus::Cancelled);

    // The Owner replaces the cancelled prerequisite with a finished sibling.
    let replacement = submit(&store, "c", child("c", &root.id)).await;
    store
        .finish_coordination_task(
            "f2".into(),
            replacement.id.clone(),
            finish_request(),
            None,
            T0,
        )
        .await
        .unwrap();
    store
        .update_task(
            "u1".into(),
            dependent.id.clone(),
            update_request(vec![replacement.id.clone()]),
            None,
            T0,
        )
        .await
        .unwrap();
    let eligible = store.get_task(dependent.id).await.unwrap();
    assert_eq!(eligible.status, TaskStatus::Queued);
    assert!(eligible.task.dependencies.contains(&replacement.id));
}

#[tokio::test]
async fn an_unclaimed_task_accepts_edits_to_any_mutable_field() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let root = submit(&store, "root", definition("root")).await;
    let request: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
        "title": "renamed",
        "prompt": "a sharper prompt",
        "tags": ["urgent"],
        "execution": { "timeoutSeconds": 120 },
    }))
    .unwrap();
    store
        .update_task("edit".into(), root.id.clone(), request, None, T0)
        .await
        .unwrap();
    let edited = store.get_task(root.id.clone()).await.unwrap();
    assert_eq!(edited.task.title, "renamed");
    assert_eq!(edited.task.prompt, "a sharper prompt");
    assert_eq!(edited.task.tags, vec!["urgent".to_string()]);
    assert_eq!(edited.task.execution.timeout_seconds, Some(120));
    assert_eq!(edited.task.parent_task_id, None, "parent stays unchanged");
}

#[tokio::test]
async fn update_rejects_cycles_self_reference_and_claimed_tasks() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let root = submit(&store, "root", definition("root")).await;
    let first = submit(&store, "a", child("a", &root.id)).await;
    let second = submit(&store, "b", child("b", &root.id)).await;
    let self_reference = store
        .update_task(
            "self".into(),
            first.id.clone(),
            update_request(vec![first.id.clone()]),
            None,
            T0,
        )
        .await;
    assert!(matches!(self_reference, Err(StoreError::InvalidInput(_))));
    store
        .update_task(
            "u1".into(),
            second.id.clone(),
            update_request(vec![first.id.clone()]),
            None,
            T0,
        )
        .await
        .unwrap();
    let cycle = store
        .update_task(
            "u2".into(),
            first.id.clone(),
            update_request(vec![second.id.clone()]),
            None,
            T0,
        )
        .await;
    assert!(matches!(cycle, Err(StoreError::InvalidInput(_))));
    // A claimed Task refuses edits, so the claim's execution context stands.
    let claimed_record = claimed(&store, definition("claimed"), "claimed").await;
    let claimed_edit = store
        .update_task(
            "u3".into(),
            claimed_record.id.clone(),
            update_request(Vec::new()),
            None,
            T0,
        )
        .await;
    assert!(matches!(claimed_edit, Err(StoreError::InvalidTransition)));
}

#[tokio::test]
async fn a_claim_commits_once_and_racing_claims_yield_one_winner() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = submit(&store, "c", definition("one winner")).await;
    let (first, event) = store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    assert_eq!(first.task.status, TaskStatus::Dispatched);
    assert_eq!(first.task.claimed_worker_id, Some(worker()));
    assert_eq!(first.task.slot_id.as_ref().unwrap().as_str(), SLOT);
    assert_eq!(
        first.task.executor_kind,
        Some(myrlet_protocol::ExecutorKind::Claude)
    );
    assert_eq!(first.task.claimed_at_ms, Some(T0));
    assert_eq!(event.unwrap().kind, "task.dispatched");

    // The winning Worker replaying its own claim recovers the same Task: a lost
    // acknowledgement never produces a replacement event or a second claim.
    let (recovered, replayed_event) = store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    assert!(replayed_event.is_none(), "a replay commits nothing new");
    assert_eq!(recovered.task.id, first.task.id);

    // A different Worker still loses the race.
    let issued = store
        .create_enrollment_code(Some(600), Some(other()), T0)
        .await
        .unwrap();
    store
        .redeem_pairing_code(
            "hub_1".into(),
            pair_request_for(issued.enrollment_code, OTHER),
            T0,
        )
        .await
        .unwrap();
    store
        .record_inventory(other(), inventory(&["shell"], 1), T0)
        .await
        .unwrap();
    store.approve_worker(other(), T0).await.unwrap();
    let second = store.claim_task(other(), claim(&record.id), T0).await;
    assert!(matches!(second, Err(StoreError::AlreadyClaimed)));
    let detail = store.get_task(record.id).await.unwrap();
    assert_eq!(detail.status, TaskStatus::Dispatched);
    assert_eq!(
        detail.claimed_worker_id,
        Some(worker()),
        "one Task has exactly one claim"
    );
}

/// Slot busyness is Worker-local state, not a Hub precondition: the Hub checks only that
/// `slotId` is in range, so a Worker may commit an independent Task on the same Slot while
/// the previous Task on that Slot is still `dispatched`. Nothing reserves a Slot before a
/// claim, and removing the occupancy check must not weaken the per-Task single claim.
#[tokio::test]
async fn independent_tasks_may_share_a_slot_without_weakening_the_single_claim() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    // Report two Slots so `slot-2` is a valid range check for the later assertion below.
    store
        .record_inventory(worker(), inventory(&["shell"], 2), T0)
        .await
        .unwrap();

    let first = submit(&store, "first", definition("first on slot-1")).await;
    let second = submit(&store, "second", definition("second on slot-1")).await;

    let (dispatched_first, first_event) = store
        .claim_task(worker(), claim(&first.id), T0)
        .await
        .unwrap();
    assert_eq!(dispatched_first.task.status, TaskStatus::Dispatched);
    assert_eq!(
        dispatched_first.task.slot_id.as_ref().unwrap().as_str(),
        SLOT
    );
    assert!(first_event.is_some());

    // The first Task is still `dispatched` on `slot-1`; the Hub must not treat the Slot as
    // occupied, because which Slots are busy is the Worker's local state.
    let (dispatched_second, second_event) = store
        .claim_task(worker(), claim(&second.id), T0)
        .await
        .expect("Slot occupancy is not a Hub precondition");
    assert_eq!(dispatched_second.task.status, TaskStatus::Dispatched);
    assert_eq!(
        dispatched_second.task.slot_id.as_ref().unwrap().as_str(),
        SLOT
    );
    assert!(second_event.is_some());
    assert_ne!(dispatched_first.task.id, dispatched_second.task.id);

    // Each Task still has exactly one committed claim: a replay on the same Slot returns the
    // committed Task without a new claim, and the same Task cannot be recovered through a
    // different Slot.
    let (replayed, replayed_event) = store
        .claim_task(worker(), claim(&first.id), T0)
        .await
        .unwrap();
    assert_eq!(replayed.task.id, first.id);
    assert!(replayed_event.is_none(), "a replay commits nothing new");
    let other_slot = store
        .claim_task(worker(), claim_slot(&first.id, "slot-2"), T0)
        .await;
    assert!(matches!(other_slot, Err(StoreError::AlreadyClaimed)));
}

/// The one-permit writer is reached on a multi-thread runtime too: overlapping claims and
/// reports serialize instead of interleaving. A spawned "race" with one permit demonstrates
/// serialization, not an ordering guarantee, so this asserts only the promised outcome.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_thread_store_calls_serialize_overlapping_claims_and_progress() {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let _ = enrolled(&store).await;
    let second = enrolled_other(&store).await;
    store
        .record_inventory(second.clone(), inventory(&["shell"], 1), T0)
        .await
        .unwrap();
    store.approve_worker(second.clone(), T0).await.unwrap();
    let record = submit(&store, "serialized", definition("serialized")).await;

    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let mut claims = Vec::new();
    for claimant in [worker(), second.clone()] {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        let request = claim(&record.id);
        claims.push(tokio::spawn(async move {
            barrier.wait().await;
            store.claim_task(claimant, request, T0).await
        }));
    }
    let first = claims.remove(0).await.unwrap();
    let second_claim = claims.remove(0).await.unwrap();
    let winners = [first, second_claim]
        .into_iter()
        .filter(Result::is_ok)
        .count();
    assert_eq!(winners, 1, "exactly one concurrent claim commits");
    let dispatched = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(dispatched.status, TaskStatus::Dispatched);
    let winner = dispatched
        .claimed_worker_id
        .clone()
        .expect("one Worker owns the committed claim");
    assert!(
        winner == worker() || winner == second,
        "the winner is one of the two racing Workers"
    );

    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let mut reports = Vec::new();
    for (observed_at_ms, title) in [(10, "older"), (20, "newer")] {
        let store = Arc::clone(&store);
        let barrier = Arc::clone(&barrier);
        let task_id = record.id.clone();
        let winner = winner.clone();
        reports.push(tokio::spawn(async move {
            barrier.wait().await;
            store
                .record_progress(winner, task_id, progress(observed_at_ms, title), T0)
                .await
        }));
    }
    let first = reports.remove(0).await.unwrap();
    let second_report = reports.remove(0).await.unwrap();
    assert!(
        first.is_ok() || second_report.is_ok(),
        "at least one overlapping report commits"
    );
    for result in [first, second_report] {
        if let Err(error) = result {
            assert!(
                matches!(error, StoreError::StaleWrite),
                "an older overlapping report is fenced by the stored watermark: {error:?}"
            );
        }
    }
    let detail = store.get_task(record.id).await.unwrap();
    let progress = detail.progress.expect("the Progress report was stored");
    assert_eq!(progress.len(), 1);
    assert_eq!(
        progress[0].title, "newer",
        "the later observation wins regardless of execution order"
    );
}

#[tokio::test]
async fn claim_requires_slot_range_and_a_configured_executor_kind() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;

    // Only `slot-1` exists on a one-Slot Worker; out-of-range or malformed IDs conflict.
    let record = submit(&store, "slot", definition("slot conflicts")).await;
    for bad in ["slot-2", "slot-a", "slot-0"] {
        let refused = store
            .claim_task(worker(), claim_slot(&record.id, bad), T0)
            .await;
        assert!(
            matches!(refused, Err(StoreError::InvalidTransition)),
            "{bad} must not be claimable"
        );
    }

    // An Executor kind the Worker does not report is likewise a conflict.
    let absent = ClaimTaskRequest {
        task_id: record.id.clone(),
        slot_id: SLOT.into(),
        executor_kind: Some(myrlet_protocol::ExecutorKind::Codex),
    };
    let refused = store.claim_task(worker(), absent, T0).await;
    assert!(matches!(refused, Err(StoreError::InvalidTransition)));
    assert_eq!(
        store.get_task(record.id).await.unwrap().status,
        TaskStatus::Queued,
        "an ineligible claim leaves the Task queued"
    );
}

#[tokio::test]
async fn an_unlisted_required_capability_is_rejected_on_submission() {
    let store = HubStore::open_in_memory().unwrap();
    let demanding: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "needs gpu",
        "prompt": "p",
        "routing": { "requiredCapabilities": ["gpu"] },
    }))
    .unwrap();
    let refused = store.create_task("gpu".into(), demanding, None, T0).await;
    assert!(matches!(refused, Err(StoreError::InvalidInput(_))));
}

#[tokio::test]
async fn an_unmet_listed_capability_keeps_the_task_queued() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let demanding: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "needs both",
        "prompt": "p",
        "routing": { "requiredCapabilities": ["shell", "gpu"] },
    }))
    .unwrap();
    let request: myrlet_protocol::CreateCapabilityRequest = serde_json::from_value(
        serde_json::json!({ "name": "gpu", "description": "test capability" }),
    )
    .unwrap();
    store.add_capability(request, T0).await.unwrap();
    let record = submit(&store, "cap", demanding).await;
    let unmet = store.claim_task(worker(), claim(&record.id), T0).await;
    assert!(matches!(unmet, Err(StoreError::InvalidTransition)));
    assert_eq!(
        store.get_task(record.id).await.unwrap().status,
        TaskStatus::Queued
    );
}

#[tokio::test]
async fn held_tasks_and_cancelled_tasks_cannot_be_claimed() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let root = submit(&store, "root", definition("root")).await;
    let prerequisite = submit(&store, "a", child("a", &root.id)).await;
    let mut blocked_definition = child("b", &root.id);
    blocked_definition.dependencies = vec![prerequisite.id.clone()];
    let blocked = submit(&store, "b", blocked_definition).await;
    let held = store.claim_task(worker(), claim(&blocked.id), T0).await;
    assert!(matches!(held, Err(StoreError::InvalidTransition)));

    store
        .cancel_task(
            "c".into(),
            prerequisite.id.clone(),
            cancel_request(),
            None,
            T0,
        )
        .await
        .unwrap();
    let cancelled = store
        .claim_task(worker(), claim(&prerequisite.id), T0)
        .await;
    assert!(matches!(cancelled, Err(StoreError::InvalidTransition)));
}

#[tokio::test]
async fn five_level_tree_depth_and_cancel_without_cascade() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("level1")).await;
    let mut deepest = root.clone();
    for level in 2..=5u8 {
        let title = format!("level{level}");
        deepest = submit(&store, &title, child(&title, &deepest.id)).await;
        assert_eq!(deepest.depth, level);
        assert_eq!(deepest.root_task_id, root.id);
        assert_eq!(deepest.status, TaskStatus::Queued);
    }
    let too_deep = store
        .create_task("l6".into(), child("l6", &deepest.id), None, T0)
        .await;
    assert!(matches!(too_deep, Err(StoreError::InvalidInput(_))));
    let tree = store
        .get_task_tree(root.id.clone(), TaskTreeDirection::Descendants, 5, 50)
        .await
        .unwrap();
    assert_eq!((tree.tasks.len(), tree.truncated), (5, false));
    let ancestors = store
        .get_task_tree(deepest.id.clone(), TaskTreeDirection::Ancestors, 5, 50)
        .await
        .unwrap();
    assert_eq!(ancestors.tasks.len(), 5);
    let cancelled = store
        .cancel_task("c".into(), root.id.clone(), cancel_request(), None, T0)
        .await
        .unwrap();
    assert_eq!(cancelled.0.status, TaskStatus::Cancelled);
    let subtree = store
        .get_task_tree(root.id, TaskTreeDirection::Descendants, 5, 50)
        .await
        .unwrap();
    assert!(subtree
        .tasks
        .iter()
        .skip(1)
        .all(|task| task.status == TaskStatus::Queued));
}

fn bundle_request() -> TaskBundleImportRequest {
    serde_json::from_value(serde_json::json!({
        "tasks": [
            { "clientRef": "root", "title": "root", "prompt": "p" },
            { "clientRef": "a", "title": "a", "prompt": "p", "parentTaskId": "root" },
            { "clientRef": "b", "title": "b", "prompt": "p", "parentTaskId": "root",
              "dependencies": ["a"] }
        ]
    }))
    .unwrap()
}

#[tokio::test]
async fn a_retrying_task_must_reference_an_existing_source() {
    let store = HubStore::open_in_memory().unwrap();
    let mut dangling = definition("dangling source");
    dangling.source_task_id = Some(TaskId::new("task_missing"));
    let refused = store
        .create_task("dangling".into(), dangling, None, T0)
        .await;
    assert!(matches!(refused, Err(StoreError::InvalidInput(_))));
    assert!(
        store.get_task(TaskId::new("task_missing")).await.is_err(),
        "the refused submission persisted nothing"
    );

    let bad_bundle: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [{ "title": "retry", "prompt": "p", "sourceTaskId": "task_missing" }]
    }))
    .unwrap();
    let refused_bundle = store
        .import_bundle("dangling-bundle".into(), bad_bundle, None, T0)
        .await;
    assert!(matches!(refused_bundle, Err(StoreError::InvalidInput(_))));

    // A stored source makes the retry a new Task that never touches the source.
    let source = submit(&store, "source", definition("source")).await;
    let mut retry = definition("retry");
    retry.source_task_id = Some(source.id.clone());
    let created = submit(&store, "retry", retry).await;
    assert_ne!(created.id, source.id);
    assert_eq!(created.task.source_task_id, Some(source.id.clone()));
    assert_eq!(created.status, TaskStatus::Queued);
    assert_eq!(
        store.get_task(source.id).await.unwrap().status,
        TaskStatus::Queued,
        "a business retry never cancels or replaces its source"
    );
}

#[tokio::test]
async fn bundle_import_is_atomic_and_authorizes_within_one_transaction() {
    let store = HubStore::open_in_memory().unwrap();
    let (response, events, replay) = store
        .import_bundle("bundle".into(), bundle_request(), None, T0)
        .await
        .unwrap();
    assert!(events.len() >= 3 && !replay);
    let root = response.client_ref_to_task_id["root"].clone();
    let first = response.client_ref_to_task_id["a"].clone();
    let second = response.client_ref_to_task_id["b"].clone();
    assert_eq!(
        response.eligible_task_ids,
        vec![root.clone(), first.clone()],
        "b waits on a"
    );
    let blocked = store.get_task(second.clone()).await.unwrap();
    assert_eq!((blocked.depth, blocked.status), (2, TaskStatus::Held));
    assert_eq!(blocked.task.dependencies, vec![first]);
    let (replayed, events, replay) = store
        .import_bundle("bundle".into(), bundle_request(), None, T0)
        .await
        .unwrap();
    assert!(replay && events.is_empty());
    assert_eq!(replayed.client_ref_to_task_id["b"], blocked.id);
    let bad: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [{ "title": "orphan", "prompt": "p", "parentTaskId": "task_missing" }]
    }))
    .unwrap();
    let failed = store
        .import_bundle("bundle-bad".into(), bad, None, T0)
        .await;
    assert!(matches!(failed, Err(StoreError::NotFound)));
    let snapshot = store.list_snapshot(HashSet::new(), 100, T0).await.unwrap();
    assert_eq!((snapshot.total_tasks, snapshot.tasks.len() as u64), (3, 3));
}

#[tokio::test]
async fn pairing_rotation_and_revocation_fence_credentials() {
    let store = HubStore::open_in_memory().unwrap();
    let issued = store
        .create_enrollment_code(Some(60), None, T0)
        .await
        .unwrap();
    assert_eq!(issued.expires_at_ms, T0 + 60_000);
    let request = pair_request_for(issued.enrollment_code, WORKER);
    let (paired, event) = store
        .redeem_pairing_code("hub_1".into(), request.clone(), T0)
        .await
        .unwrap();
    assert_eq!(event.kind, "worker.paired");
    assert_eq!(
        event.payload["approval"], "pending",
        "the shared approval token is used for the pairing event"
    );
    assert_eq!(
        (paired.worker_id.clone(), paired.credential.len()),
        (worker(), 64)
    );
    let authenticated = store
        .authenticate_worker(paired.credential.clone())
        .await
        .unwrap();
    assert_eq!(authenticated.worker_id, worker());
    assert_eq!(authenticated.permission_tier, PermissionTier::Worker);
    let reuse = store.redeem_pairing_code("hub_1".into(), request, T0).await;
    assert!(matches!(reuse, Err(StoreError::Unauthorized)));
    let rotated = store
        .rotate_worker_credential("hub_1".into(), worker(), T0)
        .await
        .unwrap()
        .0;
    let old = store.authenticate_worker(paired.credential).await;
    assert!(matches!(old, Err(StoreError::Unauthorized)));
    assert_eq!(
        store
            .authenticate_worker(rotated.credential.clone())
            .await
            .unwrap()
            .worker_id,
        worker()
    );
    assert_eq!(
        store.revoke_worker(worker(), T0).await.unwrap().kind,
        "worker.revoked"
    );
    let revoked = store.authenticate_worker(rotated.credential).await;
    assert!(matches!(revoked, Err(StoreError::Unauthorized)));
    let workers = store.list_workers(HashSet::new()).await.unwrap();
    assert!(workers[0].revoked && !workers[0].online);
}

#[tokio::test]
async fn submission_is_idempotent_and_conflicting_reuse_is_refused() {
    let store = HubStore::open_in_memory().unwrap();
    let first = store
        .create_task("same-key".into(), definition("one"), None, T0)
        .await
        .unwrap()
        .0;
    let (replayed, event, replay) = store
        .create_task("same-key".into(), definition("one"), None, T0)
        .await
        .unwrap();
    assert!(replay && event.is_empty());
    assert_eq!(replayed.id, first.id);
    let conflict = store
        .create_task("same-key".into(), definition("two"), None, T0)
        .await;
    assert!(matches!(conflict, Err(StoreError::IdempotencyConflict)));
}

#[tokio::test]
async fn progress_is_monotonic_and_only_the_claiming_worker_writes() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("p"), "p").await;
    let first = store
        .record_progress(worker(), record.id.clone(), progress(100, "one"), T0)
        .await
        .unwrap()
        .0;
    assert_eq!((first.first_accepted_at_ms, first.duplicate), (T0, false));
    let later = progress(200, "two");
    let second = store
        .record_progress(worker(), record.id.clone(), later.clone(), T0 + 10)
        .await
        .unwrap()
        .0;
    assert_eq!(
        (second.accepted_at_ms, second.first_accepted_at_ms),
        (T0 + 10, T0)
    );
    let backwards = store
        .record_progress(worker(), record.id.clone(), progress(150, "old"), T0 + 20)
        .await;
    assert!(matches!(backwards, Err(StoreError::StaleWrite)));
    let duplicate = store
        .record_progress(worker(), record.id.clone(), later, T0 + 30)
        .await
        .unwrap();
    assert!(duplicate.0.duplicate && duplicate.1.is_none());
    let foreign = store
        .record_progress(
            WorkerId::new("wkr_ZZZZZZZZZZZZ"),
            record.id.clone(),
            progress(400, "x"),
            T0,
        )
        .await;
    assert!(matches!(foreign, Err(StoreError::Unauthorized)));
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        detail.status,
        TaskStatus::Dispatched,
        "Progress is never a verdict"
    );
    let steps = detail.progress.expect("an accepted report is stored");
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].title, "two");
}

#[tokio::test]
async fn a_newer_stamp_advances_the_watermark_even_with_unchanged_content() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("watermark"), "watermark").await;

    // A@10 is stored, then the identical A@30 is acknowledged. The Hub persists every
    // newer stamp, so the stored observation watermark moves to 30 — the Worker, not the
    // Hub, filters unchanged content.
    let first = store
        .record_progress(worker(), record.id.clone(), progress(10, "same"), T0)
        .await
        .unwrap();
    assert!(!first.0.duplicate);
    let same_content = store
        .record_progress(worker(), record.id.clone(), progress(30, "same"), T0 + 1)
        .await
        .unwrap();
    assert!(
        !same_content.0.duplicate,
        "a newer stamp is accepted even when the content did not change"
    );
    assert_eq!(same_content.0.accepted_at_ms, T0 + 1);
    assert_eq!(
        same_content.0.first_accepted_at_ms, T0,
        "the first receipt stamp is immutable"
    );
    assert!(
        same_content.1.is_some(),
        "an accepted write emits the event"
    );

    // A delayed B@20 is now older than the watermark of 30 and must be rejected, not
    // accepted for being newer than the last *content* change.
    let delayed = store
        .record_progress(worker(), record.id.clone(), progress(20, "delayed"), T0 + 2)
        .await;
    assert!(matches!(delayed, Err(StoreError::StaleWrite)));

    // Replaying the newer stamp stays an idempotent duplicate with no event.
    let replay = store
        .record_progress(worker(), record.id.clone(), progress(30, "same"), T0 + 3)
        .await
        .unwrap();
    assert!(replay.0.duplicate && replay.1.is_none());
    assert_eq!(replay.0.accepted_at_ms, T0 + 1);
}

#[tokio::test]
async fn finish_without_progress_and_cancel_is_never_overwritten() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("n"), "n").await;
    let receipt = store
        .record_finish(worker(), record.id.clone(), finish(), T0)
        .await
        .unwrap()
        .0;
    assert!(receipt.changed);
    assert_eq!(receipt.task_status, TaskStatus::Finished);
    let replay = store
        .record_finish(worker(), record.id.clone(), finish(), T0)
        .await
        .unwrap()
        .0;
    assert!(!replay.changed);

    let cancelled = claimed(&store, definition("c"), "c").await;
    let outcome = store
        .cancel_task(
            "cc".into(),
            cancelled.id.clone(),
            cancel_request(),
            None,
            T0,
        )
        .await
        .unwrap();
    assert_eq!(outcome.0.status, TaskStatus::Cancelled);
    assert_eq!(outcome.1, Some(worker()));
    let late = store
        .record_finish(worker(), cancelled.id.clone(), finish(), T0)
        .await
        .unwrap()
        .0;
    assert!(!late.changed);
    assert_eq!(late.task_status, TaskStatus::Cancelled);
    assert_eq!(
        store.get_task(cancelled.id).await.unwrap().status,
        TaskStatus::Cancelled
    );
}

#[tokio::test]
async fn progress_distinguishes_unreported_empty_and_skipped_plans() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("plans"), "plans").await;

    // Before any accepted report, both projections are `null`.
    let unreported = store.get_task(record.id.clone()).await.unwrap();
    assert!(unreported.progress.is_none());
    let listed = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == record.id)
        .unwrap();
    assert!(listed.progress_summary.is_none());

    // An accepted all-pending plan has zero resolved steps and a zero percentage.
    let plan: ProgressReportRequest = serde_json::from_value(serde_json::json!({
        "observedAtMs": 100,
        "progress": [
            { "index": 1, "title": "Plan", "status": "pending" },
            { "index": 2, "title": "Review", "status": "skipped" },
            { "index": 3, "title": "Ship", "status": "done", "startedAtMs": 10, "endedAtMs": 20 }
        ],
        "estimatedRemainingMs": 0
    }))
    .unwrap();
    store
        .record_progress(worker(), record.id.clone(), plan, T0)
        .await
        .unwrap();
    let detail = store.get_task(record.id.clone()).await.unwrap();
    let steps = detail.progress.expect("accepted report");
    assert_eq!(
        steps.iter().map(|step| step.index).collect::<Vec<_>>(),
        vec![1, 2, 3],
        "detail keeps every distinct status in index order"
    );
    let summary = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == record.id)
        .unwrap()
        .progress_summary
        .expect("derived summary");
    assert_eq!(
        (summary.resolved_steps, summary.total_steps),
        (2, 3),
        "done and skipped both resolve"
    );
    assert_eq!(summary.percentage, Some(66));
    assert_eq!(
        summary.estimated_remaining_ms,
        Some(0),
        "zero is a reported estimate, not unknown"
    );

    // A later explicit empty plan replaces the steps and nulls the percentage.
    let empty: ProgressReportRequest =
        serde_json::from_value(serde_json::json!({ "observedAtMs": 200, "progress": [] })).unwrap();
    store
        .record_progress(worker(), record.id.clone(), empty, T0 + 1)
        .await
        .unwrap();
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(detail.progress.as_deref(), Some(&[][..]));
    let summary = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == record.id)
        .unwrap()
        .progress_summary
        .expect("an empty plan still has a summary");
    assert_eq!((summary.resolved_steps, summary.total_steps), (0, 0));
    assert_eq!(summary.percentage, None);
    assert_eq!(summary.estimated_remaining_ms, None);
}

#[tokio::test]
async fn progress_estimate_updates_alone_and_leaves_steps_untouched() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("estimate"), "estimate").await;
    let first: ProgressReportRequest = serde_json::from_value(serde_json::json!({
        "observedAtMs": 100,
        "progress": [{ "index": 1, "title": "Work", "status": "running" }],
        "estimatedRemainingMs": 5000
    }))
    .unwrap();
    store
        .record_progress(worker(), record.id.clone(), first, T0)
        .await
        .unwrap();
    let estimate_only: ProgressReportRequest = serde_json::from_value(serde_json::json!({
        "observedAtMs": 200,
        "progress": [{ "index": 1, "title": "Work", "status": "running" }]
    }))
    .unwrap();
    let receipt = store
        .record_progress(worker(), record.id.clone(), estimate_only, T0 + 1)
        .await
        .unwrap()
        .0;
    assert!(!receipt.duplicate, "a changed estimate is forwarded");
    let detail = store.get_task(record.id).await.unwrap();
    assert_eq!(detail.progress.as_ref().map(Vec::len), Some(1));
    let summary = store.list_tasks(list_limit(10)).await.unwrap().tasks;
    let summary = summary
        .iter()
        .find(|task| task.id == detail.id)
        .unwrap()
        .progress_summary
        .as_ref()
        .unwrap();
    assert_eq!(
        summary.estimated_remaining_ms, None,
        "a change from a value to unknown is a real change"
    );
}

#[tokio::test]
async fn progress_estimate_round_trips_the_full_u64_range() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("huge"), "huge").await;
    // The protocol carries the estimate as `u64`; storing it as a signed SQLite integer
    // would reject or wrap `u64::MAX`, so the canonical document is persisted instead.
    let extreme: ProgressReportRequest = serde_json::from_value(serde_json::json!({
        "observedAtMs": 100,
        "progress": [{ "index": 1, "title": "Waiting", "status": "blocked" }],
        "estimatedRemainingMs": u64::MAX
    }))
    .unwrap();
    store
        .record_progress(worker(), record.id.clone(), extreme, T0)
        .await
        .expect("u64::MAX is a valid estimate");
    let summary = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == record.id)
        .unwrap()
        .progress_summary
        .expect("derived summary");
    assert_eq!(
        summary.estimated_remaining_ms,
        Some(u64::MAX),
        "the estimate round-trips without narrowing"
    );
    assert_eq!(summary.total_steps, 1);
}

#[tokio::test]
async fn finish_releases_ready_siblings_in_the_same_commit() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let first = submit(&store, "a", child("a", &root.id)).await;
    let mut second_definition = child("b", &root.id);
    second_definition.dependencies = vec![first.id.clone()];
    let second = submit(&store, "b", second_definition).await;
    let _ = enrolled(&store).await;
    store
        .claim_task(worker(), claim(&first.id), T0)
        .await
        .unwrap();
    store
        .record_finish(worker(), first.id.clone(), finish(), T0)
        .await
        .unwrap();
    assert_eq!(
        store.get_task(second.id).await.unwrap().status,
        TaskStatus::Queued
    );
}

#[tokio::test]
async fn result_reconciles_latest_content_and_clears_on_explicit_absence() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("r"), "r").await;
    let (receipt, event) = store
        .record_result(
            worker(),
            record.id.clone(),
            result(1, Some("# Findings")),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!receipt.duplicate && !receipt.cleared);
    assert_eq!(event.unwrap().kind, "task.result");

    let replay = store
        .record_result(
            worker(),
            record.id.clone(),
            result(2, Some("# Findings")),
            T0 + 2,
        )
        .await
        .unwrap()
        .0;
    assert!(replay.duplicate, "equal content is a no-op");

    // Different content replaces the value; there is no write-once rule.
    let changed = store
        .record_result(
            worker(),
            record.id.clone(),
            result(3, Some("# Other")),
            T0 + 3,
        )
        .await
        .unwrap()
        .0;
    assert!(!changed.duplicate && !changed.cleared);
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(detail.result_markdown.as_deref(), Some("# Other"));
    assert_eq!(detail.result_recorded_at_ms, Some(T0 + 3));
    assert_eq!(detail.result_sha256.as_deref().map(str::len), Some(64));
    assert_eq!(
        detail.status,
        TaskStatus::Dispatched,
        "result is not a verdict"
    );

    // Finish does not erase it, and sync keeps working afterwards.
    store
        .record_finish(worker(), record.id.clone(), finish(), T0 + 4)
        .await
        .unwrap();
    let after_finish = store
        .record_result(
            worker(),
            record.id.clone(),
            result(5, Some("# After finish")),
            T0 + 5,
        )
        .await
        .unwrap()
        .0;
    assert!(!after_finish.cleared);

    // A confirmed absence clears the Hub copy, and repeating it is harmless.
    let cleared = store
        .record_result(worker(), record.id.clone(), result(6, None), T0 + 6)
        .await
        .unwrap()
        .0;
    assert!(cleared.cleared && !cleared.duplicate);
    assert!(store
        .get_task(record.id.clone())
        .await
        .unwrap()
        .result_markdown
        .is_none());
    let repeat = store
        .record_result(worker(), record.id.clone(), result(7, None), T0 + 7)
        .await
        .unwrap()
        .0;
    assert!(repeat.duplicate && !repeat.cleared);
}

#[tokio::test]
async fn a_delayed_older_result_never_undoes_a_newer_value() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("late"), "late").await;
    store
        .record_result(
            worker(),
            record.id.clone(),
            result(100, Some("# v1")),
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .record_result(
            worker(),
            record.id.clone(),
            result(200, Some("# v2")),
            T0 + 2,
        )
        .await
        .unwrap();
    let delayed = store
        .record_result(
            worker(),
            record.id.clone(),
            result(150, Some("# v1 delayed")),
            T0 + 3,
        )
        .await;
    assert!(matches!(delayed, Err(StoreError::StaleWrite)));
    assert_eq!(
        store
            .get_task(record.id)
            .await
            .unwrap()
            .result_markdown
            .as_deref(),
        Some("# v2")
    );
}

#[tokio::test]
async fn event_backfill_and_cursor_expiry() {
    let store = HubStore::open_in_memory().unwrap();
    for index in 0..4 {
        submit(&store, &format!("e{index}"), definition("e")).await;
    }
    let latest = store.latest_seq().await.unwrap();
    // Each ready Task emits `task.created` plus `task.queued`.
    assert_eq!(latest, 8);
    let backfill = store.list_events_after(0, 100, 10_000).await.unwrap();
    assert!(backfill.len() >= 4);
    assert!(store
        .list_events_after(latest, 100, 10_000)
        .await
        .unwrap()
        .is_empty());
    assert!(matches!(
        store.list_events_after(0, 100, 3).await,
        Err(StoreError::CursorExpired)
    ));
}

#[tokio::test]
async fn reads_expose_blockers_and_claimability() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let first = submit(&store, "a", child("a", &root.id)).await;
    let mut blocked_definition = child("b", &root.id);
    blocked_definition.dependencies = vec![first.id.clone()];
    let blocked = submit(&store, "b", blocked_definition).await;

    let ready = store.task_eligibility(first.id.clone()).await.unwrap();
    assert!(ready.claimable);
    let waiting = store.task_eligibility(blocked.id.clone()).await.unwrap();
    assert!(!waiting.claimable);
    assert_eq!(waiting.blocked_by[0].task_id, first.id);

    let page = store.list_tasks(list_limit(100)).await.unwrap();
    assert_eq!(page.tasks.len(), 3);
    assert!(page.tasks.iter().any(|task| !task.blocked_by.is_empty()));
}

#[tokio::test]
async fn progress_and_result_are_independent_latest_values() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("both"), "both").await;

    store
        .record_progress(worker(), record.id.clone(), progress(100, "working"), T0)
        .await
        .unwrap();
    store
        .record_result(
            worker(),
            record.id.clone(),
            result(1, Some("# Draft")),
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .record_progress(worker(), record.id.clone(), progress(200, "later"), T0 + 2)
        .await
        .unwrap();
    let summary = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == record.id)
        .unwrap();
    let progress_summary = summary.progress_summary.expect("a summary is derived");
    assert_eq!(
        (
            progress_summary.resolved_steps,
            progress_summary.total_steps
        ),
        (0, 1)
    );
    assert_eq!(progress_summary.percentage, Some(0));
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(detail.result_markdown.as_deref(), Some("# Draft"));
    assert_eq!(detail.status, TaskStatus::Dispatched);

    store
        .record_result(
            worker(),
            record.id.clone(),
            result(2, Some("# Revised")),
            T0 + 3,
        )
        .await
        .unwrap();
    let detail = store.get_task(record.id).await.unwrap();
    assert_eq!(
        detail.result_markdown.as_deref(),
        Some("# Revised"),
        "a new Result leaves Progress untouched"
    );
}

#[tokio::test]
async fn a_worker_reads_only_a_result_for_a_task_it_claimed() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("known"), "known").await;
    let view = store
        .worker_result(worker(), record.id.clone())
        .await
        .unwrap();
    assert_eq!(view.task_id, record.id);
    assert!(view.text.is_none());
    let unknown = store
        .worker_result(worker(), TaskId::new("task_missing"))
        .await;
    assert!(matches!(unknown, Err(StoreError::NotFound)));
    let foreign = store
        .worker_result(WorkerId::new("wkr_ZZZZZZZZZZZZ"), record.id)
        .await;
    assert!(matches!(foreign, Err(StoreError::Unauthorized)));
}

// ---------------------------------------------------------------------------
// Ownership
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_worker_submission_is_owned_and_an_admin_submission_is_not() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    store
        .update_worker_attributes(
            worker(),
            myrlet_protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    let owned = submit_as(&store, "owned", definition("owned"), Some(worker())).await;
    assert_eq!(owned.owner_worker_id, Some(worker()));
    let admin_task = submit(&store, "admin", definition("admin")).await;
    assert!(admin_task.owner_worker_id.is_none());
}

#[tokio::test]
async fn ownership_authority_inherits_down_the_tree() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    store
        .update_worker_attributes(
            worker(),
            myrlet_protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    let root = submit_as(&store, "root", definition("root"), Some(worker())).await;
    // A child created by the owner under its own root inherits authority.
    let child_record = submit_as(&store, "child", child("child", &root.id), Some(worker())).await;

    // The owner may edit and cancel the child it owns through its ancestor.
    store
        .update_task(
            "edit".into(),
            child_record.id.clone(),
            update_request(Vec::new()),
            Some(worker()),
            T0,
        )
        .await
        .unwrap();
    store
        .cancel_task(
            "cancel".into(),
            child_record.id.clone(),
            cancel_request(),
            Some(worker()),
            T0,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_worker_without_authority_is_denied_with_not_task_owner() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    store
        .update_worker_attributes(
            worker(),
            myrlet_protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    // An Admin-submitted Task has no owner, so an owner-tier Worker cannot edit it.
    let task = submit(&store, "unowned", definition("unowned")).await;
    for outcome in [
        store
            .update_task(
                "u".into(),
                task.id.clone(),
                update_request(Vec::new()),
                Some(worker()),
                T0,
            )
            .await
            .map(|_| ()),
        store
            .cancel_task(
                "c".into(),
                task.id.clone(),
                cancel_request(),
                Some(worker()),
                T0,
            )
            .await
            .map(|_| ()),
        store
            .finish_coordination_task(
                "f".into(),
                task.id.clone(),
                finish_request(),
                Some(worker()),
                T0,
            )
            .await
            .map(|_| ()),
        store
            .create_task("child".into(), child("child", &task.id), Some(worker()), T0)
            .await
            .map(|_| ()),
    ] {
        assert!(matches!(outcome, Err(StoreError::NotTaskOwner)));
    }
    // The Admin may still act on the unowned Task.
    store
        .cancel_task("admin".into(), task.id, cancel_request(), None, T0)
        .await
        .unwrap();
}

#[tokio::test]
async fn takeover_is_unconditional_and_emits_owner_changed() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    promote(&store, worker()).await;
    let _ = enrolled_other(&store).await;
    promote(&store, other()).await;
    let task = submit(&store, "take", definition("take")).await;
    let (record, event, _) = store
        .take_ownership("takeover".into(), task.id.clone(), Some(other()), T0)
        .await
        .unwrap();
    assert_eq!(record.owner_worker_id, Some(other()));
    let event = event.into_iter().next().expect("one owner_changed event");
    assert_eq!(event.kind, "task.owner_changed");
    let payload: TaskOwnerChangedPayload = serde_json::from_value(event.payload).unwrap();
    assert_eq!(payload.task_id, task.id);
    assert_eq!(payload.previous_owner_worker_id, None);
    assert_eq!(payload.owner_worker_id, Some(other()));
    assert!(!payload.by_admin);

    // A second takeover records the previous owner.
    let (_record, event, _) = store
        .take_ownership("takeover-2".into(), task.id.clone(), Some(worker()), T0 + 1)
        .await
        .unwrap();
    let payload: TaskOwnerChangedPayload =
        serde_json::from_value(event.into_iter().next().unwrap().payload).unwrap();
    assert_eq!(payload.previous_owner_worker_id, Some(other()));
    assert_eq!(payload.owner_worker_id, Some(worker()));
}

// ---------------------------------------------------------------------------
// Activity
// ---------------------------------------------------------------------------

fn activity(items: Vec<ActivityItem>) -> ActivityUploadRequest {
    ActivityUploadRequest {
        run: None,
        items,
        harness_summary: None,
    }
}

fn prompt(seq: u64, text: &str) -> ActivityItem {
    ActivityItem {
        seq,
        kind: ActivityKind::Prompt,
        text: Some(text.into()),
        name: None,
        input: None,
        output: None,
        is_error: None,
        status: None,
    }
}

fn tool_call(seq: u64, status: ActivityStatus) -> ActivityItem {
    ActivityItem {
        seq,
        kind: ActivityKind::ToolCall,
        text: None,
        name: Some("Read".into()),
        input: Some(r#"{"path":"src/lib.rs"}"#.into()),
        output: None,
        is_error: None,
        status: Some(status),
    }
}

#[tokio::test]
async fn activity_upserts_by_seq_and_merges_the_run_record() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("a"), "a").await;

    let first = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![
                prompt(0, "do it"),
                tool_call(1, ActivityStatus::Running),
            ]),
            T0,
        )
        .await
        .unwrap();
    assert!(first.0.changed);
    assert_eq!(first.1.as_ref().unwrap().kind, "task.activity");

    // Replace the running tool call with its completed form, and add a run record.
    let mut completed = tool_call(1, ActivityStatus::Completed);
    completed.output = Some("hello".into());
    let run = RunRecord {
        executor_kind: myrlet_protocol::ExecutorKind::Claude,
        model: Some("claude-test".into()),
        session_id: None,
        started_at_ms: Some(T0),
        ended_at_ms: None,
        usage: Some(Usage {
            input_tokens: Some(12),
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
        }),
    };
    let second = store
        .record_activity(
            worker(),
            record.id.clone(),
            ActivityUploadRequest {
                run: Some(run.clone()),
                items: vec![completed],
                harness_summary: Some("done".into()),
            },
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(second.0.changed);

    // A later run record without a usage value keeps the stored usage.
    let partial = RunRecord {
        usage: None,
        ended_at_ms: Some(T0 + 5),
        ..run
    };
    store
        .record_activity(
            worker(),
            record.id.clone(),
            ActivityUploadRequest {
                run: Some(partial),
                items: Vec::new(),
                harness_summary: None,
            },
            T0 + 2,
        )
        .await
        .unwrap();

    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(detail.activity_count, 2);
    assert_eq!(detail.harness_summary.as_deref(), Some("done"));
    let run = detail.run.expect("run record");
    assert_eq!(run.model.as_deref(), Some("claude-test"));
    assert_eq!(run.ended_at_ms, Some(T0 + 5));
    assert_eq!(run.usage.unwrap().input_tokens, Some(12));

    let page = store.task_activity(record.id, None, 100).await.unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].kind, ActivityKind::Prompt);
    assert_eq!(page.items[1].status, Some(ActivityStatus::Completed));
    assert_eq!(page.items[1].output.as_deref(), Some("hello"));
}

#[tokio::test]
async fn activity_pages_are_ordered_and_truncated() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("page"), "page").await;
    let items = (0..5).map(|seq| prompt(seq, "x")).collect();
    store
        .record_activity(worker(), record.id.clone(), activity(items), T0)
        .await
        .unwrap();
    let page = store
        .task_activity(record.id.clone(), None, 2)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert!(page.truncated);
    assert_eq!(page.next_seq, Some(1));
    let next = store
        .task_activity(record.id, page.next_seq, 2)
        .await
        .unwrap();
    assert_eq!(next.items[0].seq, 2);
}

#[tokio::test]
async fn activity_rejects_out_of_range_sequence_and_usage_without_partial_writes() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("bounded"), "bounded").await;

    // A valid item precedes an unrepresentable `seq`: the whole transaction rolls back, so no
    // row and no `task.activity` event survive.
    let out_of_range_seq = store
        .record_activity(
            worker(),
            record.id.clone(),
            activity(vec![prompt(0, "stored"), prompt(u64::MAX, "wraps")]),
            T0,
        )
        .await;
    assert!(matches!(out_of_range_seq, Err(StoreError::InvalidInput(_))));
    let page = store
        .task_activity(record.id.clone(), None, 100)
        .await
        .unwrap();
    assert!(page.items.is_empty(), "the earlier item rolled back");
    assert_eq!(
        store
            .get_task(record.id.clone())
            .await
            .unwrap()
            .activity_count,
        0
    );
    let events = store.list_events_after(0, 100, 10_000).await.unwrap();
    assert!(
        events.iter().all(|event| event.kind != "task.activity"),
        "a rejected upload emits no event"
    );

    // The same holds when the item is valid but a usage counter in the run record is not.
    let run = RunRecord {
        executor_kind: myrlet_protocol::ExecutorKind::Claude,
        model: None,
        session_id: None,
        started_at_ms: None,
        ended_at_ms: None,
        usage: Some(Usage {
            input_tokens: Some(u64::MAX),
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
        }),
    };
    let out_of_range_usage = store
        .record_activity(
            worker(),
            record.id.clone(),
            ActivityUploadRequest {
                run: Some(run),
                items: vec![prompt(1, "stored")],
                harness_summary: None,
            },
            T0 + 1,
        )
        .await;
    assert!(matches!(
        out_of_range_usage,
        Err(StoreError::InvalidInput(_))
    ));
    let page = store
        .task_activity(record.id.clone(), None, 100)
        .await
        .unwrap();
    assert!(
        page.items.is_empty(),
        "the earlier item rolled back with the usage"
    );
    assert_eq!(store.get_task(record.id).await.unwrap().activity_count, 0);
    let events = store.list_events_after(0, 100, 10_000).await.unwrap();
    assert!(events.iter().all(|event| event.kind != "task.activity"));
}

#[tokio::test]
async fn activity_requires_the_claiming_worker() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = claimed(&store, definition("foreign"), "foreign").await;
    let refused = store
        .record_activity(
            WorkerId::new("wkr_ZZZZZZZZZZZZ"),
            record.id,
            activity(vec![prompt(0, "x")]),
            T0,
        )
        .await;
    assert!(matches!(refused, Err(StoreError::Unauthorized)));
}

#[tokio::test]
async fn capabilities_add_remove_and_guard_live_tasks() {
    let store = HubStore::open_in_memory().unwrap();
    let add: myrlet_protocol::CreateCapabilityRequest = serde_json::from_value(
        serde_json::json!({ "name": "docker", "description": "runs containers" }),
    )
    .unwrap();
    let (created, event) = store.add_capability(add.clone(), T0).await.unwrap();
    assert_eq!(created.capability.name, "docker");
    assert_eq!(event.kind, "capability.changed");
    assert!(!event.payload["removed"].as_bool().unwrap());
    let duplicate = store.add_capability(add, T0).await;
    assert!(matches!(duplicate, Err(StoreError::CapabilityExists)));

    // A non-terminal Task requiring the name blocks removal.
    let demanding: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "needs docker",
        "prompt": "p",
        "routing": { "requiredCapabilities": ["docker"] },
    }))
    .unwrap();
    let task = submit(&store, "docker-task", demanding).await;
    let in_use = store.remove_capability("docker".into(), T0).await;
    assert!(matches!(in_use, Err(StoreError::CapabilityInUse)));
    assert_eq!(
        store.list_capabilities().await.unwrap().capabilities.len(),
        1
    );

    // Once the Task is terminal, removal succeeds and emits a removal event.
    store
        .cancel_task("c".into(), task.id, cancel_request(), None, T0)
        .await
        .unwrap();
    let (removed, event) = store.remove_capability("docker".into(), T0).await.unwrap();
    assert!(removed.removed);
    assert!(event.payload["removed"].as_bool().unwrap());
    assert!(store
        .list_capabilities()
        .await
        .unwrap()
        .capabilities
        .is_empty());
}

#[tokio::test]
async fn eligibility_diagnostics_explain_why_a_queued_task_is_unclaimed() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = submit(&store, "diag", definition("diagnosed")).await;

    // The online, capable Worker count reflects the live connection map.
    let online: HashSet<WorkerId> = [worker()].into_iter().collect();
    let eased = store
        .task_eligibility_diagnostics(record.id.clone(), online.clone(), T0)
        .await
        .unwrap();
    assert!(eased.claimable);
    assert_eq!(eased.diagnostics.online_eligible_worker_count, 1);
    assert!(eased.diagnostics.missing_capabilities.is_empty());
    assert_eq!(eased.diagnostics.queued_for_ms, Some(0));
    // No soft preference is set, so both preference hints are absent.
    assert_eq!(eased.diagnostics.worker_with_preferred_role_online, None);
    assert_eq!(
        eased.diagnostics.worker_with_preferred_executor_kind_online,
        None
    );

    // No Worker connected: nothing can claim it.
    let lonely = store
        .task_eligibility_diagnostics(record.id.clone(), HashSet::new(), T0 + 5_000)
        .await
        .unwrap();
    assert_eq!(lonely.diagnostics.online_eligible_worker_count, 0);
    assert_eq!(lonely.diagnostics.queued_for_ms, Some(5_000));

    // A soft preference reports whether an eligible Worker matches it.
    let mut preferred = definition("preferred");
    preferred.routing.preferred_role = Some("builder".into());
    preferred.routing.preferred_executor_kind = Some(myrlet_protocol::ExecutorKind::Claude);
    let with_pref = store
        .create_task("pref".into(), preferred, None, T0)
        .await
        .unwrap()
        .0;
    let hinted = store
        .task_eligibility_diagnostics(with_pref.id.clone(), online, T0)
        .await
        .unwrap();
    assert_eq!(
        hinted.diagnostics.worker_with_preferred_role_online,
        Some(false),
        "the enrolled Worker has no builder role"
    );
    assert_eq!(
        hinted
            .diagnostics
            .worker_with_preferred_executor_kind_online,
        Some(true),
        "the enrolled Worker reports the claude kind"
    );
}

#[tokio::test]
async fn task_list_total_stays_constant_across_pages() {
    let store = HubStore::open_in_memory().unwrap();
    let mut created = 0;
    for index in 0..10 {
        submit(&store, &format!("page{index}"), definition("p")).await;
        created += 1;
    }
    // `created_at_ms` is identical (the helper uses a fixed T0), so ordering is by id.
    let mut cursor: Option<String> = None;
    let mut seen: Vec<String> = Vec::new();
    let mut totals = Vec::new();
    loop {
        let page = store
            .list_tasks(myrlet_protocol::TaskListQuery {
                limit: Some(3),
                cursor: cursor.clone(),
                ..Default::default()
            })
            .await
            .unwrap();
        totals.push(page.total_tasks);
        seen.extend(page.tasks.iter().map(|task| task.id.to_string()));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(created, 10);
    // totalTasks is the count of matching Tasks, not the remainder after the cursor.
    assert!(
        totals.iter().all(|total| *total == 10),
        "totalTasks must not shrink across pages: {totals:?}"
    );
    assert_eq!(seen.len(), 10, "every Task appears exactly once");
    let unique: std::collections::HashSet<&String> = seen.iter().collect();
    assert_eq!(unique.len(), 10, "no Task repeats across pages");
}

/// Two Workers each satisfy one of two required capabilities but neither satisfies both;
/// diagnostics must report both capabilities as covered while no single Worker is eligible.
#[tokio::test]
async fn eligibility_diagnostics_cover_split_capabilities_without_a_full_match() {
    let store = HubStore::open_in_memory().unwrap();
    for name in ["rust", "docker"] {
        let request: myrlet_protocol::CreateCapabilityRequest = serde_json::from_value(
            serde_json::json!({ "name": name, "description": "test capability" }),
        )
        .unwrap();
        store.add_capability(request, T0).await.unwrap();
    }

    // Worker A reports `rust`, Worker B reports `docker`.
    async fn enroll(store: &HubStore, id: &str, capability: &str) {
        let issued = store
            .create_enrollment_code(Some(600), None, T0)
            .await
            .unwrap();
        let request: myrlet_protocol::PairWorkerRequest =
            serde_json::from_value(serde_json::json!({
                "enrollmentCode": issued.enrollment_code,
                "workerId": id,
            }))
            .unwrap();
        store
            .redeem_pairing_code("hub_1".into(), request, T0)
            .await
            .unwrap();
        let inv: WorkerInventory = serde_json::from_value(serde_json::json!({
            "slots": 1,
            "capabilities": [capability],
            "executorKinds": ["claude"],
        }))
        .unwrap();
        store
            .record_inventory(WorkerId::new(id), inv, T0)
            .await
            .unwrap();
        store.approve_worker(WorkerId::new(id), T0).await.unwrap();
    }
    enroll(&store, "wkr_00000000000A", "rust").await;
    enroll(&store, "wkr_00000000000B", "docker").await;

    let mut task = definition("needs both");
    task.routing.required_capabilities = vec!["rust".into(), "docker".into()];
    let record = store
        .create_task("split".into(), task, None, T0)
        .await
        .unwrap()
        .0;

    let online: HashSet<WorkerId> = [
        WorkerId::new("wkr_00000000000A"),
        WorkerId::new("wkr_00000000000B"),
    ]
    .into_iter()
    .collect();
    let eligibility = store
        .task_eligibility_diagnostics(record.id.clone(), online, T0)
        .await
        .unwrap();
    assert!(
        eligibility.diagnostics.missing_capabilities.is_empty(),
        "both capabilities are covered by online Workers: {:?}",
        eligibility.diagnostics.missing_capabilities
    );
    assert_eq!(
        eligibility.diagnostics.online_eligible_worker_count, 0,
        "no single Worker satisfies both required capabilities"
    );
}
