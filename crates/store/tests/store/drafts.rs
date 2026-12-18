//! Draft capture and the explicit manual trigger. Drafts are not Schedules: automatic
//! release lives in the standalone Schedule model.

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
    assert_eq!(
        created.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    // Trigger validates the complete executable definition exactly as submission does.
    let refused = trigger(&store, "release", &created.id).await;
    assert!(
        matches!(refused, Err(StoreError::InvalidInput(_))),
        "{refused:?}"
    );
    let still = store.get_task(created.id.clone()).await.unwrap();
    assert_eq!(
        still.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    assert_eq!(total_tasks(&store).await, 1);
    // Filling in the definition lets the same draft be released.
    let edit: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "prompt": "fill in the prompt" })).unwrap();
    store
        .update_task(
            "fill".into(),
            created.id.clone(),
            edit,
            Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let response = trigger(&store, "release-2", &created.id).await.unwrap();
    assert_eq!(response.status, TaskStatus::Queued);
}

#[tokio::test]
async fn trigger_uses_the_existing_dependency_readiness_rule() {
    let store = HubStore::open_in_memory().unwrap();
    enrolled(&store).await;
    let parent = submit(&store, "parent", definition("parent")).await;
    let blocker = submit(&store, "blocker", child("blocker", &parent.id)).await;

    let mut waiting = complete_draft("waiting");
    waiting.parent_task_id = Some(parent.id.clone());
    waiting.dependencies = vec![protocol::Dependency::finished(blocker.id.clone())];
    let waiting = create_draft(&store, "waiting", waiting).await;
    let response = trigger(&store, "release-waiting", &waiting.id)
        .await
        .unwrap();
    assert_eq!(response.status, TaskStatus::Held);
    let held = store.get_task(waiting.id.clone()).await.unwrap();
    assert_eq!(held.state, protocol::TaskState::Execution(TaskStatus::Held));
    assert_eq!(held.blocked_by[0].task_id, blocker.id);

    // A satisfied sibling dependency releases a new draft straight to queued.
    execute(&store, &blocker.id).await;
    let mut ready = complete_draft("ready");
    ready.parent_task_id = Some(parent.id.clone());
    ready.dependencies = vec![protocol::Dependency::finished(blocker.id.clone())];
    let ready = create_draft(&store, "ready", ready).await;
    let response = trigger(&store, "release-ready", &ready.id).await.unwrap();
    assert_eq!(response.status, TaskStatus::Queued);
}

#[tokio::test]
async fn two_concurrent_distinct_trigger_keys_release_at_most_once() {
    let store = std::sync::Arc::new(HubStore::open_in_memory().unwrap());
    let created = create_draft(&store, "draft", complete_draft("race")).await;
    let mut handles = Vec::new();
    for key in ["k1", "k2", "k3", "k4"] {
        let store = store.clone();
        let id = created.id.clone();
        handles.push(tokio::spawn(async move { trigger(&store, key, &id).await }));
    }
    let mut ok = 0;
    let mut lost = 0;
    for handle in handles {
        match handle.await.unwrap() {
            Ok(_) => ok += 1,
            Err(StoreError::InvalidTransition) => lost += 1,
            other => panic!("unexpected outcome: {other:?}"),
        }
    }
    assert_eq!(ok, 1);
    assert_eq!(lost, 3);
    assert_eq!(total_tasks(&store).await, 1, "no replacement draft");
}

#[tokio::test]
async fn a_draft_blocked_by_a_finished_dependency_stays_draft_until_triggered() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let blocker = submit(&store, "blocker", definition("blocker")).await;
    execute(&store, &blocker.id).await;
    let mut waiting = complete_draft("waiting");
    waiting.dependencies = vec![protocol::Dependency::finished(blocker.id.clone())];
    let draft = create_draft(&store, "waiting", waiting).await;
    // Readiness alone never releases a draft.
    assert_eq!(
        draft.state,
        protocol::TaskState::Execution(TaskStatus::Draft)
    );
    let response = trigger(&store, "release", &draft.id).await.unwrap();
    assert_eq!(response.status, TaskStatus::Queued);
}

#[tokio::test]
async fn draft_authority_is_the_owner_tier_regardless_of_owner_assignment() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let (_, other_token) = enrolled_other(&store).await;
    promote(&store, other()).await;
    let owner_tier = Coordinator::worker(worker(), &token);
    let other_owner_tier = Coordinator::worker(other(), &other_token);
    let (_, worker_tier_token) = pair_as(&store, "1234567890ABCDEF").await;

    let (created, _, _) = store
        .create_draft(
            "draft".into(),
            complete_draft("owned draft"),
            owner_tier.clone(),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(created.owner_worker_id, Some(worker()));

    // Task owner assignment grants no exclusive write authority: any owner-tier Worker may
    // edit and trigger the draft.
    let edit: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "prompt": "updated" })).unwrap();
    store
        .update_task(
            "edit-other".into(),
            created.id.clone(),
            edit.clone(),
            other_owner_tier.clone(),
            T0,
        )
        .await
        .unwrap();
    store
        .update_task(
            "edit-owner".into(),
            created.id.clone(),
            edit,
            owner_tier,
            T0 + 1,
        )
        .await
        .unwrap();
    // A Worker-tier credential is refused no matter that it holds the matching owner field.
    let worker_tier = Coordinator::worker(
        protocol::WorkerId::new("1234567890ABCDEF").unwrap(),
        &worker_tier_token,
    );
    assert!(matches!(
        store
            .update_task(
                "edit-worker".into(),
                created.id.clone(),
                PendingTaskUpdate::default(),
                worker_tier,
                T0 + 2
            )
            .await,
        Err(StoreError::OwnerTierRequired)
    ));
    store
        .trigger_task(
            "trigger-other".into(),
            created.id,
            protocol::TriggerTaskRequest {},
            other_owner_tier,
            T0 + 3,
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

/// An unclaimed Task's completion policy can be edited through the ordinary path.
#[tokio::test]
async fn completion_policy_is_editable_on_an_unclaimed_task() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let owner = Coordinator::worker(worker(), &token);
    let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "manual later",
        "prompt": "carry this prompt",
        "execution": { "completionPolicy": "auto" },
    }))
    .unwrap();
    let (created, _, _) = store
        .create_draft("draft".into(), definition, owner.clone(), T0)
        .await
        .unwrap();
    let edit: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
        "execution": { "completionPolicy": "manual" }
    }))
    .unwrap();
    store
        .update_task("edit".into(), created.id.clone(), edit, owner, T0 + 1)
        .await
        .unwrap();
    assert_eq!(
        store
            .get_task(created.id)
            .await
            .unwrap()
            .task
            .execution
            .completion_policy,
        protocol::CompletionPolicy::Manual
    );
}
