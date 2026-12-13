//! Draft capture, the explicit manual trigger, and repeat successor creation.

use crate::support::*;

fn draft(title: &str) -> TaskDefinition {
    serde_json::from_value(serde_json::json!({ "title": title, "prompt": "" })).unwrap()
}

fn complete_draft(title: &str) -> TaskDefinition {
    serde_json::from_value(serde_json::json!({
        "title": title,
        "prompt": "do the drafted thing",
    }))
    .unwrap()
}

async fn create_draft(store: &HubStore, key: &str, definition: TaskDefinition) -> TaskRecord {
    let (record, _, _) = store
        .create_draft(
            key.into(),
            definition,
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    store.get_task(record.id).await.unwrap()
}

async fn trigger(
    store: &HubStore,
    key: &str,
    task_id: &TaskId,
) -> Result<protocol::TriggerTaskResponse, StoreError> {
    store
        .trigger_task(
            key.into(),
            task_id.clone(),
            protocol::TriggerTaskRequest {},
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .map(|(response, _, _)| response)
}

async fn total_tasks(store: &HubStore) -> u64 {
    store.list_tasks(list_limit(50)).await.unwrap().total_tasks
}

#[tokio::test]
async fn a_repeat_successor_keeps_the_capability_in_use_until_cancelled() {
    let store = HubStore::open_in_memory().unwrap();
    store
        .add_capability(
            protocol::CreateCapabilityRequest {
                name: "docker".into(),
                description: "runs containers".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let mut definition = complete_draft("needs docker");
    definition.repeat = true;
    definition.routing.required_capabilities = vec!["docker".into()];
    let original = create_draft(&store, "d", definition).await;
    let next = trigger(&store, "trigger", &original.id)
        .await
        .unwrap()
        .next_draft_id
        .unwrap();
    store
        .cancel_task(
            "cancel-first".into(),
            original.id,
            cancel_request(),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let in_use = store.remove_capability("docker".into(), T0).await;
    assert!(matches!(in_use, Err(StoreError::CapabilityInUse)));
    store
        .cancel_task(
            "cancel-next".into(),
            next,
            cancel_request(),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    assert!(
        store
            .remove_capability("docker".into(), T0)
            .await
            .unwrap()
            .0
            .removed
    );
}

#[tokio::test]
async fn a_title_only_draft_is_visible_editable_and_never_claimed() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let created = create_draft(&store, "draft", draft("Center the empty canvas")).await;
    assert_eq!(
        created.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(
        store
            .get_task(created.id.clone())
            .await
            .unwrap()
            .task
            .prompt,
        ""
    );
    assert!(
        !store
            .get_task(created.id.clone())
            .await
            .unwrap()
            .task
            .repeat
    );

    // A draft is a normal readable Task.
    let read = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        read.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );

    // The normal edit path works while the missing prompt would block submission.
    let request: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
        "prompt": "Center the empty state within the visible canvas",
    }))
    .unwrap();
    store
        .update_task(
            "edit".into(),
            created.id.clone(),
            request,
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let edited = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        edited.state,
        protocol::TaskState::Execution(TaskStatus::Draft),
        "an edit never releases"
    );
    assert_eq!(
        edited.task.prompt,
        "Center the empty state within the visible canvas"
    );

    // No Worker, free Slot, or satisfied dependency can claim a draft.
    assert!(matches!(
        store.claim_task(worker(), claim(&created.id), T0).await,
        Err(StoreError::InvalidTransition)
    ));
    assert!(store
        .claimable_for_worker(worker(), 10, HashSet::from([worker()]))
        .await
        .unwrap()
        .is_empty());

    // The queued backlog and counts exclude drafts; the draft has its own count.
    let stats = store.stats(HashSet::new(), T0).await.unwrap();
    assert_eq!(stats.tasks.draft, 1);
    assert_eq!(stats.tasks.queued, 0);
    assert_eq!(stats.totals.tasks, 1);
    assert_eq!(stats.queued.count, 0);
}

#[tokio::test]
async fn triggering_an_ordinary_draft_keeps_its_id_and_creates_no_copy() {
    let store = HubStore::open_in_memory().unwrap();
    let created = create_draft(&store, "draft", complete_draft("ordinary")).await;
    let response = trigger(&store, "release", &created.id).await.unwrap();
    assert_eq!(response.task_id, created.id);
    assert_eq!(response.status, TaskStatus::Queued);
    assert_eq!(response.next_draft_id, None);

    let released = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        released.state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
    assert_eq!(total_tasks(&store).await, 1);
}

#[tokio::test]
async fn triggering_an_incomplete_draft_reports_invalid_input_and_preserves_it() {
    let store = HubStore::open_in_memory().unwrap();
    let created = create_draft(&store, "draft", draft("still incomplete")).await;
    let refused = trigger(&store, "release", &created.id).await;
    assert!(matches!(refused, Err(StoreError::InvalidInput(_))));
    let read = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        read.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(total_tasks(&store).await, 1);
}

#[tokio::test]
async fn trigger_uses_the_existing_dependency_readiness_rule() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let parent = submit(&store, "parent", definition("parent")).await;
    let blocker = submit(&store, "blocker", child("blocker", &parent.id)).await;

    let mut waiting = complete_draft("waiting");
    waiting.parent_task_id = Some(parent.id.clone());
    waiting.dependencies = vec![blocker.id.clone()];
    let waiting = create_draft(&store, "waiting", waiting).await;
    let response = trigger(&store, "release-waiting", &waiting.id)
        .await
        .unwrap();
    assert_eq!(response.status, TaskStatus::Held);
    assert_eq!(response.next_draft_id, None);
    let held = store.get_task(waiting.id.clone()).await.unwrap();
    assert_eq!(held.state, protocol::TaskState::Execution(TaskStatus::Held));
    assert_eq!(held.blocked_by[0].task_id, blocker.id);

    // A satisfied sibling dependency releases a new draft straight to queued.
    execute(&store, &blocker.id).await;
    let mut ready = complete_draft("ready");
    ready.parent_task_id = Some(parent.id.clone());
    ready.dependencies = vec![blocker.id.clone()];
    let ready = create_draft(&store, "ready", ready).await;
    let response = trigger(&store, "release-ready", &ready.id).await.unwrap();
    assert_eq!(response.status, TaskStatus::Queued);
}

#[tokio::test]
async fn a_repeat_trigger_creates_exactly_one_clean_successor_draft() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);

    let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
        "clientRef": "local-submission",
        "title": "repeat me",
        "prompt": "carry this prompt",
        "spaceId": "general",
        "tags": ["nightly"],
        "externalReferences": ["https://example.test/spec"],
        "routing": { "requiredCapabilities": ["shell"], "preferredRole": "builder" },
        "execution": { "timeoutSeconds": 42 },
        "repeat": true,
    }))
    .unwrap();
    let (created, _, _) = store
        .create_draft("draft".into(), definition, owner.clone(), T0)
        .await
        .unwrap();
    let response = store
        .trigger_task(
            "release".into(),
            created.id.clone(),
            protocol::TriggerTaskRequest {},
            owner,
            T0,
        )
        .await
        .unwrap()
        .0;
    let successor_id = response.next_draft_id.clone().expect("a successor draft");
    assert_eq!(response.status, TaskStatus::Queued);
    assert_ne!(successor_id, created.id);

    let successor = store.get_task(successor_id.clone()).await.unwrap();
    assert_eq!(
        successor.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(successor.owner_worker_id, created.owner_worker_id);
    assert_eq!(
        successor.task.space_id,
        store
            .get_task(created.id.clone())
            .await
            .unwrap()
            .task
            .space_id
    );
    assert_eq!(successor.task.title, "repeat me");
    assert_eq!(successor.task.prompt, "carry this prompt");
    assert_eq!(successor.task.tags, vec!["nightly".to_string()]);
    assert_eq!(
        successor.task.routing.required_capabilities,
        vec!["shell".to_string()]
    );
    assert_eq!(
        successor.task.routing.preferred_role.as_deref(),
        Some("builder")
    );
    assert_eq!(
        successor.task.execution.timeout_seconds,
        Some(42),
        "execution hints are reusable"
    );
    assert!(successor.task.repeat, "successor keeps the repeat setting");
    assert_eq!(
        successor.task.client_ref, None,
        "a bundle-local correlation is not reused"
    );
    // No runtime state is copied: identity and creation time are fresh.
    assert!(successor.task.source_task_id.is_none());
    // The released draft is a root, so its successor starts its own tree.
    assert_eq!(successor.depth, 1);
    assert_eq!(successor.root_task_id, successor_id);
    assert_eq!(successor.task.parent_task_id, None);
    assert!(successor.claimed_worker_id.is_none());
    assert!(successor.slot_id.is_none());
    assert!(successor.executor_kind.is_none());
    assert!(successor.claimed_at_ms.is_none());
    assert!(successor.finished_at_ms.is_none());
    assert!(successor.terminal_at_ms.is_none());
    assert!(successor.archived_at_ms.is_none());
    assert!(successor.progress.is_none());
    assert!(successor.run.is_none());
    assert_eq!(successor.activity_count, 0);
    assert_eq!(successor.deliverable, Default::default());
    assert_eq!(total_tasks(&store).await, 2);

    // Editing the successor affects only the successor.
    let edit: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "prompt": "edited successor" })).unwrap();
    store
        .update_task(
            "edit".into(),
            successor_id,
            edit,
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let released = store.get_task(created.id).await.unwrap();
    assert_eq!(released.task.prompt, "carry this prompt");
}

#[tokio::test]
async fn a_root_successor_becomes_its_own_tree_root() {
    let store = HubStore::open_in_memory().unwrap();
    let mut definition = complete_draft("root repeat");
    definition.repeat = true;
    let released = create_draft(&store, "draft", definition).await;
    assert_eq!(released.depth, 1);
    assert_eq!(released.root_task_id, released.id);

    let successor_id = trigger(&store, "release", &released.id)
        .await
        .unwrap()
        .next_draft_id
        .expect("a successor draft");
    let successor = store.get_task(successor_id.clone()).await.unwrap();
    assert_eq!(
        successor.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(
        successor.depth, 1,
        "the successor of a root is itself a root"
    );
    assert_eq!(
        successor.root_task_id, successor_id,
        "rootTaskId equals the successor's own ID"
    );
    assert_eq!(successor.task.parent_task_id, None);

    // Descendants of the new root hang under the successor, not the released Task.
    let mut descendant = complete_draft("descendant");
    descendant.parent_task_id = Some(successor_id.clone());
    let descendant = create_draft(&store, "descendant", descendant).await;
    assert_eq!(descendant.root_task_id, successor_id);
    assert_eq!(descendant.depth, 2);
}

#[tokio::test]
async fn a_child_successor_stays_in_the_released_tasks_tree() {
    let store = HubStore::open_in_memory().unwrap();
    let parent = submit(&store, "parent", definition("parent")).await;
    let mut definition = complete_draft("child repeat");
    definition.parent_task_id = Some(parent.id.clone());
    definition.repeat = true;
    let released = create_draft(&store, "draft", definition).await;
    assert_eq!(released.root_task_id, parent.id);
    assert_eq!(released.depth, 2);

    let successor_id = trigger(&store, "release", &released.id)
        .await
        .unwrap()
        .next_draft_id
        .expect("a successor draft");
    let successor = store.get_task(successor_id).await.unwrap();
    assert_eq!(
        successor.root_task_id, parent.id,
        "a child successor stays under the original tree root"
    );
    assert_eq!(successor.depth, released.depth);
    assert_eq!(successor.task.parent_task_id, Some(parent.id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_concurrent_distinct_trigger_keys_release_at_most_once() {
    let store = HubStore::open_in_memory().unwrap();
    let mut definition = complete_draft("concurrent repeat");
    definition.repeat = true;
    let created = create_draft(&store, "draft", definition).await;

    // Two different keys are submitted concurrently; the single writer must let exactly one
    // release the draft and create its one successor.
    let (first, second) = tokio::join!(
        trigger(&store, "release-A", &created.id),
        trigger(&store, "release-B", &created.id),
    );
    let released = match (first, second) {
        (Ok(response), Err(StoreError::InvalidTransition)) => response,
        (Err(StoreError::InvalidTransition), Ok(response)) => response,
        _ => panic!("exactly one concurrent trigger must release the draft"),
    };
    assert_eq!(released.status, TaskStatus::Queued);
    let successor = released.next_draft_id.expect("exactly one successor");
    assert_eq!(
        store.get_task(successor).await.unwrap().state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(
        total_tasks(&store).await,
        2,
        "one released Task and one successor, never a second copy"
    );
}

#[tokio::test]
async fn a_draft_blocked_by_a_finished_dependency_stays_draft_until_triggered() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let parent = submit(&store, "parent", definition("parent")).await;
    let blocker = submit(&store, "blocker", child("blocker", &parent.id)).await;

    let mut waiting = complete_draft("waiting");
    waiting.parent_task_id = Some(parent.id.clone());
    waiting.dependencies = vec![blocker.id.clone()];
    let waiting = create_draft(&store, "draft", waiting).await;
    assert_eq!(
        waiting.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );

    // Completing the dependency satisfies readiness, but readiness alone never releases a
    // draft: it stays non-claimable until the explicit trigger.
    execute(&store, &blocker.id).await;
    let still_draft = store.get_task(waiting.id.clone()).await.unwrap();
    assert_eq!(
        still_draft.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert!(
        still_draft.blocked_by.is_empty(),
        "the finished dependency no longer blocks"
    );
    let claimable = store
        .claimable_for_worker(worker(), 10, HashSet::from([worker()]))
        .await
        .unwrap();
    assert!(
        !claimable.contains(&waiting.id),
        "a draft is never claimable"
    );

    // The manual trigger applies readiness and releases it as queued.
    let response = trigger(&store, "release", &waiting.id).await.unwrap();
    assert_eq!(response.status, TaskStatus::Queued);
    assert_eq!(response.next_draft_id, None);
}

#[tokio::test]
async fn a_repeat_replay_returns_the_same_successor_and_a_different_key_cannot_repeat() {
    let store = HubStore::open_in_memory().unwrap();
    let mut definition = complete_draft("repeat replay");
    definition.repeat = true;
    let created = create_draft(&store, "draft", definition).await;

    let first = trigger(&store, "release-A", &created.id).await.unwrap();
    let second = trigger(&store, "release-A", &created.id).await.unwrap();
    assert_eq!(first, second, "the replay receipt names the same successor");
    assert_eq!(total_tasks(&store).await, 2);

    // A concurrent distinct request performs the transition at most once.
    assert!(matches!(
        trigger(&store, "release-B", &created.id).await,
        Err(StoreError::InvalidTransition)
    ));
    assert_eq!(total_tasks(&store).await, 2);
}

#[tokio::test]
async fn a_failed_successor_insert_rolls_back_the_release() {
    let store = HubStore::open_in_memory().unwrap();
    let mut definition = complete_draft("rollback");
    definition.repeat = true;
    let created = create_draft(&store, "draft", definition).await;

    // Deterministic write-time failure: the successor insert aborts, so the whole trigger
    // transaction must roll back rather than leaving A released or a partial successor.
    store
        .execute_test_sql(
            "CREATE TRIGGER block_successor BEFORE INSERT ON tasks \
             WHEN NEW.status = 'draft' \
             BEGIN SELECT RAISE(ABORT, 'blocked successor'); END;"
                .into(),
        )
        .await
        .unwrap();
    assert!(trigger(&store, "release", &created.id).await.is_err());
    let read = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        read.state,
        protocol::TaskState::Execution(TaskStatus::Draft),
        "release rolled back"
    );
    assert_eq!(total_tasks(&store).await, 1, "no partial successor");

    store
        .execute_test_sql("DROP TRIGGER block_successor".into())
        .await
        .unwrap();
    let response = trigger(&store, "release-retry", &created.id).await.unwrap();
    assert!(response.next_draft_id.is_some());
    assert_eq!(total_tasks(&store).await, 2);
}

#[tokio::test]
async fn a_successor_can_be_edited_and_triggered_independently() {
    let store = HubStore::open_in_memory().unwrap();
    let mut definition = complete_draft("chain");
    definition.repeat = true;
    let first = create_draft(&store, "draft", definition).await;
    let second = trigger(&store, "release-1", &first.id)
        .await
        .unwrap()
        .next_draft_id
        .expect("first successor");

    // Edit B; A keeps its definition.
    let edit: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "prompt": "edited successor" })).unwrap();
    store
        .update_task(
            "edit".into(),
            second.clone(),
            edit,
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let released = store.get_task(first.id.clone()).await.unwrap();
    assert_eq!(released.task.prompt, "do the drafted thing");

    // Trigger B independently; it releases B and creates C. A stays as it was.
    let chain = trigger(&store, "release-2", &second).await.unwrap();
    assert_eq!(chain.status, TaskStatus::Queued);
    let third = chain.next_draft_id.expect("second successor");
    assert_ne!(third, second);
    assert_eq!(total_tasks(&store).await, 3);
    let b = store.get_task(second).await.unwrap();
    assert_eq!(b.state, protocol::TaskState::Execution(TaskStatus::Queued));
    assert_eq!(b.task.prompt, "edited successor");
    let c = store.get_task(third).await.unwrap();
    assert_eq!(c.state, protocol::TaskState::Execution(TaskStatus::Draft));
    assert_eq!(c.task.prompt, "edited successor");
    let a = store.get_task(first.id).await.unwrap();
    assert_eq!(a.state, protocol::TaskState::Execution(TaskStatus::Queued));
    assert_eq!(a.task.prompt, "do the drafted thing");
}

#[tokio::test]
async fn cancelling_an_untriggered_successor_creates_no_replacement() {
    let store = HubStore::open_in_memory().unwrap();
    let mut definition = complete_draft("cancel the successor");
    definition.repeat = true;
    let first = create_draft(&store, "draft", definition).await;
    let second = trigger(&store, "release", &first.id)
        .await
        .unwrap()
        .next_draft_id
        .expect("successor");
    store
        .cancel_task(
            "cancel".into(),
            second.clone(),
            cancel_request(),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let successor = store.get_task(second).await.unwrap();
    assert_eq!(
        successor.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
    assert_eq!(successor.terminal_at_ms, Some(T0));
    assert_eq!(total_tasks(&store).await, 2, "no replacement draft");
}

#[tokio::test]
async fn draft_authority_is_the_ordinary_task_ownership_boundary() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let (_, other_token) = enrolled_other(&store).await;
    promote(&store, other()).await;
    let owner = Coordinator::worker(worker(), &token);
    let stranger = Coordinator::worker(other(), &other_token);

    let (created, _, _) = store
        .create_draft(
            "draft".into(),
            complete_draft("owned draft"),
            owner.clone(),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(created.owner_worker_id, Some(worker()));

    let edit: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "prompt": "hijack" })).unwrap();
    assert!(matches!(
        store
            .update_task(
                "edit-other".into(),
                created.id.clone(),
                edit.clone(),
                stranger.clone(),
                T0
            )
            .await,
        Err(StoreError::NotTaskOwner)
    ));
    assert!(matches!(
        store
            .trigger_task(
                "trigger-other".into(),
                created.id.clone(),
                protocol::TriggerTaskRequest {},
                stranger,
                T0
            )
            .await,
        Err(StoreError::NotTaskOwner)
    ));

    // The effective owner still edits and releases it.
    store
        .update_task(
            "edit-owner".into(),
            created.id.clone(),
            edit,
            owner.clone(),
            T0,
        )
        .await
        .unwrap();
    store
        .trigger_task(
            "trigger-owner".into(),
            created.id,
            protocol::TriggerTaskRequest {},
            owner,
            T0,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_cancelled_draft_is_terminal_and_cannot_be_triggered() {
    let store = HubStore::open_in_memory().unwrap();
    let created = create_draft(&store, "draft", complete_draft("cancel me")).await;
    store
        .cancel_task(
            "cancel".into(),
            created.id.clone(),
            cancel_request(),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    assert!(matches!(
        trigger(&store, "release", &created.id).await,
        Err(StoreError::InvalidTransition)
    ));
    let read = store.get_task(created.id).await.unwrap();
    assert_eq!(
        read.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
}

#[tokio::test]
async fn direct_submit_still_authorizes_execution_and_never_creates_a_draft() {
    let store = HubStore::open_in_memory().unwrap();
    let submitted = submit(&store, "submit", complete_draft("ordinary submit")).await;
    assert_eq!(
        submitted.state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
    assert_eq!(total_tasks(&store).await, 1);
    let stats = store.stats(HashSet::new(), T0).await.unwrap();
    assert_eq!(stats.tasks.draft, 0);
    assert_eq!(stats.tasks.queued, 1);
}

/// The completion policy is part of the definition: a repeat trigger copies it to the
/// successor, and an unclaimed Task's policy can be edited through the ordinary path.
#[tokio::test]
async fn the_completion_policy_survives_repeat_and_pending_edits() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);

    let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "repeat manual",
        "prompt": "carry this prompt",
        "execution": { "completionPolicy": "manual" },
        "repeat": true,
    }))
    .unwrap();
    let (created, _, _) = store
        .create_draft("draft".into(), definition, owner.clone(), T0)
        .await
        .unwrap();
    assert_eq!(
        store
            .get_task(created.id.clone())
            .await
            .unwrap()
            .task
            .execution
            .completion_policy,
        protocol::CompletionPolicy::Manual
    );
    let response = store
        .trigger_task(
            "release".into(),
            created.id.clone(),
            protocol::TriggerTaskRequest {},
            owner,
            T0,
        )
        .await
        .unwrap()
        .0;
    let successor = store
        .get_task(response.next_draft_id.expect("a successor"))
        .await
        .unwrap();
    assert_eq!(
        successor.task.execution.completion_policy,
        protocol::CompletionPolicy::Manual,
        "the successor copies the completion policy"
    );

    // An unclaimed Task accepts a pending edit that switches the policy back to auto.
    let queued = submit(&store, "queued", manual_definition("manual on the wire")).await;
    let request: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
        "execution": { "completionPolicy": "auto" },
    }))
    .unwrap();
    store
        .update_task(
            "edit".into(),
            queued.id.clone(),
            request,
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let edited = store.get_task(queued.id).await.unwrap();
    assert_eq!(
        edited.task.execution.completion_policy,
        protocol::CompletionPolicy::Auto
    );

    // Once claimed, the policy is immutable.
    let claimed = submit(&store, "claimed", manual_definition("claimed")).await;
    let (dispatched, _) = store
        .claim_task(worker(), claim(&claimed.id), T0)
        .await
        .unwrap();
    assert_eq!(
        dispatched.task.execution.completion_policy,
        protocol::CompletionPolicy::Manual
    );
    let request: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
        "execution": { "completionPolicy": "auto" },
    }))
    .unwrap();
    let refused = store
        .update_task(
            "edit-2".into(),
            claimed.id.clone(),
            request,
            store::access::Coordinator::Admin,
            T0,
        )
        .await;
    assert!(matches!(refused, Err(StoreError::InvalidTransition)));
    assert_eq!(
        store
            .get_task(claimed.id)
            .await
            .unwrap()
            .task
            .execution
            .completion_policy,
        protocol::CompletionPolicy::Manual,
        "a committed claim freezes the policy"
    );
}

/// A complete draft armed at `at` with an optional interval, all scheduled instants
/// measured from the shared fixture clock `T0`.
fn scheduled_draft(title: &str, at: i64, repeat: bool, every: Option<i64>) -> TaskDefinition {
    let mut definition = complete_draft(title);
    definition.trigger_at_ms = Some(at);
    definition.repeat = repeat;
    definition.repeat_every_seconds = every;
    definition
}

fn schedule_update(
    trigger_at_ms: Option<Option<i64>>,
    every: Option<Option<i64>>,
) -> PendingTaskUpdate {
    PendingTaskUpdate {
        trigger_at_ms,
        repeat_every_seconds: every,
        ..Default::default()
    }
}

async fn edit(
    store: &HubStore,
    key: &str,
    task_id: &TaskId,
    update: PendingTaskUpdate,
    caller: Coordinator,
) -> Result<(), StoreError> {
    store
        .update_task(key.into(), task_id.clone(), update, caller, T0)
        .await
        .map(|_| ())
}

/// The Admin submit path rejects a schedule outright; a scheduled draft is draft-only.
#[tokio::test]
async fn submission_and_import_reject_a_schedule() {
    let store = HubStore::open_in_memory().unwrap();
    let refused = store
        .create_task(
            "submit".into(),
            scheduled_draft("direct", T0, false, None),
            Coordinator::Admin,
            T0,
        )
        .await;
    assert!(matches!(refused, Err(StoreError::InvalidInput(_))));
    assert_eq!(total_tasks(&store).await, 0);
}

/// Only the direct effective owner may arm; Admin may not arm an ownerless draft and an
/// ancestor owner may not arm a child, while disarm remains ordinary write authority.
#[tokio::test]
async fn arming_is_reserved_to_the_direct_effective_owner() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);
    let admin = Coordinator::Admin;

    // An Admin-created draft is ownerless and cannot arrive armed.
    let ownerless = store
        .create_draft(
            "admin-draft".into(),
            scheduled_draft("ownerless", T0, false, None),
            admin.clone(),
            T0,
        )
        .await;
    assert!(matches!(ownerless, Err(StoreError::InvalidInput(_))));

    // A taken-over draft is armed by its new direct owner.
    let taken = create_draft(&store, "plain", complete_draft("take me")).await;
    store
        .take_ownership("take".into(), taken.id.clone(), owner.clone(), T0)
        .await
        .unwrap();
    edit(
        &store,
        "arm-owner",
        &taken.id,
        schedule_update(Some(Some(T0 + 60_000)), None),
        owner.clone(),
    )
    .await
    .expect("the direct owner arms its draft");
    assert_eq!(
        store
            .get_task(taken.id.clone())
            .await
            .unwrap()
            .task
            .trigger_at_ms,
        Some(T0 + 60_000)
    );

    // Admin may not retime that grant, but may disarm it with null fields.
    assert!(matches!(
        edit(
            &store,
            "admin-arm",
            &taken.id,
            schedule_update(Some(Some(T0 + 1)), None),
            admin.clone(),
        )
        .await,
        Err(StoreError::InvalidInput(_))
    ));
    edit(
        &store,
        "admin-disarm",
        &taken.id,
        schedule_update(Some(None), None),
        admin.clone(),
    )
    .await
    .expect("Admin keeps ordinary disarm authority");
    let cleared = store.get_task(taken.id).await.unwrap().task;
    assert_eq!(cleared.trigger_at_ms, None);
}

/// A scheduled draft releases through the due scan exactly once, and the manual trigger
/// competes with it without ever double-releasing.
#[tokio::test]
async fn a_due_draft_releases_once_and_beats_a_manual_race() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);
    let (created, _, _) = store
        .create_draft(
            "scheduled".into(),
            scheduled_draft("scheduled", T0 + 1_000, false, None),
            owner.clone(),
            T0,
        )
        .await
        .unwrap();

    // Nothing is due before the instant.
    assert!(store
        .due_draft_ids(T0)
        .await
        .unwrap()
        .into_iter()
        .all(|id| id != created.id));
    let now = T0 + 1_000;
    assert_eq!(
        store.due_draft_ids(now).await.unwrap(),
        vec![created.id.clone()]
    );
    let events = store
        .trigger_due_draft(created.id.clone(), now)
        .await
        .unwrap();
    assert!(events.iter().any(|event| event.kind == "task.queued"));
    let released = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        released.state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
    assert_eq!(
        released.task.trigger_at_ms, None,
        "the consumed schedule is cleared"
    );

    // The second pass finds nothing; a later manual trigger is InvalidTransition.
    assert!(store.due_draft_ids(now).await.unwrap().is_empty());
    assert!(matches!(
        store
            .trigger_task(
                "late".into(),
                created.id.clone(),
                protocol::TriggerTaskRequest {},
                owner,
                now,
            )
            .await,
        Err(StoreError::InvalidTransition)
    ));
}

/// A manual trigger before the due time consumes the occurrence, so the scheduled pass
/// finds nothing left to release and still preserves the repeat successor.
#[tokio::test]
async fn a_manual_trigger_early_consumes_the_scheduled_occurrence() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);
    let (created, _, _) = store
        .create_draft(
            "scheduled-repeat".into(),
            scheduled_draft("early", T0 + 60_000, true, Some(3_600)),
            owner.clone(),
            T0,
        )
        .await
        .unwrap();
    let response = store
        .trigger_task(
            "early".into(),
            created.id.clone(),
            protocol::TriggerTaskRequest {},
            owner,
            T0,
        )
        .await
        .unwrap()
        .0;
    assert_eq!(response.status, TaskStatus::Queued);
    let successor = response.next_draft_id.expect("one successor");
    assert!(store.due_draft_ids(T0 + 1_000).await.unwrap().is_empty());
    let next = store.get_task(successor).await.unwrap();
    assert_eq!(
        next.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(next.task.trigger_at_ms, Some(T0 + 60_000 + 3_600_000));
    assert_eq!(next.task.repeat_every_seconds, Some(3_600));
}

/// Downtime coalesces into exactly one release, and the successor advances from the stored
/// occurrence by whole intervals rather than from the release time.
#[tokio::test]
async fn a_repeating_release_coalesces_downtime_into_one_successor() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);
    let at = T0;
    let (created, _, _) = store
        .create_draft(
            "chain".into(),
            scheduled_draft("chain", at, true, Some(60)),
            owner.clone(),
            T0,
        )
        .await
        .unwrap();
    // The Hub was down for five intervals plus a part.
    let now = at + 5 * 60_000 + 1;
    let events = store
        .trigger_due_draft(created.id.clone(), now)
        .await
        .unwrap();
    assert!(events.iter().any(|event| event.kind == "task.created"));
    let released = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        released.state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
    let successor = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id != created.id)
        .expect("one successor");
    assert_eq!(successor.trigger_at_ms, Some(at + 6 * 60_000));
}

/// A definition that became invalid after arming is disarmed with a diagnostic, stays an
/// editable draft, and consumes no release; the invalid successor insert rolls back.
#[tokio::test]
async fn an_invalid_due_definition_disarms_without_releasing() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);
    store
        .add_capability(
            protocol::CreateCapabilityRequest {
                name: "gpu".into(),
                description: "gpu".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let mut definition = scheduled_draft("needs gpu", T0 + 5_000, false, None);
    definition.routing.required_capabilities = vec!["gpu".into()];
    let (created, _, _) = store
        .create_draft("invalid".into(), definition, owner, T0)
        .await
        .unwrap();
    // The armed draft keeps the capability name in use, so removal is refused until it is
    // disarmed; simulate the invalid definition the only way storage allows: retire the
    // capability through a direct write used by the store tests.
    store
        .execute_test_sql("DELETE FROM capabilities WHERE name = 'gpu'".into())
        .await
        .unwrap();
    let events = store
        .trigger_due_draft(created.id.clone(), T0 + 5_000)
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "task.updated");
    assert_eq!(events[0].payload["scheduleDisarmed"], true);
    let read = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        read.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(read.task.trigger_at_ms, None);
    assert_eq!(read.task.repeat_every_seconds, None);
    assert!(store.due_draft_ids(T0 + 5_000).await.unwrap().is_empty());
}

/// A failed successor insert rolls the release back, including the cleared schedule and
/// the status transition.
#[tokio::test]
async fn a_failed_scheduled_successor_rolls_back_the_release() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);
    let (created, _, _) = store
        .create_draft(
            "atomic".into(),
            scheduled_draft("atomic", T0 + 1_000, true, Some(3_600)),
            owner,
            T0,
        )
        .await
        .unwrap();
    store
        .execute_test_sql(
            "CREATE TRIGGER block_successor BEFORE INSERT ON tasks \
             WHEN NEW.status = 'draft' \
             BEGIN SELECT RAISE(ABORT, 'blocked successor'); END;"
                .into(),
        )
        .await
        .unwrap();
    assert!(store
        .trigger_due_draft(created.id.clone(), T0 + 1_000)
        .await
        .is_err());
    let read = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        read.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(read.task.trigger_at_ms, Some(T0 + 1_000));
    store
        .execute_test_sql("DROP TRIGGER block_successor".into())
        .await
        .unwrap();
    assert!(!store
        .trigger_due_draft(created.id, T0 + 1_000)
        .await
        .unwrap()
        .is_empty());
}

/// Revocation, demotion, takeover and cancellation each clear a standing grant; a later
/// promotion does not restore it.
#[tokio::test]
async fn losing_or_changing_ownership_clears_the_grant() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);
    let (created, _, _) = store
        .create_draft(
            "owned".into(),
            scheduled_draft("owned", T0 + 60_000, false, None),
            owner.clone(),
            T0,
        )
        .await
        .unwrap();

    // Demotion clears it atomically and promotion does not bring it back.
    store
        .update_worker_attributes(
            worker(),
            protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Worker),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .get_task(created.id.clone())
            .await
            .unwrap()
            .task
            .trigger_at_ms,
        None
    );
    promote(&store, worker()).await;
    assert_eq!(
        store
            .get_task(created.id.clone())
            .await
            .unwrap()
            .task
            .trigger_at_ms,
        None
    );

    // Re-arm, then take over as another Owner: the schedule does not transfer.
    edit(
        &store,
        "rearm",
        &created.id,
        schedule_update(Some(Some(T0 + 60_000)), None),
        owner,
    )
    .await
    .unwrap();
    store
        .take_ownership("take".into(), created.id.clone(), Coordinator::Admin, T0)
        .await
        .unwrap();
    assert_eq!(
        store
            .get_task(created.id.clone())
            .await
            .unwrap()
            .task
            .trigger_at_ms,
        None
    );

    // Revocation of the owner clears a fresh grant as well.
    let (fresh, _, _) = store
        .create_draft(
            "revoked".into(),
            scheduled_draft("revoked", T0 + 60_000, false, None),
            Coordinator::worker(worker(), &token),
            T0,
        )
        .await
        .unwrap();
    store.revoke_worker(worker(), T0).await.unwrap();
    assert_eq!(
        store.get_task(fresh.id).await.unwrap().task.trigger_at_ms,
        None
    );
}

/// Cancelling the remaining draft of a chain stops recurrence and clears the schedule.
#[tokio::test]
async fn cancelling_a_scheduled_draft_clears_its_grant() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);
    let (created, _, _) = store
        .create_draft(
            "stop".into(),
            scheduled_draft("stop", T0 + 60_000, true, Some(3_600)),
            owner,
            T0,
        )
        .await
        .unwrap();
    store
        .cancel_task(
            "cancel".into(),
            created.id.clone(),
            cancel_request(),
            Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let read = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        read.state,
        protocol::TaskState::Execution(TaskStatus::Cancelled)
    );
    assert_eq!(read.task.trigger_at_ms, None);
    assert_eq!(read.task.repeat_every_seconds, None);
    assert!(store
        .due_draft_ids(T0 + 3_600_000)
        .await
        .unwrap()
        .is_empty());
}
