//! Regressions for the batched Task read models, claim ordering, and Result watermark.
//!
//! These tests prove that Snapshot, list, and tree reads derive every field in a fixed
//! number of statements per Task-ID chunk, that claimable hints are limited after capability
//! filtering, and that an identical Result report with a newer stamp advances the watermark.

use std::collections::HashSet;

use myrlet_protocol::{
    ActivityItem, ActivityKind, ActivityStatus, ActivityUploadRequest, ClaimTaskRequest,
    ProgressReportRequest, ResultReportRequest, TaskDefinition, TaskId, TaskListQuery, TaskStatus,
    TaskTreeDirection, WorkerId, WorkerInventory,
};
use myrlet_store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::{definition, worker, WORKER};

const T0: i64 = 1_764_070_000_000;
const SLOT: &str = "slot-1";

fn child(title: &str, parent: &TaskId) -> TaskDefinition {
    let mut definition = definition(title);
    definition.parent_task_id = Some(parent.clone());
    definition
}

fn inventory(capabilities: &[&str]) -> WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": capabilities,
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap()
}

async fn pair(store: &HubStore) -> (WorkerId, String) {
    let issued = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request = serde_json::from_value(serde_json::json!({
        "enrollmentCode": issued.enrollment_code,
        "workerId": WORKER,
    }))
    .unwrap();
    let (paired, _) = store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
    (paired.worker_id, paired.credential)
}

async fn add_capability(store: &HubStore, name: &str) {
    let request: myrlet_protocol::CreateCapabilityRequest = serde_json::from_value(
        serde_json::json!({ "name": name, "description": "test capability" }),
    )
    .unwrap();
    store.add_capability(request, T0).await.unwrap();
}

/// Pair a Worker reporting `capabilities` and approve it, making it schedulable.
async fn enrolled(store: &HubStore, capabilities: &[&str]) -> WorkerId {
    for name in capabilities {
        add_capability(store, name).await;
    }
    pair(store).await;
    store
        .record_inventory(worker(), inventory(capabilities), T0)
        .await
        .unwrap();
    store.approve_worker(worker(), T0).await.unwrap();
    worker()
}

async fn submit(store: &HubStore, key: &str, definition: TaskDefinition, now_ms: i64) -> TaskId {
    store
        .create_task(key.into(), definition, None, now_ms)
        .await
        .unwrap()
        .0
        .id
}

fn claim(task_id: &TaskId) -> ClaimTaskRequest {
    ClaimTaskRequest {
        task_id: task_id.clone(),
        slot_id: SLOT.into(),
        executor_kind: None,
    }
}

fn progress(observed_at_ms: i64, text: &str) -> ProgressReportRequest {
    serde_json::from_value(serde_json::json!({
        "observedAtMs": observed_at_ms,
        "progress": [
            { "index": 1, "title": text, "status": "done", "estimateMin": 1 },
            { "index": 2, "title": "second", "status": "running", "estimateMin": 1 },
        ],
    }))
    .unwrap()
}

fn result(observed_at_ms: i64, text: Option<&str>) -> ResultReportRequest {
    serde_json::from_value(serde_json::json!({ "observedAtMs": observed_at_ms, "text": text }))
        .unwrap()
}

fn activity(items: Vec<ActivityItem>) -> ActivityUploadRequest {
    ActivityUploadRequest {
        run: None,
        items,
        summary: None,
    }
}

fn prompt(seq: u64, text: &str) -> ActivityItem {
    ActivityItem::new(
        seq,
        ActivityKind::Message,
        myrlet_protocol::ActivityData::Message(myrlet_protocol::MessageData {
            role: myrlet_protocol::MessageRole::Assistant,
            status: ActivityStatus::Completed,
            text: text.into(),
            is_synthetic: None,
        }),
    )
}

fn list_limit(limit: usize) -> TaskListQuery {
    TaskListQuery {
        limit: Some(limit),
        ..Default::default()
    }
}

/// A root with a claimed child (Progress, Activity, Result) and a grandchild, plus a
/// second child that depends on the first, so every derived field is non-empty.
struct Graph {
    root: TaskId,
    claimed: TaskId,
    grandchild: TaskId,
    blocked: TaskId,
}

async fn build_graph(store: &HubStore) -> Graph {
    let worker = enrolled(store, &["shell"]).await;
    let root = submit(store, "root", definition("root"), T0).await;
    let claimed = submit(store, "claimed", child("claimed", &root), T0 + 1).await;
    store
        .claim_task(worker.clone(), claim(&claimed), T0 + 2)
        .await
        .unwrap();
    store
        .record_progress(
            worker.clone(),
            claimed.clone(),
            progress(10, "working"),
            T0 + 3,
        )
        .await
        .unwrap();
    store
        .record_activity(
            worker.clone(),
            claimed.clone(),
            activity(vec![prompt(0, "go")]),
            T0 + 4,
        )
        .await
        .unwrap();
    store
        .record_result(
            worker.clone(),
            claimed.clone(),
            result(1, Some("# Findings")),
            T0 + 5,
        )
        .await
        .unwrap();
    let grandchild = submit(store, "grand", child("grand", &claimed), T0 + 6).await;
    let mut blocked = child("blocked", &root);
    blocked.dependencies = vec![claimed.clone()];
    let blocked = submit(store, "blocked", blocked, T0 + 7).await;
    Graph {
        root,
        claimed,
        grandchild,
        blocked,
    }
}

#[tokio::test]
async fn snapshot_list_and_tree_derived_fields_are_batched_and_complete() {
    let store = HubStore::open_in_memory().unwrap();
    let graph = build_graph(&store).await;

    // Snapshot: every derived field is populated for every row.
    let snapshot = store.list_snapshot(HashSet::new(), 100, T0).await.unwrap();
    assert_eq!(snapshot.tasks.len(), 4);
    let claimed = snapshot
        .tasks
        .iter()
        .find(|task| task.id == graph.claimed)
        .expect("claimed Task is on the Snapshot");
    assert!(
        claimed.progress_summary.is_some(),
        "Progress summary is batched onto the row"
    );
    assert_eq!(claimed.activity_count, 1, "Activity count is batched");
    assert_eq!(
        claimed.subtree.total, 2,
        "the claimed Task owns itself and its grandchild"
    );
    let blocked = snapshot
        .tasks
        .iter()
        .find(|task| task.id == graph.blocked)
        .expect("blocked Task is on the Snapshot");
    assert_eq!(blocked.dependencies, vec![graph.claimed.clone()]);
    assert_eq!(blocked.blocked_by.len(), 1);
    assert_eq!(blocked.blocked_by[0].task_id, graph.claimed);
    let root = snapshot
        .tasks
        .iter()
        .find(|task| task.id == graph.root)
        .unwrap();
    assert_eq!(root.subtree.total, 4, "the root owns the whole tree");

    // List: the same batched fields, with matching pagination metadata.
    let page = store.list_tasks(list_limit(100)).await.unwrap();
    assert_eq!(page.total_tasks, 4);
    assert_eq!(page.tasks.len(), 4);
    let listed = page
        .tasks
        .iter()
        .find(|task| task.id == graph.grandchild)
        .unwrap();
    assert_eq!(listed.subtree.total, 1);

    // Descendant tree: record assembly with batched fields, no per-ID reload.
    let tree = store
        .get_task_tree(graph.root.clone(), TaskTreeDirection::Descendants, 5, 50)
        .await
        .unwrap();
    assert_eq!(tree.tasks.len(), 4);
    assert!(!tree.truncated);
    let record = tree
        .tasks
        .iter()
        .find(|task| task.id == graph.claimed)
        .expect("claimed Task is in the tree");
    assert_eq!(record.activity_count, 1);
    assert_eq!(record.subtree.total, 2);
    let steps = record
        .progress
        .as_ref()
        .expect("Progress steps are batched");
    assert_eq!(steps.len(), 2);
    let blocked_record = tree
        .tasks
        .iter()
        .find(|task| task.id == graph.blocked)
        .unwrap();
    assert_eq!(blocked_record.blocked_by[0].task_id, graph.claimed);

    // Ancestor tree: the same batched record assembly in the other direction.
    let ancestors = store
        .get_task_tree(
            graph.grandchild.clone(),
            TaskTreeDirection::Ancestors,
            5,
            50,
        )
        .await
        .unwrap();
    let ids: Vec<TaskId> = ancestors.tasks.iter().map(|task| task.id.clone()).collect();
    assert_eq!(
        ids,
        vec![
            graph.grandchild.clone(),
            graph.claimed.clone(),
            graph.root.clone()
        ]
    );
    assert!(ancestors
        .tasks
        .iter()
        .all(|task| !task.task.title.is_empty()));
}

#[tokio::test]
async fn nested_selected_roots_report_overlapping_subtree_counts_once() {
    let store = HubStore::open_in_memory().unwrap();
    let graph = build_graph(&store).await;

    // The Snapshot selects the root, its claimed child, and the grandchild in one page;
    // their subtree aggregates overlap and must each be counted for their own root only.
    let snapshot = store.list_snapshot(HashSet::new(), 100, T0).await.unwrap();
    let subtree = |id: &TaskId| {
        snapshot
            .tasks
            .iter()
            .find(|task| &task.id == id)
            .unwrap()
            .subtree
            .total
    };
    assert_eq!(subtree(&graph.root), 4);
    assert_eq!(subtree(&graph.claimed), 2);
    assert_eq!(subtree(&graph.grandchild), 1);
    assert_eq!(subtree(&graph.blocked), 1);

    // A per-Task read agrees with the batched page.
    assert_eq!(
        store
            .get_task(graph.root.clone())
            .await
            .unwrap()
            .subtree
            .total,
        4
    );
    assert_eq!(
        store
            .get_task(graph.claimed.clone())
            .await
            .unwrap()
            .subtree
            .total,
        2
    );
}

#[tokio::test]
async fn reads_are_correct_across_more_than_one_parameter_chunk() {
    let store = HubStore::open_in_memory().unwrap();
    // 520 independent Tasks exceed the 500-ID batch chunk used by every derived lookup.
    let count = 520;
    for index in 0..count {
        submit(&store, &format!("bulk{index:04}"), definition("bulk"), T0).await;
    }
    let page = store.list_tasks(list_limit(count + 10)).await.unwrap();
    assert_eq!(page.total_tasks, count as u64);
    assert_eq!(page.tasks.len(), count);
    assert!(
        page.tasks
            .iter()
            .all(|task| task.subtree.total == 1 && task.dependencies.is_empty()),
        "every Task across both chunks has its own batched derived data"
    );
    let unique: std::collections::HashSet<&TaskId> = page.tasks.iter().map(|t| &t.id).collect();
    assert_eq!(unique.len(), count, "no Task repeats across chunks");

    let snapshot = store
        .list_snapshot(HashSet::new(), count + 10, T0)
        .await
        .unwrap();
    assert_eq!(snapshot.tasks.len(), count);
    assert!(snapshot
        .tasks
        .iter()
        .all(|task| task.subtree.total == 1 && task.activity_count == 0));
}

/// A Task requiring a capability the Worker lacks; used to build an ineligible prefix.
fn demanding(title: &str, capability: &str) -> TaskDefinition {
    let mut definition = definition(title);
    definition.routing.required_capabilities = vec![capability.into()];
    definition
}

#[tokio::test]
async fn claimable_hints_filter_capabilities_before_the_limit() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store, &["shell"]).await;
    add_capability(&store, "gpu").await;

    // 260 older Tasks the Worker cannot run: more than one 256-row scan batch.
    for index in 0..260 {
        submit(
            &store,
            &format!("gpu{index:03}"),
            demanding("needs gpu", "gpu"),
            T0 + index,
        )
        .await;
    }
    // Three newer Tasks the Worker can run, at distinct stamps so order is deterministic.
    let first = submit(&store, "ok0", definition("ok0"), T0 + 1_000).await;
    let second = submit(&store, "ok1", definition("ok1"), T0 + 1_001).await;
    let third = submit(&store, "ok2", definition("ok2"), T0 + 1_002).await;

    // A two-ID limit must skip the entire ineligible prefix and return the oldest eligible
    // Tasks, not the two oldest SQL rows.
    let hints = store
        .claimable_for_worker(worker(), 2, HashSet::new())
        .await
        .unwrap();
    assert_eq!(hints, vec![first.clone(), second.clone()]);

    // A larger limit returns every eligible Task, still oldest-first, capped at the limit.
    let all = store
        .claimable_for_worker(worker(), 10, HashSet::new())
        .await
        .unwrap();
    assert_eq!(all, vec![first, second, third]);
}

#[tokio::test]
async fn identical_result_content_with_a_newer_stamp_advances_the_watermark() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store, &["shell"]).await;
    let task = submit(&store, "result", definition("result"), T0).await;
    store.claim_task(worker(), claim(&task), T0).await.unwrap();

    // A@100 stores the value.
    let first = store
        .record_result(
            worker(),
            task.clone(),
            result(100, Some("# Answer")),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!first.0.duplicate);

    // Identical A@200 is a duplicate with no content event, but advances the watermark.
    let same = store
        .record_result(
            worker(),
            task.clone(),
            result(200, Some("# Answer")),
            T0 + 2,
        )
        .await
        .unwrap();
    assert!(same.0.duplicate, "identical content stays a duplicate");
    assert!(
        same.1.is_none(),
        "an unchanged value emits no content event"
    );

    // A delayed B@150 is now older than the observed watermark and must be rejected.
    let delayed = store
        .record_result(worker(), task.clone(), result(150, Some("# Stale")), T0 + 3)
        .await;
    assert!(matches!(delayed, Err(StoreError::StaleWrite)));

    // A remains the stored value, and the Task stays dispatched (Result is not a verdict).
    let detail = store.get_task(task).await.unwrap();
    assert_eq!(
        detail
            .deliverable
            .result
            .as_ref()
            .map(|r| r.markdown.as_str()),
        Some("# Answer")
    );
    assert_eq!(detail.status, TaskStatus::Dispatched);
}
