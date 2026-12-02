//! Workspace catalog, Task reference, and claim-prompt tests over an in-memory Hub.

use myrlet_protocol::{
    ClaimTaskRequest, CreateWorkspaceRequest, PairWorkerRequest, TaskBundleImportRequest,
    TaskDefinition, TaskId, UpdateTaskRequest, UpdateWorkspaceRequest, WorkerId, WorkerInventory,
    WorkspaceId,
};
use myrlet_store::{HubStore, StoreError};

const T0: i64 = 1_764_070_000_000;
const WORKER: &str = "wkr_000000000000";

fn workspace_request(id: &str, name: &str, prompt: Option<&str>) -> CreateWorkspaceRequest {
    CreateWorkspaceRequest {
        id: WorkspaceId::new(id),
        name: name.into(),
        prompt: prompt.map(str::to_owned),
    }
}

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

fn cancel_request() -> myrlet_protocol::CancelTaskRequest {
    serde_json::from_value(serde_json::json!({})).unwrap()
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

#[tokio::test]
async fn direct_store_calls_cannot_bypass_workspace_validation() {
    let store = HubStore::open_in_memory().unwrap();
    for id in [".", "..", "not valid"] {
        let error = store
            .create_workspace(workspace_request(id, "Name", None), T0)
            .await
            .unwrap_err();
        assert!(matches!(error, StoreError::InvalidInput(_)), "{id}");
    }
    let nul = store
        .create_workspace(workspace_request("ops", "Ops", Some("before\0after")), T0)
        .await
        .unwrap_err();
    assert!(matches!(nul, StoreError::InvalidInput(_)));

    let empty = UpdateWorkspaceRequest::default();
    let error = store
        .update_workspace(WorkspaceId::new("general"), empty, T0)
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)));
}

#[tokio::test]
async fn workspace_catalog_crud_protects_general_and_referenced_entries() {
    let store = HubStore::open_in_memory().unwrap();
    let general = WorkspaceId::new("general");
    let ops = WorkspaceId::new("ops");

    let list = store.list_workspaces().await.unwrap();
    assert_eq!(list.workspaces.len(), 1);
    assert_eq!(list.workspaces[0].id, general);

    let created = store
        .create_workspace(
            workspace_request("ops", "Operations", Some("use the ops runbook")),
            T0,
        )
        .await
        .unwrap()
        .0;
    assert_eq!(created.name, "Operations");
    assert_eq!(created.prompt.as_deref(), Some("use the ops runbook"));
    assert_eq!(store.get_workspace(ops.clone()).await.unwrap(), created);

    let duplicate = store
        .create_workspace(workspace_request("ops", "Again", None), T0)
        .await
        .unwrap_err();
    assert!(matches!(duplicate, StoreError::WorkspaceExists));

    let update: UpdateWorkspaceRequest =
        serde_json::from_value(serde_json::json!({ "name": "Build Ops", "prompt": null })).unwrap();
    let updated = store
        .update_workspace(ops.clone(), update, T0 + 1)
        .await
        .unwrap()
        .0;
    assert_eq!(updated.name, "Build Ops");
    assert_eq!(updated.prompt, None);
    assert_eq!(updated.created_at_ms, T0);

    // Creating a Task in `ops` makes it in use; deletion is refused.
    let mut task = definition("ops task");
    task.workspace_id = ops.clone();
    let task_id = submit(&store, "ops-task", task).await;
    let in_use = store
        .remove_workspace(ops.clone(), T0 + 2)
        .await
        .unwrap_err();
    assert!(matches!(in_use, StoreError::WorkspaceInUse));

    // Finishing the Task does not release the reference: in-use means any Task.
    store
        .cancel_task("cancel".into(), task_id, cancel_request(), None, T0 + 3)
        .await
        .unwrap();
    let still_in_use = store.remove_workspace(ops, T0 + 4).await.unwrap_err();
    assert!(matches!(still_in_use, StoreError::WorkspaceInUse));

    let protected = store.remove_workspace(general, T0 + 5).await.unwrap_err();
    assert!(matches!(protected, StoreError::WorkspaceProtected));

    let unused = store
        .create_workspace(workspace_request("unused", "Unused", None), T0)
        .await
        .unwrap();
    assert!(
        store
            .remove_workspace(unused.0.id, T0 + 6)
            .await
            .unwrap()
            .0
            .removed
    );
}

#[tokio::test]
async fn task_writes_reject_an_unknown_workspace_reference() {
    let store = HubStore::open_in_memory().unwrap();
    let mut task = definition("bad reference");
    task.workspace_id = WorkspaceId::new("missing");

    let create = store
        .create_task("bad".into(), task, None, T0)
        .await
        .unwrap_err();
    assert!(matches!(create, StoreError::InvalidInput(_)));

    let task_id = submit(&store, "good", definition("good")).await;
    let update: UpdateTaskRequest =
        serde_json::from_value(serde_json::json!({ "workspaceId": "missing" })).unwrap();
    let edit = store
        .update_task("edit".into(), task_id, update, None, T0 + 1)
        .await
        .unwrap_err();
    assert!(matches!(edit, StoreError::InvalidInput(_)));

    let bundle: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [{ "title": "bundle", "prompt": "p", "workspaceId": "missing" }]
    }))
    .unwrap();
    let import = store
        .import_bundle("bundle".into(), bundle, None, T0 + 2)
        .await
        .unwrap_err();
    assert!(matches!(import, StoreError::InvalidInput(_)));
}

#[tokio::test]
async fn a_claim_delivers_only_the_applicable_workspace_prompt_and_replays_it() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let ops = WorkspaceId::new("ops");
    store
        .create_workspace(
            workspace_request("ops", "Ops", Some("workspace context")),
            T0,
        )
        .await
        .unwrap();

    let mut task = definition("workspace prompt");
    task.workspace_id = ops;
    let task_id = submit(&store, "prompt-task", task).await;
    let (response, _) = store
        .claim_task(worker(), claim(&task_id), T0)
        .await
        .unwrap();
    assert_eq!(
        response.workspace_prompt.as_deref(),
        Some("workspace context")
    );

    // Editing or clearing the catalog after the claim must not change the captured
    // execution context a replay returns.
    let changed: UpdateWorkspaceRequest =
        serde_json::from_value(serde_json::json!({ "prompt": "changed later" })).unwrap();
    store
        .update_workspace(myrlet_protocol::WorkspaceId::new("ops"), changed, T0 + 1)
        .await
        .unwrap();
    let (replay, _) = store
        .claim_task(worker(), claim(&task_id), T0)
        .await
        .unwrap();
    assert_eq!(
        replay.workspace_prompt.as_deref(),
        Some("workspace context"),
        "replay returns the prompt captured by the first claim"
    );
    let cleared: UpdateWorkspaceRequest =
        serde_json::from_value(serde_json::json!({ "prompt": null })).unwrap();
    store
        .update_workspace(myrlet_protocol::WorkspaceId::new("ops"), cleared, T0 + 2)
        .await
        .unwrap();
    let (replay, _) = store
        .claim_task(worker(), claim(&task_id), T0)
        .await
        .unwrap();
    assert_eq!(
        replay.workspace_prompt.as_deref(),
        Some("workspace context"),
        "clearing the catalog prompt does not rewrite the captured claim context"
    );

    // A Task in `general` has no Workspace prompt, and a prompt added after its claim
    // never appears on replay.
    let plain = submit(&store, "plain-task", definition("plain")).await;
    let (plain_claim, _) = store.claim_task(worker(), claim(&plain), T0).await.unwrap();
    assert_eq!(plain_claim.workspace_prompt, None);
    let late: UpdateWorkspaceRequest =
        serde_json::from_value(serde_json::json!({ "prompt": "added later" })).unwrap();
    store
        .update_workspace(myrlet_protocol::WorkspaceId::new("general"), late, T0 + 3)
        .await
        .unwrap();
    let (plain_replay, _) = store.claim_task(worker(), claim(&plain), T0).await.unwrap();
    assert_eq!(
        plain_replay.workspace_prompt, None,
        "replay keeps the captured null prompt"
    );
}
