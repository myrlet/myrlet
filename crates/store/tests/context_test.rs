//! Scoped Prompt management, the claim snapshot, and the fixed Context budget.

use protocol::{
    ClaimContextSnapshot, CreateSpaceRequest, DeletePromptResponse, PutPromptRequest,
    PutSpaceGrantRequest, SpaceAccessLevel, SpaceId, TaskStatus, DEFAULT_HUB_PROMPT,
    MAX_CONTEXT_BYTES,
};
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::task::{claim, definition, submit};
use common::worker::enrolled;
use common::T0;

/// `tempfile` directories are not uniformly private across platforms; the store's open
/// path requires an owner-only parent.
fn private_tempdir() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    directory
}

async fn put_prompt(store: &HubStore, id: &str, text: &str) -> protocol::Prompt {
    store
        .put_prompt(id.into(), PutPromptRequest { text: text.into() }, T0)
        .await
        .unwrap()
}

async fn create_space(store: &HubStore, id: &str) {
    store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new(id),
                name: format!("Space {id}"),
            },
            T0,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn prompt_scopes_are_independent_and_hold_one_prompt_each() {
    let store = HubStore::open_in_memory().unwrap();
    let (_worker, _credential) = enrolled(&store).await;
    create_space(&store, "myrlet").await;

    // The Hub name and a Space id may coincide: scopes are independent namespaces.
    let hub = put_prompt(&store, "hub", "hub text").await;
    let space = put_prompt(&store, "space:myrlet", "space text").await;
    assert_eq!(hub.id, "hub");
    assert_eq!(hub.name, "myrlet");
    assert_eq!(space.id, "space:myrlet");
    assert_eq!(space.name, "myrlet");
    assert_ne!(hub.id, space.id);

    // A second put replaces rather than adding a second row, keeping created_at.
    let replaced = store
        .put_prompt(
            "hub".into(),
            PutPromptRequest {
                text: "hub v2".into(),
            },
            T0 + 10,
        )
        .await
        .unwrap();
    assert_eq!(replaced.created_at_ms, T0);
    assert_eq!(replaced.updated_at_ms, T0 + 10);
    let list = store.list_prompts().await.unwrap();
    assert_eq!(list.prompts.len(), 2);
    let ids: Vec<&str> = list
        .prompts
        .iter()
        .map(|prompt| prompt.id.as_str())
        .collect();
    assert_eq!(ids, ["hub", "space:myrlet"]);
    assert_eq!(store.get_prompt("hub".into()).await.unwrap().text, "hub v2");
}

#[tokio::test]
async fn prompt_list_is_metadata_only_while_reads_keep_the_body() {
    let store = HubStore::open_in_memory().unwrap();
    let body = "Review safely. ✓";
    put_prompt(&store, "hub", body).await;

    let list = store.list_prompts().await.unwrap();
    assert_eq!(list.prompts.len(), 1);
    assert_eq!(list.prompts[0].name, "myrlet");
    assert_eq!(list.prompts[0].byte_length, body.len() as u64);
    assert!(!list.prompts[0].is_default);
    let serialized = serde_json::to_value(&list).unwrap();
    assert!(serialized["prompts"][0].get("text").is_none());

    assert_eq!(store.get_prompt("hub".into()).await.unwrap().text, body);
}

#[tokio::test]
async fn a_fresh_file_seeds_the_editable_hub_default_once() {
    let dir = private_tempdir();
    let path = dir.path().join("hub.sqlite");

    {
        let store = HubStore::open(&path).unwrap();
        let seeded = store.get_prompt("hub".into()).await.unwrap();
        assert_eq!(seeded.text, DEFAULT_HUB_PROMPT);
        assert!(seeded.is_default);
        assert!(
            seeded.created_at_ms > 0,
            "the seed carries a real timestamp"
        );
        assert!(seeded.updated_at_ms >= seeded.created_at_ms);
        let listed = store.list_prompts().await.unwrap();
        assert_eq!(listed.prompts.len(), 1);
        assert!(listed.prompts[0].is_default);
        assert!(listed.prompts[0].created_at_ms > 0);

        let edited = store
            .put_prompt(
                "hub".into(),
                PutPromptRequest {
                    text: "# Custom Hub\n\nKeep this text.\n".into(),
                },
                T0,
            )
            .await
            .unwrap();
        assert!(!edited.is_default);
    }

    {
        let store = HubStore::open(&path).unwrap();
        let preserved = store.get_prompt("hub".into()).await.unwrap();
        assert_eq!(preserved.text, "# Custom Hub\n\nKeep this text.\n");
        assert!(!preserved.is_default);
        store.delete_prompt("hub".into()).await.unwrap();
    }

    {
        let store = HubStore::open(&path).unwrap();
        assert!(matches!(
            store.get_prompt("hub".into()).await.unwrap_err(),
            StoreError::NotFound
        ));
        assert!(store.list_prompts().await.unwrap().prompts.is_empty());
    }
}

#[tokio::test]
async fn a_fresh_default_is_captured_once_and_edits_do_not_rewrite_a_replay() {
    let dir = private_tempdir();
    let store = HubStore::open(&dir.path().join("hub.sqlite")).unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let task_id = submit(&store, "default-context", definition("default")).await;
    let (claimed, _) = store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    assert_eq!(
        claimed.context.hub_prompt.as_deref(),
        Some(DEFAULT_HUB_PROMPT)
    );

    put_prompt(&store, "hub", "# Edited after claim\n").await;
    let (replay, _) = store
        .claim_task(worker, claim(&task_id), T0 + 1)
        .await
        .unwrap();
    assert_eq!(replay.context, claimed.context);
}

#[tokio::test]
async fn delete_removes_the_prompt_and_a_second_delete_is_not_found() {
    let store = HubStore::open_in_memory().unwrap();
    put_prompt(&store, "hub", "text").await;
    let removed = store.delete_prompt("hub".into()).await.unwrap();
    assert_eq!(
        removed,
        DeletePromptResponse {
            id: "hub".into(),
            removed: true,
        }
    );
    assert!(matches!(
        store.get_prompt("hub".into()).await.unwrap_err(),
        StoreError::NotFound
    ));
    assert!(matches!(
        store.delete_prompt("hub".into()).await.unwrap_err(),
        StoreError::NotFound
    ));
}

#[tokio::test]
async fn scoped_prompts_require_an_existing_target_and_a_canonical_id() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;

    for id in ["space:missing", "worker:1111111111110000"] {
        assert!(
            matches!(
                store
                    .put_prompt(id.into(), PutPromptRequest { text: "x".into() }, T0)
                    .await
                    .unwrap_err(),
                StoreError::NotFound
            ),
            "{id}"
        );
    }
    for id in ["", "hub:x", "space:", "workspace:x", "prompt:hub"] {
        assert!(
            matches!(
                store
                    .put_prompt(id.into(), PutPromptRequest { text: "x".into() }, T0)
                    .await
                    .unwrap_err(),
                StoreError::InvalidInput(_)
            ),
            "{id}"
        );
    }
    // An existing Worker accepts its Prompt.
    put_prompt(
        &store,
        &format!("worker:{}", worker.as_str()),
        "worker text",
    )
    .await;
}

#[tokio::test]
async fn claim_captures_the_three_prompts_and_replay_is_immutable() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    create_space(&store, "release-1").await;
    store
        .put_space_grant(
            SpaceId::new("release-1"),
            worker.clone(),
            PutSpaceGrantRequest {
                level: SpaceAccessLevel::Collaborate,
            },
            T0,
        )
        .await
        .unwrap();
    put_prompt(&store, "hub", "hub v1").await;
    put_prompt(&store, "space:release-1", "space v1").await;
    put_prompt(&store, &format!("worker:{}", worker.as_str()), "worker v1").await;

    let mut task = definition("release work");
    task.space_id = SpaceId::new("release-1");
    let task_id = submit(&store, "release-task", task).await;
    let (claimed, _) = store
        .claim_task(worker.clone(), claim(&task_id), T0 + 10)
        .await
        .unwrap();
    assert_eq!(
        claimed.context,
        ClaimContextSnapshot {
            space_id: SpaceId::new("release-1"),
            worker_id: worker.clone(),
            hub_prompt: Some("hub v1".into()),
            space_prompt: Some("space v1".into()),
            worker_prompt: Some("worker v1".into()),
        }
    );

    // Edits after the first claim never change the replayed snapshot.
    put_prompt(&store, "hub", "hub v2").await;
    put_prompt(&store, "space:release-1", "space v2").await;
    put_prompt(&store, &format!("worker:{}", worker.as_str()), "worker v2").await;
    let (replay, _) = store
        .claim_task(worker, claim(&task_id), T0 + 20)
        .await
        .unwrap();
    assert_eq!(replay.context, claimed.context);
    assert_eq!(replay.context.hub_prompt.as_deref(), Some("hub v1"));
}

#[tokio::test]
async fn a_claim_without_prompts_captures_none_for_every_scope() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let task_id = submit(&store, "plain-task", definition("plain")).await;
    let (claimed, _) = store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    assert_eq!(claimed.context.space_id.as_str(), "general");
    assert_eq!(claimed.context.worker_id, worker);
    assert!(claimed.context.hub_prompt.is_none());
    assert!(claimed.context.space_prompt.is_none());
    assert!(claimed.context.worker_prompt.is_none());

    let (replay, _) = store
        .claim_task(worker, claim(&task_id), T0 + 1)
        .await
        .unwrap();
    assert_eq!(replay.context, claimed.context);
}

#[tokio::test]
async fn space_delete_removes_its_prompt_in_the_same_transaction() {
    let store = HubStore::open_in_memory().unwrap();
    create_space(&store, "ops").await;
    put_prompt(&store, "space:ops", "ops text").await;
    assert!(store.get_prompt("space:ops".into()).await.is_ok());

    store
        .remove_space(SpaceId::new("ops"), T0 + 1)
        .await
        .unwrap();
    assert!(matches!(
        store.get_prompt("space:ops".into()).await.unwrap_err(),
        StoreError::NotFound
    ));
    // `general` is protected and keeps its (absent) Prompt untouched.
    assert!(matches!(
        store
            .remove_space(SpaceId::new("general"), T0 + 2)
            .await
            .unwrap_err(),
        StoreError::SpaceProtected
    ));
}

#[tokio::test]
async fn the_exact_budget_commits_and_one_byte_more_does_not() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    let dep = submit(&store, "dependency", definition("dep")).await;
    store
        .claim_task(worker.clone(), claim(&dep), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            dep.clone(),
            protocol::LifecycleReport {
                seq: 1,
                observed_at_ms: T0,
                event: protocol::LifecycleEvent::Finish,
            },
            T0,
        )
        .await
        .unwrap();
    let mut task = definition("budget");
    task.dependencies
        .push(protocol::Dependency::finished(dep.clone()));
    let fixed = serde_json::to_vec(&task).unwrap().len()
        + serde_json::to_vec(&ClaimContextSnapshot {
            space_id: SpaceId::new("general"),
            worker_id: worker.clone(),
            hub_prompt: Some(String::new()),
            space_prompt: Some(String::new()),
            worker_prompt: Some(String::new()),
        })
        .unwrap()
        .len();

    // Spread the exact budget across the three scopes, none exceeding the 64 KiB
    // per-Prompt bound, and leave the Worker scope short so it can grow by one byte.
    let total = MAX_CONTEXT_BYTES - fixed;
    let hub_len = 65_535;
    let space_len = 65_535;
    let worker_len = total - hub_len - space_len;
    assert!(
        worker_len < 65_536,
        "the Worker scope has room to grow by one byte"
    );
    put_prompt(&store, "hub", &"a".repeat(hub_len)).await;
    put_prompt(&store, "space:general", &"a".repeat(space_len)).await;
    put_prompt(
        &store,
        &format!("worker:{}", worker.as_str()),
        &"a".repeat(worker_len),
    )
    .await;

    let ok_task = submit(&store, "exact", task.clone()).await;
    let (claimed, _) = store
        .claim_task(worker.clone(), claim(&ok_task), T0 + 1)
        .await
        .unwrap();
    assert_eq!(
        claimed.context.hub_prompt.as_deref().map(str::len),
        Some(hub_len)
    );

    put_prompt(
        &store,
        &format!("worker:{}", worker.as_str()),
        &"a".repeat(worker_len + 1),
    )
    .await;
    let replay = store
        .claim_task(worker.clone(), claim(&ok_task), T0 + 2)
        .await
        .unwrap()
        .0;
    assert_eq!(claimed.task, task);
    assert_eq!(replay.task, task);
    // Release the first claim so the same Slot is free for the oversize admission check.
    store
        .report_lifecycle(
            worker.clone(),
            ok_task.clone(),
            protocol::LifecycleReport {
                seq: 1,
                observed_at_ms: T0 + 2,
                event: protocol::LifecycleEvent::Finish,
            },
            T0 + 2,
        )
        .await
        .unwrap();
    let over_task = submit(&store, "over", task).await;
    let error = store
        .claim_task(worker, claim(&over_task), T0 + 2)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        StoreError::ContextSnapshotTooLarge { size, limit }
            if size == MAX_CONTEXT_BYTES + 1 && limit == MAX_CONTEXT_BYTES
    ));
    let task = store.get_task(over_task).await.unwrap();
    assert_eq!(
        task.state,
        protocol::TaskState::Execution(TaskStatus::Queued)
    );
    assert_eq!(task.claimed_worker_id, None);
}
