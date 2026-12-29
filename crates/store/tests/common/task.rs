//! Task and claim fixtures: canonical definitions and timestamped submissions.

use protocol::{ClaimTaskRequest, TaskDefinition, TaskId};
use store::HubStore;

use super::T0;

const SLOT: &str = "slot-1";

pub fn definition(title: &str) -> TaskDefinition {
    serde_json::from_value(serde_json::json!({ "title": title, "prompt": "do the thing" })).unwrap()
}

pub fn child(title: &str, parent: &TaskId) -> TaskDefinition {
    let mut definition = definition(title);
    definition.parent_task_id = Some(parent.clone());
    definition
}

/// A definition whose execution completion policy is `manual`.
pub fn manual_definition(title: &str) -> TaskDefinition {
    let mut definition = definition(title);
    definition.execution.completion_policy = protocol::CompletionPolicy::Manual;
    definition
}

pub fn claim(task_id: &TaskId) -> ClaimTaskRequest {
    claim_slot(task_id, SLOT)
}

pub fn claim_slot(task_id: &TaskId, slot_id: &str) -> ClaimTaskRequest {
    ClaimTaskRequest {
        task_id: task_id.clone(),
        slot_id: slot_id.into(),
        executor_kind: None,
        capabilities: Vec::new(),
    }
}

pub async fn submit(store: &HubStore, key: &str, definition: TaskDefinition) -> TaskId {
    submit_at(store, key, definition, T0).await
}

pub async fn submit_at(
    store: &HubStore,
    key: &str,
    definition: TaskDefinition,
    now_ms: i64,
) -> TaskId {
    store
        .create_task(
            key.into(),
            definition,
            store::access::Coordinator::admin(),
            now_ms,
        )
        .await
        .unwrap()
        .0
        .id
}
