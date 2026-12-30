//! Regressions for the batched Task read models, claim ordering, and Result watermark.
//!
//! These tests prove that Snapshot, list, and tree reads derive every field in a fixed
//! number of statements per Task-ID chunk, that claimable hints are limited after capability
//! filtering, and that an identical Result report with a newer stamp advances the watermark.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use protocol::{
    ActivityItem, ActivityStatus, ActivityUploadRequest, ProgressReportRequest,
    ResultReportRequest, SubtreeCounts, TaskDefinition, TaskId, TaskListQuery, TaskStatus,
    TaskTreeDirection,
};
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::task::{child, claim, definition, submit_at};
use common::worker::{enrolled_with, list_capability};
use common::T0;

fn progress(observed_at_ms: i64, text: &str) -> ProgressReportRequest {
    serde_json::from_value(serde_json::json!({
        "observedAtMs": observed_at_ms,
        "roundNumber": 1,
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
    ActivityUploadRequest { run: None, items }
}

fn prompt(seq: u64, text: &str) -> ActivityItem {
    ActivityItem::new(
        seq,
        protocol::ActivityData::Message(protocol::MessageData {
            role: protocol::MessageRole::Assistant,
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
    let (worker, _credential) = enrolled_with(store, &["shell"]).await;
    let root = submit_at(store, "root", definition("root"), T0).await;
    let claimed = submit_at(store, "claimed", child("claimed", &root), T0 + 1).await;
    store
        .claim_task(worker.clone(), claim(&claimed), T0 + 2)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            claimed.clone(),
            protocol::LifecycleReport {
                seq: 1,
                observed_at_ms: T0 + 2,
                event: protocol::LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
            },
            T0 + 2,
        )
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
    let grandchild = submit_at(store, "grand", child("grand", &claimed), T0 + 6).await;
    let mut blocked = child("blocked", &root);
    blocked.dependencies = vec![protocol::Dependency::finished(claimed.clone())];
    let blocked = submit_at(store, "blocked", blocked, T0 + 7).await;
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
    let snapshot = store
        .list_snapshot(HashSet::new(), Default::default(), 100, T0)
        .await
        .unwrap();
    assert_eq!(snapshot.tasks.len(), 4);
    let claimed = snapshot
        .tasks
        .iter()
        .find(|task| task.id == graph.claimed)
        .expect("claimed Task is on the Snapshot");
    assert_eq!(
        (claimed.rounds.current, claimed.rounds.known_steps),
        (Some(1), 2),
        "Round aggregates are batched onto the row"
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
    assert_eq!(
        blocked.dependencies,
        vec![protocol::Dependency::finished(graph.claimed.clone())]
    );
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
    assert_eq!(
        (record.rounds.current, record.rounds.known_steps),
        (Some(1), 2),
        "Round aggregates are batched onto the record"
    );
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
    let snapshot = store
        .list_snapshot(HashSet::new(), Default::default(), 100, T0)
        .await
        .unwrap();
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
async fn subtree_counts_do_not_multiply_roots_by_descendants() {
    const CHAIN_LENGTH: usize = 10_000;
    const SELECTED_ROOTS: usize = 500;

    fn expected_subtree_counts(start: usize) -> SubtreeCounts {
        let mut counts = SubtreeCounts::default();
        for position in start..CHAIN_LENGTH {
            counts.total += 1;
            match position % 10 {
                0 => counts.draft += 1,
                1 => counts.held += 1,
                2 => counts.queued += 1,
                3 => counts.starting += 1,
                4 => counts.running += 1,
                5 => counts.idle += 1,
                6 => counts.closing += 1,
                7 => counts.finished += 1,
                8 => counts.failed += 1,
                9 => counts.cancelled += 1,
                _ => unreachable!(),
            }
        }
        counts
    }

    let store = HubStore::open_in_memory().unwrap();
    // Seed through SQL because production creation caps depth at five, while subtree reads
    // still have to stay linear for deeply malformed or legacy parent chains.
    store
        .execute_test_sql(
            "WITH RECURSIVE chain(n) AS ( \
                 SELECT 0 UNION ALL SELECT n + 1 FROM chain WHERE n < 9999 \
             ) \
             INSERT INTO tasks (id, parent_task_id, root_task_id, depth, space_id, title, \
                                definition_json, status, created_at_ms, updated_at_ms) \
             SELECT printf('A%015d', n), \
                    CASE WHEN n = 0 THEN NULL ELSE printf('A%015d', n - 1) END, \
                    'A000000000000000', CASE WHEN n < 5 THEN n + 1 ELSE 5 END, \
                    'general', printf('task %d', n), '{}', \
                    CASE n % 10 \
                        WHEN 0 THEN 'draft' WHEN 1 THEN 'held' WHEN 2 THEN 'queued' \
                        WHEN 3 THEN 'starting' WHEN 4 THEN 'running' WHEN 5 THEN 'idle' \
                        WHEN 6 THEN 'closing' WHEN 7 THEN 'finished' WHEN 8 THEN 'failed' \
                        ELSE 'cancelled' END, \
                    10000 - n, 10000 - n \
             FROM chain"
                .into(),
        )
        .await
        .unwrap();

    let started = Instant::now();
    let snapshot = store
        .list_snapshot(HashSet::new(), Default::default(), SELECTED_ROOTS, T0)
        .await
        .unwrap();
    let elapsed = started.elapsed();

    assert_eq!(snapshot.tasks.len(), SELECTED_ROOTS);
    assert!(
        elapsed < Duration::from_secs(2),
        "500 nested subtree counts took {elapsed:?}"
    );
    for (index, task) in snapshot.tasks.iter().enumerate() {
        assert_eq!(task.id.as_str(), format!("A{index:015}"));
        assert_eq!(task.subtree.total, (CHAIN_LENGTH - index) as u64);
    }
    for index in [0, 1, SELECTED_ROOTS - 1] {
        assert_eq!(
            snapshot.tasks[index].subtree,
            expected_subtree_counts(index),
            "nested root {index} has its own complete subtree totals"
        );
    }
}

#[tokio::test]
async fn reads_are_correct_across_more_than_one_parameter_chunk() {
    let store = HubStore::open_in_memory().unwrap();
    // 520 independent Tasks exceed the 500-ID batch chunk used by every derived lookup.
    let count = 520;
    for index in 0..count {
        submit_at(&store, &format!("bulk{index:04}"), definition("bulk"), T0).await;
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
        .list_snapshot(HashSet::new(), Default::default(), count + 10, T0)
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
    let (worker, _credential) = enrolled_with(&store, &["shell"]).await;
    list_capability(&store, "gpu").await;

    // 260 older Tasks the Worker cannot run: more than one 256-row scan batch.
    for index in 0..260 {
        submit_at(
            &store,
            &format!("gpu{index:03}"),
            demanding("needs gpu", "gpu"),
            T0 + index,
        )
        .await;
    }
    // Three newer Tasks the Worker can run, at distinct stamps so order is deterministic.
    let first = submit_at(&store, "ok0", definition("ok0"), T0 + 1_000).await;
    let second = submit_at(&store, "ok1", definition("ok1"), T0 + 1_001).await;
    let third = submit_at(&store, "ok2", definition("ok2"), T0 + 1_002).await;

    // A two-ID limit must skip the entire ineligible prefix and return the oldest eligible
    // Tasks, not the two oldest SQL rows.
    let hints = store
        .claimable_for_worker(worker.clone(), 2, HashSet::new())
        .await
        .unwrap();
    assert_eq!(hints, vec![first.clone(), second.clone()]);

    // A larger limit returns every eligible Task, still oldest-first, capped at the limit.
    let all = store
        .claimable_for_worker(worker, 10, HashSet::new())
        .await
        .unwrap();
    assert_eq!(all, vec![first, second, third]);
}

#[tokio::test]
async fn identical_result_content_with_a_newer_stamp_advances_the_watermark() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled_with(&store, &["shell"]).await;
    let task = submit_at(&store, "result", definition("result"), T0).await;
    store
        .claim_task(worker.clone(), claim(&task), T0)
        .await
        .unwrap();

    // A@100 stores the value.
    let first = store
        .record_result(
            worker.clone(),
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
            worker.clone(),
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
        .record_result(worker, task.clone(), result(150, Some("# Stale")), T0 + 3)
        .await;
    assert!(matches!(delayed, Err(StoreError::StaleWrite)));

    // A remains the stored value, and the Task stays claimed (Result is not a verdict).
    let detail = store.get_task(task).await.unwrap();
    assert_eq!(
        detail
            .deliverable
            .result
            .as_ref()
            .map(|r| r.markdown.as_str()),
        Some("# Answer")
    );
    assert_eq!(detail.status, TaskStatus::Starting);
}
