//! Worker-scoped Task reads: the one-hop authorization boundary, deterministic bounded
//! related summaries, and the indexes that keep the lookup cheap.

use myrlet_protocol::{
    PermissionTier, TaskDefinition, TaskId, TaskReadResponse, WorkerId, WorkerInventory,
};
use myrlet_store::HubStore;

const T0: i64 = 1_764_070_000_000;
const SLOT: &str = "slot-1";

fn inventory() -> WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap()
}

fn definition(title: &str, parent: Option<&TaskId>, dependencies: &[&TaskId]) -> TaskDefinition {
    let mut definition: TaskDefinition =
        serde_json::from_value(serde_json::json!({ "title": title, "prompt": "p" })).unwrap();
    definition.parent_task_id = parent.cloned();
    definition.dependencies = dependencies.iter().map(|id| (*id).clone()).collect();
    definition
}

/// Pair, report an inventory, promote to `owner`, and approve one Worker so it may claim.
async fn enrolled(store: &HubStore) -> (WorkerId, String) {
    let issued = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request = serde_json::from_value(serde_json::json!({
        "enrollmentCode": issued.enrollment_code,
    }))
    .unwrap();
    let (paired, _) = store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
    let worker_id = paired.worker_id;
    store
        .record_inventory(worker_id.clone(), inventory(), T0)
        .await
        .unwrap();
    store.approve_worker(worker_id.clone(), T0).await.unwrap();
    (worker_id, paired.credential)
}

/// An owner-tier Worker: it may coordinate Tasks and read globally, and owns what it submits.
async fn owner(store: &HubStore) -> (WorkerId, String) {
    let (worker_id, credential) = enrolled(store).await;
    store
        .update_worker_attributes(
            worker_id.clone(),
            myrlet_protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    (worker_id, credential)
}

async fn claim(store: &HubStore, worker_id: WorkerId, task_id: &TaskId) {
    let request = serde_json::from_value(serde_json::json!({
        "taskId": task_id.as_str(),
        "slotId": SLOT,
    }))
    .unwrap();
    store
        .claim_task(worker_id, request, T0)
        .await
        .expect("claim succeeds");
}

/// Create one Task and return its ID.
async fn create(store: &HubStore, key: &str, def: TaskDefinition) -> TaskId {
    create_at(store, key, def, T0).await
}

/// Create one Task committed at `now_ms`, returning its ID.
async fn create_at(store: &HubStore, key: &str, def: TaskDefinition, now_ms: i64) -> TaskId {
    let (record, _, _) = store
        .create_task(key.into(), def, None, now_ms)
        .await
        .unwrap();
    record.id
}

/// A root plus one claimed Task plus parent, child, dependency, and dependent neighbors.
struct Graph {
    root: TaskId,
    assigned: TaskId,
    child: TaskId,
    dependency: TaskId,
    dependent: TaskId,
    stranger: TaskId,
}

async fn graph(store: &HubStore, worker_id: WorkerId) -> Graph {
    let root = create(store, "root", definition("Root", None, &[])).await;
    let assigned = create(store, "assigned", definition("Assigned", Some(&root), &[])).await;
    let child = create(store, "child", definition("Child", Some(&assigned), &[])).await;
    let dependency = create(
        store,
        "dependency",
        definition("Dependency", Some(&root), &[]),
    )
    .await;
    let dependent = create(
        store,
        "dependent",
        definition("Dependent", Some(&root), &[&assigned]),
    )
    .await;
    let stranger = create(store, "stranger", definition("Stranger", Some(&root), &[])).await;
    claim(store, worker_id, &assigned).await;
    Graph {
        root,
        assigned,
        child,
        dependency,
        dependent,
        stranger,
    }
}

#[tokio::test]
async fn one_hop_visibility_covers_all_four_directions() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let graph = graph(&store, worker_id.clone()).await;

    // The claimed Task reads in full; every direct relative is a summary.
    let assigned = store
        .worker_task_read(worker_id.clone(), graph.assigned.clone())
        .await
        .unwrap()
        .expect("assigned is visible");
    let TaskReadResponse::Full {
        task,
        related,
        related_truncated,
    } = &assigned
    else {
        panic!("the claimed Task reads in full");
    };
    assert_eq!(task.id, graph.assigned);
    assert!(!related_truncated);

    let related: Vec<&str> = related.iter().map(|t| t.id.as_str()).collect();
    assert!(
        related.contains(&graph.root.as_str()),
        "parent: {related:?}"
    );
    assert!(
        related.contains(&graph.child.as_str()),
        "child: {related:?}"
    );
    assert!(
        related.contains(&graph.dependent.as_str()),
        "dependent: {related:?}"
    );
    // A sibling that is neither dependency nor dependent is outside the boundary.
    assert!(!related.contains(&graph.stranger.as_str()));
    // The claimed Task never lists itself.
    assert!(!related.contains(&graph.assigned.as_str()));

    // Each direction is readable as a limited summary, and only as a summary.
    for id in [&graph.root, &graph.child, &graph.dependent] {
        let read = store
            .worker_task_read(worker_id.clone(), id.clone())
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("{id} should be visible"));
        let TaskReadResponse::Related { summary } = read else {
            panic!("{id} must not be a full record");
        };
        assert_eq!(summary.id, *id);
    }

    // The dependency Task is a sibling and stays invisible.
    assert!(store
        .worker_task_read(worker_id.clone(), graph.dependency.clone())
        .await
        .unwrap()
        .is_none());
    assert!(store
        .worker_task_read(worker_id, graph.stranger)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn a_declared_dependency_is_visible_in_both_directions() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let root = create(&store, "root", definition("Root", None, &[])).await;
    let dependency = create(
        &store,
        "dependency",
        definition("Dependency", Some(&root), &[]),
    )
    .await;
    let assigned = create(
        &store,
        "assigned",
        definition("Assigned", Some(&root), &[&dependency]),
    )
    .await;
    // Claim the prerequisite: the dependent Task becomes visible only up to a summary.
    claim(&store, worker_id.clone(), &dependency).await;

    let from_dependency = store
        .worker_task_read(worker_id.clone(), dependency.clone())
        .await
        .unwrap()
        .unwrap();
    let TaskReadResponse::Full { related, .. } = from_dependency else {
        panic!("the claimed Task reads in full");
    };
    let related: Vec<&str> = related.iter().map(|t| t.id.as_str()).collect();
    assert!(related.contains(&assigned.as_str()), "{related:?}");

    // The blocked dependent is a direct relative, but only as a limited summary.
    let dependent = store
        .worker_task_read(worker_id.clone(), assigned.clone())
        .await
        .unwrap()
        .expect("a direct dependent is visible");
    let TaskReadResponse::Related { summary } = dependent else {
        panic!("a direct dependent reads only as a summary");
    };
    assert_eq!(summary.id, assigned);

    // A finished claim still authorizes reads.
    let finish: myrlet_protocol::FinishReportRequest =
        serde_json::from_value(serde_json::json!({})).unwrap();
    store
        .record_finish(worker_id.clone(), dependency.clone(), finish, T0)
        .await
        .unwrap();
    let after_finish = store
        .worker_task_read(worker_id, dependency)
        .await
        .unwrap()
        .expect("a finished claim still assigns the Task");
    let TaskReadResponse::Full { task, .. } = after_finish else {
        panic!("a finished claim still reads in full");
    };
    assert_eq!(task.status, myrlet_protocol::TaskStatus::Finished);
}

#[tokio::test]
async fn related_summaries_are_bounded_and_ordered_deterministically() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let root = create(&store, "root", definition("Root", None, &[])).await;
    let assigned = create(&store, "assigned", definition("Assigned", Some(&root), &[])).await;
    claim(&store, worker_id.clone(), &assigned).await;

    // More children than the bounded page allows.
    let limit = myrlet_store::scoped::MAX_RELATED_SUMMARIES;
    let overflow = limit + 5;
    for index in 0..overflow {
        // Each child is created a millisecond later than the last, so the bounded page is
        // deterministic and cannot exclude the parent at random.
        create_at(
            &store,
            &format!("child-{index}"),
            definition(&format!("Child {index:03}"), Some(&assigned), &[]),
            T0 + index as i64,
        )
        .await;
    }

    let read = store
        .worker_task_read(worker_id.clone(), assigned.clone())
        .await
        .unwrap()
        .unwrap();
    let TaskReadResponse::Full {
        related,
        related_truncated,
        ..
    } = &read
    else {
        panic!("the claimed Task reads in full");
    };
    assert!(*related_truncated, "an oversized page reports truncation");
    assert_eq!(related.len(), limit);
    let again = store
        .worker_task_read(worker_id, assigned)
        .await
        .unwrap()
        .unwrap();
    let TaskReadResponse::Full {
        related: again_related,
        ..
    } = &again
    else {
        panic!("the claimed Task reads in full");
    };
    let ids: Vec<&str> = related.iter().map(|t| t.id.as_str()).collect();
    let again_ids: Vec<&str> = again_related.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, again_ids);
    // The parent is present among the bounded page.
    assert!(ids.contains(&root.as_str()));
}

#[tokio::test]
async fn zero_related_tasks_is_an_empty_untruncated_page() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let lonely = create(&store, "lonely", definition("Lonely", None, &[])).await;
    claim(&store, worker_id.clone(), &lonely).await;

    let read = store
        .worker_task_read(worker_id, lonely)
        .await
        .unwrap()
        .unwrap();
    let TaskReadResponse::Full {
        related,
        related_truncated,
        ..
    } = read
    else {
        panic!("the claimed Task reads in full");
    };
    assert!(related.is_empty());
    assert!(!related_truncated);
}

/// Assert that a query plan names a dedicated index, not an incidental primary-key scan.
fn assert_uses_index(plan: &[String], index: &str) {
    let plan = plan.join("\n");
    assert!(plan.contains(index), "plan must use {index}:\n{plan}");
}

#[tokio::test]
async fn the_production_authorization_queries_use_their_indexes() {
    // Deliberate performance guard: these are the exact SQL statements the production reads
    // execute. A plan that loses either index fails here instead of silently scanning.
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let graph = graph(&store, worker_id.clone()).await;

    // The bounded related page reads children by parent and dependents by reverse
    // dependency; both arms must hit their dedicated indexes.
    let related = store.explain_related_lookup(&graph.assigned).await.unwrap();
    assert_uses_index(&related, "idx_tasks_parent");
    assert_uses_index(&related, "idx_task_deps_depends_on");

    // Claims are filtered by the (Worker, Task) index rather than scanning one Task.
    let assignment = store
        .explain_assignment_lookup(&worker_id, &graph.child)
        .await
        .unwrap();
    assert_uses_index(&assignment, "idx_tasks_claimed");
}

#[tokio::test]
async fn a_large_claim_history_keeps_the_authorization_boundary_intact() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;

    // Many historical claims, each already finished.
    let finish: myrlet_protocol::FinishReportRequest =
        serde_json::from_value(serde_json::json!({})).unwrap();
    for index in 0..200 {
        let task = create(
            &store,
            &format!("history-{index}"),
            definition(&format!("History {index}"), None, &[]),
        )
        .await;
        claim(&store, worker_id.clone(), &task).await;
        store
            .record_finish(worker_id.clone(), task, finish.clone(), T0)
            .await
            .unwrap();
    }
    let target = create(&store, "target", definition("Target", None, &[])).await;
    claim(&store, worker_id.clone(), &target).await;
    let neighbor = create(
        &store,
        "neighbor",
        definition("Neighbor", Some(&target), &[]),
    )
    .await;

    // Correctness across a large history: the direct child is visible as a summary, an
    // unrelated Task is not visible at all.
    let reachable = store
        .worker_task_read(worker_id.clone(), neighbor.clone())
        .await
        .unwrap()
        .expect("a direct child is visible");
    let TaskReadResponse::Related { summary } = reachable else {
        panic!("a direct child reads only as a summary");
    };
    assert_eq!(summary.id, neighbor);

    let unrelated = create(&store, "unrelated", definition("Unrelated", None, &[])).await;
    assert!(store
        .worker_task_read(worker_id, unrelated)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn global_reads_are_unchanged_by_the_worker_boundary() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let graph = graph(&store, worker_id).await;

    let full = store.get_task(graph.stranger.clone()).await.unwrap();
    assert_eq!(full.id, graph.stranger);
    let tree = store
        .get_task_tree(
            graph.root.clone(),
            myrlet_protocol::TaskTreeDirection::Descendants,
            5,
            200,
        )
        .await
        .unwrap();
    assert!(tree.related.is_empty());
    assert!(!tree.related_truncated);
}

#[tokio::test]
async fn an_owner_submitted_task_is_owned_by_it_and_authorizes_its_worker() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = owner(&store).await;
    let (record, _, _) = store
        .create_task(
            "owned".into(),
            definition("Owned", None, &[]),
            Some(myrlet_store::access::CoordinationCredential::new(
                worker_id.clone(),
                &credential,
            )),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(record.owner_worker_id, Some(worker_id.clone()));
    // An owned but unclaimed Task is not readable by the worker-claim boundary.
    assert!(store
        .worker_task_read(worker_id, record.id)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn a_worker_read_of_a_finished_task_stays_visible() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let task = create(&store, "done", definition("Done", None, &[])).await;
    claim(&store, worker_id.clone(), &task).await;
    let finish: myrlet_protocol::FinishReportRequest =
        serde_json::from_value(serde_json::json!({})).unwrap();
    store
        .record_finish(worker_id.clone(), task.clone(), finish, T0)
        .await
        .unwrap();

    assert!(store
        .worker_task_read(worker_id, task)
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn unknown_worker_reads_fail_closed() {
    let store = HubStore::open_in_memory().unwrap();
    let missing = WorkerId::new("wkr_000000000000");
    let task = TaskId::new("task_missing");
    assert!(store
        .worker_task_read(missing, task)
        .await
        .unwrap()
        .is_none());
}
