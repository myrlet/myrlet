//! Worker-scoped Task reads: the one-hop authorization boundary, deterministic bounded
//! related summaries, and the indexes that keep the lookup cheap.

use protocol::{CreateSpaceRequest, PermissionTier, SpaceId, TaskId, TaskReadResponse, WorkerId};
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::task::{child, claim, definition, submit, submit_at};
use common::worker::enrolled;
use common::T0;

/// An owner-tier Worker: it may coordinate Tasks and read globally, and owns what it submits.
async fn owner(store: &HubStore) -> (WorkerId, String) {
    let (worker_id, credential) = enrolled(store).await;
    store
        .update_worker_attributes(
            worker_id.clone(),
            protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    (worker_id, credential)
}

async fn claim_as(store: &HubStore, worker_id: WorkerId, task_id: &TaskId) {
    store
        .claim_task(worker_id, claim(task_id), T0)
        .await
        .expect("claim succeeds");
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
    let root = submit(store, "root", definition("Root")).await;
    let assigned = submit(store, "assigned", child("Assigned", &root)).await;
    let child_task = submit(store, "child", child("Child", &assigned)).await;
    let dependency = submit(store, "dependency", child("Dependency", &root)).await;
    let mut dependent_definition = child("Dependent", &root);
    dependent_definition.dependencies = vec![protocol::Dependency::finished(assigned.clone())];
    let dependent = submit(store, "dependent", dependent_definition).await;
    let stranger = submit(store, "stranger", child("Stranger", &root)).await;
    claim_as(store, worker_id, &assigned).await;
    Graph {
        root,
        assigned,
        child: child_task,
        dependency,
        dependent,
        stranger,
    }
}

fn no_launch(now_ms: i64) -> protocol::LifecycleReport {
    protocol::LifecycleReport {
        seq: 1,
        observed_at_ms: now_ms,
        event: protocol::LifecycleEvent::Finish,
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
        ..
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

    // Approved Workers hold general read, so every general Task is a full read.
    for id in [
        &graph.root,
        &graph.child,
        &graph.dependent,
        &graph.dependency,
        &graph.stranger,
    ] {
        let read = store
            .worker_task_read(worker_id.clone(), id.clone())
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("{id} should be visible"));
        let TaskReadResponse::Full { task, .. } = read else {
            panic!("{id} must be a full record");
        };
        assert_eq!(task.id, *id);
    }

    // A direct child in a restricted Space is filtered from the related list and concealed.
    store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("private"),
                name: "Private".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let mut private_definition = child("Private child", &graph.assigned);
    private_definition.space_id = SpaceId::new("private");
    let private_child = submit(&store, "private-child", private_definition).await;
    let read = store
        .worker_task_read(worker_id.clone(), graph.assigned.clone())
        .await
        .unwrap()
        .unwrap();
    let TaskReadResponse::Full { related, .. } = read else {
        panic!("the claimed Task reads in full");
    };
    assert!(!related.iter().any(|task| task.id == private_child));
    assert!(store
        .worker_task_read(worker_id, private_child)
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn a_declared_dependency_is_visible_in_both_directions() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let root = submit(&store, "root", definition("Root")).await;
    let dependency = submit(&store, "dependency", child("Dependency", &root)).await;
    let mut assigned_definition = child("Assigned", &root);
    assigned_definition.dependencies = vec![protocol::Dependency::finished(dependency.clone())];
    let assigned = submit(&store, "assigned", assigned_definition).await;
    // Claim the prerequisite: the dependent Task becomes visible only up to a summary.
    claim_as(&store, worker_id.clone(), &dependency).await;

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

    // The dependent is in the readable general Space, so it reads in full.
    let dependent = store
        .worker_task_read(worker_id.clone(), assigned.clone())
        .await
        .unwrap()
        .expect("a direct dependent is visible");
    let TaskReadResponse::Full { task, .. } = dependent else {
        panic!("a readable dependent reads in full");
    };
    assert_eq!(task.id, assigned);

    // A finished claim still authorizes reads. The dependency was claimed but never began a
    // Round, so Finish proves a definite no-launch.
    store
        .report_lifecycle(worker_id.clone(), dependency.clone(), no_launch(T0), T0)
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
    assert_eq!(
        task.state,
        protocol::TaskState::Execution(protocol::TaskStatus::Finished)
    );
}

#[tokio::test]
async fn related_summaries_are_bounded_and_ordered_deterministically() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let root = submit(&store, "root", definition("Root")).await;
    let assigned = submit(&store, "assigned", child("Assigned", &root)).await;
    claim_as(&store, worker_id.clone(), &assigned).await;

    // More children than the bounded page allows.
    let limit = store::scoped::MAX_RELATED_SUMMARIES;
    let overflow = limit + 5;
    for index in 0..overflow {
        // Each child is created a millisecond later than the last, so the bounded page is
        // deterministic and cannot exclude the parent at random.
        submit_at(
            &store,
            &format!("child-{index}"),
            child(&format!("Child {index:03}"), &assigned),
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
    let lonely = submit(&store, "lonely", definition("Lonely")).await;
    claim_as(&store, worker_id.clone(), &lonely).await;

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
    let related = store
        .explain_related_lookup(&worker_id, &graph.assigned)
        .await
        .unwrap();
    assert_uses_index(&related, "idx_tasks_parent");
    assert_uses_index(&related, "idx_task_dependencies_depends_on");

    // The production claim lookup resolves the Task primary key instead of scanning.
    let assignment = store
        .explain_assignment_lookup(&worker_id, &graph.child)
        .await
        .unwrap();
    assert!(
        assignment
            .iter()
            .any(|step| step.contains("task_claims") && step.contains("USING INDEX")),
        "claim lookup must use an index:\n{}",
        assignment.join("\n")
    );
}

#[tokio::test]
async fn a_large_claim_history_keeps_the_authorization_boundary_intact() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;

    // Many historical claims, each already finished.
    for index in 0..200 {
        let task = submit(
            &store,
            &format!("history-{index}"),
            definition(&format!("History {index}")),
        )
        .await;
        claim_as(&store, worker_id.clone(), &task).await;
        store
            .report_lifecycle(worker_id.clone(), task, no_launch(T0), T0)
            .await
            .unwrap();
    }
    let target = submit(&store, "target", definition("Target")).await;
    claim_as(&store, worker_id.clone(), &target).await;
    let neighbor = submit(&store, "neighbor", child("Neighbor", &target)).await;

    // General Tasks remain fully readable across the large history; a Task in a
    // restricted Space stays concealed.
    let reachable = store
        .worker_task_read(worker_id.clone(), neighbor.clone())
        .await
        .unwrap()
        .expect("a direct child is visible");
    let TaskReadResponse::Full { task, .. } = reachable else {
        panic!("a general Task reads in full");
    };
    assert_eq!(task.id, neighbor);

    store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("private"),
                name: "Private".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let mut hidden_definition = definition("Hidden");
    hidden_definition.space_id = SpaceId::new("private");
    let hidden = submit(&store, "hidden", hidden_definition).await;
    assert!(store
        .worker_task_read(worker_id, hidden)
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
            protocol::TaskTreeDirection::Descendants,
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
    store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("private"),
                name: "Private".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let mut restricted = definition("Owned");
    restricted.space_id = SpaceId::new("private");
    let (record, _, _) = store
        .create_task(
            "owned".into(),
            restricted,
            store::access::Coordinator::worker(worker_id.clone(), &credential),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(record.owner_worker_id, Some(worker_id.clone()));
    // Without a Space grant, ownership does not make the Task readable to the Worker scope.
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
    let task = submit(&store, "done", definition("Done")).await;
    claim_as(&store, worker_id.clone(), &task).await;
    store
        .report_lifecycle(worker_id.clone(), task.clone(), no_launch(T0), T0)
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
    let missing = WorkerId::new("9999999999990000").unwrap();
    let task = TaskId::new("DDDD000000000001").unwrap();
    assert!(store
        .worker_task_read(missing, task)
        .await
        .unwrap()
        .is_none());
}
