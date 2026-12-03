//! Hub-managed prompt/skill catalogs, bindings, claim snapshots, and the 1 MiB budget.

use myrlet_protocol::{
    ClaimContextSnapshot, ClaimTaskRequest, ContextPrompt, CreateWorkspaceRequest,
    PairWorkerRequest, PutPromptRequest, PutSkillRequest, SetBindingsRequest, SkillFile,
    TaskDefinition, TaskId, TaskStatus, WorkerId, WorkerInventory, WorkspaceId,
    MAX_CONTEXT_SNAPSHOT_BYTES,
};
use myrlet_store::{HubStore, StoreError};

const T0: i64 = 1_764_070_000_000;
const WORKER: &str = "wkr_000000000000";

fn worker() -> WorkerId {
    WorkerId::from(WORKER)
}

fn definition(title: &str) -> TaskDefinition {
    serde_json::from_value(serde_json::json!({ "title": title, "prompt": "do the thing" })).unwrap()
}

fn claim(task_id: &TaskId) -> ClaimTaskRequest {
    serde_json::from_value(serde_json::json!({
        "taskId": task_id.as_str(),
        "slotId": "slot-1",
    }))
    .unwrap()
}

async fn enrolled(store: &HubStore) -> WorkerId {
    let issued = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request: PairWorkerRequest = serde_json::from_value(serde_json::json!({
        "enrollmentCode": issued.enrollment_code,
        "workerId": WORKER,
    }))
    .unwrap();
    store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
    let inventory: WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": [],
        "executorKinds": ["claude"],
    }))
    .unwrap();
    store
        .record_inventory(worker(), inventory, T0)
        .await
        .unwrap();
    store.approve_worker(worker(), T0).await.unwrap();
    worker()
}

async fn submit(store: &HubStore, key: &str, definition: TaskDefinition) -> TaskId {
    store
        .create_task(key.into(), definition, None, T0)
        .await
        .unwrap()
        .0
        .id
}

async fn put_prompt(store: &HubStore, name: &str, text: &str) {
    store
        .put_prompt(name.into(), PutPromptRequest { text: text.into() }, T0)
        .await
        .unwrap();
}

async fn put_skill(store: &HubStore, name: &str, body: &str) {
    store
        .put_skill(
            name.into(),
            PutSkillRequest {
                files: vec![
                    SkillFile {
                        path: "SKILL.md".into(),
                        text: format!("---\nname: {name}\ndescription: Use {name}.\n---\n\n{body}"),
                    },
                    SkillFile {
                        path: "references/checklist.md".into(),
                        text: format!("checklist: {body}"),
                    },
                ],
                description: None,
            },
            T0,
        )
        .await
        .unwrap();
}

async fn bind(store: &HubStore, scope: &str, prompts: &[&str], skills: &[&str]) {
    store
        .set_bindings(
            scope.into(),
            SetBindingsRequest {
                prompts: prompts.iter().map(|name| (*name).to_string()).collect(),
                skills: skills.iter().map(|name| (*name).to_string()).collect(),
            },
            T0,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn same_name_resources_resolve_once_with_most_specific_provenance_and_replay() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let workspace = WorkspaceId::new("release-1");
    store
        .create_workspace(
            CreateWorkspaceRequest {
                id: workspace.clone(),
                name: "Release 1".into(),
            },
            T0,
        )
        .await
        .unwrap();

    put_prompt(&store, "review", "review v1").await;
    put_prompt(&store, "hub-only", "hub text").await;
    put_prompt(&store, "workspace-only", "workspace text").await;
    put_prompt(&store, "worker-only", "worker text").await;
    put_skill(&store, "review", "skill v1").await;
    put_skill(&store, "workspace-skill", "workspace skill").await;
    bind(&store, "hub", &["hub-only", "review"], &["review"]).await;
    bind(
        &store,
        "workspace:release-1",
        &["workspace-only", "review"],
        &["review", "workspace-skill"],
    )
    .await;
    bind(
        &store,
        "worker:wkr_000000000000",
        &["review", "worker-only"],
        &["review"],
    )
    .await;

    // A catalog edit before the first claim is what that claim captures.
    put_prompt(&store, "review", "review v2").await;
    put_skill(&store, "review", "skill v2").await;

    let mut task = definition("release work");
    task.workspace_id = workspace.clone();
    let task_id = submit(&store, "release-task", task).await;
    let (claimed, _) = store
        .claim_task(worker(), claim(&task_id), T0 + 10)
        .await
        .unwrap();

    let prompt_names: Vec<&str> = claimed
        .context
        .prompts
        .iter()
        .map(|prompt| prompt.name.as_str())
        .collect();
    assert_eq!(
        prompt_names,
        ["hub-only", "workspace-only", "review", "worker-only"]
    );
    assert_eq!(claimed.context.prompts[0].source, "hub");
    assert_eq!(claimed.context.prompts[1].source, "workspace:release-1");
    assert_eq!(
        claimed.context.prompts[2].source, "worker:wkr_000000000000",
        "a repeated prompt appears once at its most specific position"
    );
    assert_eq!(claimed.context.prompts[2].text, "review v2");

    let skill_names: Vec<&str> = claimed
        .context
        .skills
        .iter()
        .map(|skill| skill.name.as_str())
        .collect();
    assert_eq!(skill_names, ["review", "workspace-skill"]);
    assert_eq!(
        claimed.context.skills[0].sources,
        ["hub", "workspace:release-1", "worker:wkr_000000000000"]
    );
    assert!(claimed.context.skills[0]
        .files
        .iter()
        .any(|file| file.path == "references/checklist.md" && file.text.contains("skill v2")));

    // Edits after the claim never change what replay returns.
    put_prompt(&store, "review", "review v3").await;
    put_skill(&store, "review", "skill v3").await;
    let (replay, _) = store
        .claim_task(worker(), claim(&task_id), T0 + 20)
        .await
        .unwrap();
    assert_eq!(replay.context, claimed.context);
    assert_eq!(replay.context.prompts[2].text, "review v2");
    assert!(replay.context.skills[0]
        .files
        .iter()
        .any(|file| file.text.contains("skill v2") && !file.text.contains("skill v3")));
}

fn snapshot_size(text_len: usize) -> usize {
    let snapshot = ClaimContextSnapshot {
        workspace_id: WorkspaceId::new("general"),
        prompts: vec![ContextPrompt {
            name: "big".into(),
            source: "hub".into(),
            text: "a".repeat(text_len),
        }],
        skills: Vec::new(),
    };
    serde_json::to_vec(&snapshot).unwrap().len()
}

fn exact_limit_text_len() -> usize {
    let base = snapshot_size(0);
    let len = MAX_CONTEXT_SNAPSHOT_BYTES - base;
    assert_eq!(snapshot_size(len), MAX_CONTEXT_SNAPSHOT_BYTES);
    len
}

#[tokio::test]
async fn only_a_snapshot_exactly_at_the_budget_can_commit_a_claim() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let exact = exact_limit_text_len();
    put_prompt(&store, "big", &"a".repeat(exact)).await;
    bind(&store, "hub", &["big"], &[]).await;

    let ok_task = submit(&store, "exact", definition("exact")).await;
    let (claimed, _) = store
        .claim_task(worker(), claim(&ok_task), T0 + 1)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_vec(&claimed.context).unwrap().len(),
        MAX_CONTEXT_SNAPSHOT_BYTES
    );

    put_prompt(&store, "big", &"a".repeat(exact + 1)).await;
    let over_task = submit(&store, "over", definition("over")).await;
    let error = store
        .claim_task(worker(), claim(&over_task), T0 + 2)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        StoreError::ContextSnapshotTooLarge {
            size,
            limit
        } if size == MAX_CONTEXT_SNAPSHOT_BYTES + 1 && limit == MAX_CONTEXT_SNAPSHOT_BYTES
    ));
    let task = store.get_task(over_task).await.unwrap();
    assert_eq!(task.status, TaskStatus::Queued);
    assert_eq!(task.claimed_worker_id, None);
}

#[tokio::test]
async fn bindings_reject_unknown_resources_and_duplicate_names() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    put_prompt(&store, "known", "text").await;
    let missing = store
        .set_bindings(
            "hub".into(),
            SetBindingsRequest {
                prompts: vec!["missing".into()],
                skills: Vec::new(),
            },
            T0,
        )
        .await
        .unwrap_err();
    assert!(matches!(missing, StoreError::InvalidInput(_)));
    let duplicate = store
        .set_bindings(
            "hub".into(),
            SetBindingsRequest {
                prompts: vec!["known".into(), "known".into()],
                skills: Vec::new(),
            },
            T0,
        )
        .await
        .unwrap_err();
    assert!(matches!(duplicate, StoreError::InvalidInput(_)));
}

#[tokio::test]
async fn prompt_lists_are_metadata_only_while_named_reads_keep_the_body() {
    let store = HubStore::open_in_memory().unwrap();
    let body = "Review safely. ✓";
    put_prompt(&store, "review", body).await;

    let list = store.list_prompts().await.unwrap();
    assert_eq!(list.prompts.len(), 1);
    assert_eq!(list.prompts[0].name, "review");
    assert_eq!(list.prompts[0].byte_length, body.len() as u64);
    let serialized = serde_json::to_value(&list).unwrap();
    assert!(serialized["prompts"][0].get("text").is_none());

    let prompt = store.get_prompt("review".into()).await.unwrap();
    assert_eq!(prompt.text, body);
}
