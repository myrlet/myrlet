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

#[tokio::test]
async fn a_finished_prerequisite_releases_only_dependents_whose_conditions_all_hold() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let root = submit(&store, "root", definition("root")).await;
    let first = submit(&store, "a", child("a", &root.id)).await;
    let second = submit(&store, "b", child("b", &root.id)).await;

    let mut ready_definition = child("ready", &root.id);
    ready_definition.dependencies = vec![protocol::Dependency::finished(first.id.clone())];
    let ready = submit(&store, "ready", ready_definition).await;
    let mut waiting_definition = child("waiting", &root.id);
    waiting_definition.dependencies = vec![
        protocol::Dependency::finished(first.id.clone()),
        protocol::Dependency::finished(second.id.clone()),
    ];
    let waiting = submit(&store, "waiting", waiting_definition).await;
    assert_eq!(ready.status, TaskStatus::Held);
    assert_eq!(waiting.status, TaskStatus::Held);
    assert_eq!(waiting.blocked_by.len(), 2);

    execute(&store, &first.id).await;
    assert_eq!(
        store.get_task(ready.id).await.unwrap().status,
        TaskStatus::Queued
    );
    let still_held = store.get_task(waiting.id.clone()).await.unwrap();
    assert_eq!(still_held.status, TaskStatus::Held);
    assert_eq!(still_held.blocked_by.len(), 1);
    assert_eq!(still_held.blocked_by[0].task_id, second.id);

    execute(&store, &second.id).await;
    let released = store.get_task(waiting.id).await.unwrap();
    assert_eq!(released.status, TaskStatus::Queued);
    assert!(released.blocked_by.is_empty());
}

#[tokio::test]
async fn mixed_dependency_conditions_release_only_when_both_are_satisfied() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let finished_prereq = submit(&store, "finish", definition("finish")).await;
    let idle_prereq = submit(&store, "idle", manual_definition("idle")).await;
    let mut dependent_definition = definition("dependent");
    dependent_definition.dependencies = vec![
        protocol::Dependency::finished(finished_prereq.id.clone()),
        protocol::Dependency::idle(idle_prereq.id.clone()),
    ];
    let dependent = submit(&store, "dependent", dependent_definition).await;
    assert_eq!(dependent.status, TaskStatus::Held);
    assert!(dependent
        .blocked_by
        .iter()
        .all(|block| block.status == TaskStatus::Queued));
    let mut expected_blockers = vec![finished_prereq.id.clone(), idle_prereq.id.clone()];
    expected_blockers.sort();
    assert_eq!(
        dependent
            .blocked_by
            .iter()
            .map(|block| block.task_id.clone())
            .collect::<Vec<_>>(),
        expected_blockers
    );

    // Finishing only the `finished` prerequisite keeps the `idle` condition unsatisfied.
    execute(&store, &finished_prereq.id).await;
    let waiting = store.get_task(dependent.id.clone()).await.unwrap();
    assert_eq!(waiting.status, TaskStatus::Held);
    assert_eq!(waiting.blocked_by.len(), 1);
    assert_eq!(waiting.blocked_by[0].task_id, idle_prereq.id);
    assert_eq!(
        waiting.blocked_by[0].condition,
        protocol::DependencyCondition::Idle
    );

    // A durable idle Round satisfies the remaining condition and promotes exactly once.
    store
        .claim_task(worker(), claim(&idle_prereq.id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), idle_prereq.id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    let (_, idle_events) = store
        .report_lifecycle(
            worker(),
            idle_prereq.id.clone(),
            settle_idle(2, 1, T0 + 1),
            T0 + 1,
        )
        .await
        .unwrap();
    let promoted = store.get_task(dependent.id.clone()).await.unwrap();
    assert_eq!(promoted.status, TaskStatus::Queued);
    assert!(promoted.blocked_by.is_empty());
    assert!(idle_events.iter().any(|event| {
        event.kind == "task.queued" && event.payload["taskId"] == dependent.id.as_str()
    }));

    // Finishing the idle prerequisite later neither reverses nor repeats the promotion.
    let (_, finish_events) = store
        .report_lifecycle(worker(), idle_prereq.id, finish_at(3, T0 + 2), T0 + 2)
        .await
        .unwrap();
    assert!(!finish_events
        .iter()
        .any(|event| event.kind == "task.queued"));
    assert_eq!(
        store.get_task(dependent.id).await.unwrap().status,
        TaskStatus::Queued
    );
}

#[tokio::test]
async fn update_rejects_transitive_cycles_and_non_sibling_edges() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let other_root = submit(&store, "other-root", definition("other-root")).await;
    let a = submit(&store, "a", child("a", &root.id)).await;
    let b = submit(&store, "b", child("b", &root.id)).await;
    let c = submit(&store, "c", child("c", &root.id)).await;
    let other_child = submit(&store, "other-child", child("other-child", &other_root.id)).await;

    // Build b -> a and c -> b, then attempt the transitive closure a -> c.
    store
        .update_task(
            "b-on-a".into(),
            b.id.clone(),
            update_request(vec![a.id.clone()]),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    store
        .update_task(
            "c-on-b".into(),
            c.id.clone(),
            update_request(vec![b.id.clone()]),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    let cycle = store
        .update_task(
            "a-on-c".into(),
            a.id.clone(),
            update_request(vec![c.id.clone()]),
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(
        matches!(cycle, Err(StoreError::InvalidInput(_))),
        "{cycle:?}"
    );
    let unchanged = store.get_task(a.id.clone()).await.unwrap();
    assert_eq!(unchanged.status, TaskStatus::Queued);
    assert!(unchanged.task.dependencies.is_empty());

    // Self-reference and cross-parent dependencies are rejected on update as well.
    let self_reference = store
        .update_task(
            "a-self".into(),
            a.id.clone(),
            update_request(vec![a.id.clone()]),
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(self_reference, Err(StoreError::InvalidInput(_))));
    let non_sibling = store
        .update_task(
            "a-other-child".into(),
            a.id.clone(),
            update_request(vec![other_child.id.clone()]),
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(non_sibling, Err(StoreError::InvalidInput(_))));
    let root_on_child = store
        .update_task(
            "root-on-child".into(),
            root.id.clone(),
            update_request(vec![a.id.clone()]),
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(root_on_child, Err(StoreError::InvalidInput(_))));

    // A new Task also refuses a dependency outside its own sibling set.
    let mut cross_parent = child("cross-parent", &other_root.id);
    cross_parent.dependencies = vec![protocol::Dependency::finished(a.id.clone())];
    let created = store
        .create_task(
            "cross-parent".into(),
            cross_parent,
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(
        matches!(created, Err(StoreError::InvalidInput(_))),
        "{created:?}"
    );
}

#[tokio::test]
async fn task_tree_bounds_ancestors_descendants_and_excludes_other_roots() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let a = submit(&store, "a", child("a", &root.id)).await;
    let b = submit(&store, "b", child("b", &root.id)).await;
    let a1 = submit(&store, "a1", child("a1", &a.id)).await;
    let b1 = submit(&store, "b1", child("b1", &b.id)).await;
    let a2 = submit(&store, "a2", child("a2", &a1.id)).await;
    let a3 = submit(&store, "a3", child("a3", &a2.id)).await;
    let other_root = submit(&store, "other-root", definition("other")).await;
    let other_child = submit(&store, "other-child", child("other-child", &other_root.id)).await;

    let mut level2 = vec![a.id.clone(), b.id.clone()];
    level2.sort();
    let mut level3 = vec![a1.id.clone(), b1.id.clone()];
    level3.sort();
    let mut expected = vec![root.id.clone()];
    expected.extend(level2.clone());
    expected.extend(level3.clone());
    expected.extend([a2.id.clone(), a3.id.clone()]);

    // Full descendants: level by level, root first, unrelated roots excluded.
    let tree = store
        .get_task_tree(root.id.clone(), TaskTreeDirection::Descendants, 5, 50)
        .await
        .unwrap();
    assert_eq!(tree.root_task_id, root.id);
    assert_eq!(
        tree.tasks
            .iter()
            .map(|task| task.id.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(!tree.truncated);
    assert!(tree
        .tasks
        .iter()
        .all(|task| task.id != other_root.id && task.id != other_child.id));

    // maxDepth keeps the anchor plus that many levels and reports truncation.
    let shallow = store
        .get_task_tree(root.id.clone(), TaskTreeDirection::Descendants, 2, 50)
        .await
        .unwrap();
    let mut shallow_expected = vec![root.id.clone()];
    shallow_expected.extend(level2);
    shallow_expected.extend(level3);
    assert_eq!(
        shallow
            .tasks
            .iter()
            .map(|task| task.id.clone())
            .collect::<Vec<_>>(),
        shallow_expected
    );
    assert!(shallow.truncated);

    // limit clips the page after the anchor and marks truncation.
    let clipped = store
        .get_task_tree(root.id.clone(), TaskTreeDirection::Descendants, 5, 2)
        .await
        .unwrap();
    assert_eq!(clipped.tasks.len(), 2);
    assert_eq!(clipped.tasks[0].id, root.id);
    assert_eq!(clipped.tasks[1].id, expected[1]);
    assert!(clipped.truncated);

    // A leaf subtree is the anchor alone; ancestors walk upward anchor-first.
    let leaf = store
        .get_task_tree(a3.id.clone(), TaskTreeDirection::Descendants, 5, 50)
        .await
        .unwrap();
    assert_eq!(
        leaf.tasks
            .iter()
            .map(|task| task.id.clone())
            .collect::<Vec<_>>(),
        vec![a3.id.clone()]
    );
    assert_eq!(leaf.root_task_id, root.id);
    assert!(!leaf.truncated);
    let ancestors = store
        .get_task_tree(a3.id.clone(), TaskTreeDirection::Ancestors, 5, 50)
        .await
        .unwrap();
    assert_eq!(
        ancestors
            .tasks
            .iter()
            .map(|task| task.id.clone())
            .collect::<Vec<_>>(),
        vec![
            a3.id.clone(),
            a2.id.clone(),
            a1.id.clone(),
            a.id.clone(),
            root.id.clone()
        ]
    );
    assert!(!ancestors.truncated);

    // Ancestor traversal honors maxDepth and reports that the root remains beyond it.
    let limited = store
        .get_task_tree(a3.id.clone(), TaskTreeDirection::Ancestors, 2, 50)
        .await
        .unwrap();
    assert_eq!(
        limited
            .tasks
            .iter()
            .map(|task| task.id.clone())
            .collect::<Vec<_>>(),
        vec![a3.id.clone(), a2.id.clone(), a1.id.clone()]
    );
    assert!(limited.truncated);
    let root_only = store
        .get_task_tree(root.id.clone(), TaskTreeDirection::Ancestors, 5, 50)
        .await
        .unwrap();
    assert_eq!(root_only.tasks.len(), 1);
    assert!(!root_only.truncated);
}
