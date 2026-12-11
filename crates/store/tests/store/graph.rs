//! Dependency graphs, tree depth, promotion, and cooperative finish.

use crate::support::*;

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
async fn a_dependency_edit_moves_a_queued_task_to_held_and_back() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let prerequisite = submit(&store, "prereq", child("prereq", &root.id)).await;
    assert_eq!(prerequisite.status, TaskStatus::Queued);
    let dependent = submit(&store, "dependent", child("dependent", &root.id)).await;
    assert_eq!(dependent.status, TaskStatus::Queued);

    // An edit that introduces an unfinished dependency moves `queued -> held`.
    store
        .update_task(
            "u1".into(),
            dependent.id.clone(),
            update_request(vec![prerequisite.id.clone()]),
            None,
            T0,
        )
        .await
        .unwrap();
    let held = store.get_task(dependent.id.clone()).await.unwrap();
    assert_eq!(held.status, TaskStatus::Held);
    assert_eq!(held.blocked_by.len(), 1);
    assert_eq!(held.blocked_by[0].task_id, prerequisite.id);

    // Removing that dependency satisfies readiness again, `held -> queued`.
    store
        .update_task(
            "u2".into(),
            dependent.id.clone(),
            update_request(Vec::new()),
            None,
            T0,
        )
        .await
        .unwrap();
    let queued = store.get_task(dependent.id).await.unwrap();
    assert_eq!(queued.status, TaskStatus::Queued);
    assert!(queued.blocked_by.is_empty());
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
