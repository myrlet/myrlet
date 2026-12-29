//! Dependency graphs, tree depth, and promotion.

use crate::support::*;

#[tokio::test]
async fn finishing_a_prerequisite_promotes_only_its_ready_dependents() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let root = submit(&store, "root", definition("root")).await;
    let first = submit(&store, "a", child("a", &root.id)).await;
    let mut second_definition = child("b", &root.id);
    second_definition.dependencies = vec![protocol::Dependency::finished(first.id.clone())];
    let second = submit(&store, "b", second_definition).await;
    assert_eq!(second.status, TaskStatus::Held);

    execute(&store, &first.id).await;
    let promoted = store.get_task(second.id.clone()).await.unwrap();
    assert_eq!(promoted.status, TaskStatus::Queued);
    assert!(promoted.blocked_by.is_empty());
}

#[tokio::test]
async fn a_multi_dependency_dependent_waits_for_every_prerequisite() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let root = submit(&store, "root", definition("root")).await;
    let first = submit(&store, "a", child("a", &root.id)).await;
    let second = submit(&store, "b", child("b", &root.id)).await;
    let mut dependent_definition = child("c", &root.id);
    dependent_definition.dependencies = vec![
        protocol::Dependency::finished(first.id.clone()),
        protocol::Dependency::finished(second.id.clone()),
    ];
    let dependent = submit(&store, "c", dependent_definition).await;
    assert_eq!(dependent.status, TaskStatus::Held);

    // The reverse dependency index finds the dependent for either prerequisite, but the
    // readiness gate keeps it held until both are finished.
    execute(&store, &first.id).await;
    let waiting = store.get_task(dependent.id.clone()).await.unwrap();
    assert_eq!(waiting.status, TaskStatus::Held);
    assert_eq!(waiting.blocked_by.len(), 1);
    assert_eq!(waiting.blocked_by[0].task_id, second.id);

    execute(&store, &second.id).await;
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
            store::access::Coordinator::admin(),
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
            store::access::Coordinator::admin(),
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
    enrolled(&store).await;
    let root = submit(&store, "root", definition("root")).await;
    let prerequisite = submit(&store, "a", child("a", &root.id)).await;
    let mut dependent_definition = child("b", &root.id);
    dependent_definition.dependencies =
        vec![protocol::Dependency::finished(prerequisite.id.clone())];
    let dependent = submit(&store, "b", dependent_definition).await;
    assert_eq!(dependent.status, TaskStatus::Held);

    store
        .cancel_task(
            "c1".into(),
            prerequisite.id.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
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
    execute(&store, &replacement.id).await;
    store
        .update_task(
            "u1".into(),
            dependent.id.clone(),
            update_request(vec![replacement.id.clone()]),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    let eligible = store.get_task(dependent.id).await.unwrap();
    assert_eq!(eligible.status, TaskStatus::Queued);
    assert!(eligible
        .task
        .dependencies
        .iter()
        .any(|dependency| dependency.task_id == replacement.id));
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
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(self_reference, Err(StoreError::InvalidInput(_))));
    store
        .update_task(
            "u1".into(),
            second.id.clone(),
            update_request(vec![first.id.clone()]),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    let cycle = store
        .update_task(
            "u2".into(),
            first.id.clone(),
            update_request(vec![second.id.clone()]),
            store::access::Coordinator::admin(),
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
            store::access::Coordinator::admin(),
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
        .create_task(
            "l6".into(),
            child("l6", &deepest.id),
            store::access::Coordinator::admin(),
            T0,
        )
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
        .cancel_task(
            "c".into(),
            root.id.clone(),
            cancel_request(),
            store::access::Coordinator::admin(),
            T0,
        )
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

#[tokio::test]
async fn nested_patches_preserve_unrelated_fields_and_explicit_null_clears() {
    let store = HubStore::open_in_memory().unwrap();
    let predecessor = submit(&store, "prereq", definition("first")).await;
    let mut def = definition("second");
    def.dependencies
        .push(protocol::Dependency::finished(predecessor.id.clone()));
    def.execution.timeout_seconds = Some(30);
    let id = submit(&store, "second", def).await.id;
    let edits = [
        serde_json::json!({"routing":{"preferredWorkerId":"00000000000A0000"},"execution":{"preferredModel":"a"}}),
        serde_json::json!({"routing":{"preferredExecutorKind":"codex"},"execution":{"completionPolicy":"manual"}}),
        serde_json::json!({"routing":{"preferredWorkerId":null},"execution":{"preferredModel":null}}),
    ];
    for (i, edit) in edits.into_iter().enumerate() {
        let update = serde_json::from_value(edit).unwrap();
        store
            .update_task(
                format!("edit-{i}"),
                id.clone(),
                update,
                store::access::Coordinator::admin(),
                T0,
            )
            .await
            .unwrap();
        let task = store.get_task(id.clone()).await.unwrap().task;
        assert_eq!(
            task.dependencies,
            vec![protocol::Dependency::finished(predecessor.id.clone())]
        );
        assert_eq!(task.execution.timeout_seconds, Some(30));
        assert_eq!(
            task.routing
                .preferred_worker_id
                .as_ref()
                .map(|id| id.as_str()),
            (i < 2).then_some("00000000000A0000")
        );
        assert_eq!(
            task.execution.preferred_model.as_deref(),
            (i < 2).then_some("a")
        );
        if i > 0 {
            assert_eq!(
                task.routing.preferred_executor_kind,
                Some(protocol::ExecutorKind::Codex)
            );
            assert_eq!(
                task.execution.completion_policy,
                protocol::CompletionPolicy::Manual
            );
        }
    }
}
