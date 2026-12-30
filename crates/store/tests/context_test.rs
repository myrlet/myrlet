//! Scoped Prompt management, the claim snapshot, and the fixed Context budget.

use protocol::{
    ClaimContextSnapshot, DeletePromptResponse, PutPromptRequest, PutSpaceGrantRequest,
    SpaceAccessLevel, SpaceId, TaskStatus, DEFAULT_HUB_PROMPT, MAX_CONTEXT_BYTES,
};
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::space::create_space;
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
    let too_long = "k".repeat(protocol::MAX_PROMPT_KEY_CHARS + 1);
    for id in [
        "",
        "space",
        "worker",
        "Review",
        "-review",
        "review:x",
        "review/extra",
        too_long.as_str(),
        "hub:x",
        "space:",
        "workspace:x",
        "prompt:hub",
    ] {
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
    put_prompt(&store, "ops", "named ops text").await;
    assert!(store.get_prompt("space:ops".into()).await.is_ok());

    store
        .remove_space(SpaceId::new("ops"), T0 + 1)
        .await
        .unwrap();
    assert!(matches!(
        store.get_prompt("space:ops".into()).await.unwrap_err(),
        StoreError::NotFound
    ));
    assert_eq!(
        store.get_prompt("ops".into()).await.unwrap().text,
        "named ops text",
        "deleting a Space Prompt must not delete a colliding named Prompt"
    );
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
    assert_eq!(task.status, TaskStatus::Queued);
    assert_eq!(task.claimed_worker_id, None);
}

#[tokio::test]
async fn named_prompts_crud_is_independent_and_exact() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;
    create_space(&store, "review").await;

    // A named key is independent of reserved IDs and of resource-named scopes.
    let text = "# Review checklist\n\n- Check tests ✓\n";
    let created = put_prompt(&store, "review", text).await;
    assert_eq!(created.id, "review");
    assert_eq!(created.name, "review");
    assert_eq!(created.text, text);
    assert!(!created.is_default);
    assert_eq!(created.created_at_ms, T0);
    assert_eq!(created.updated_at_ms, T0);

    put_prompt(&store, "hub", "hub text").await;
    put_prompt(&store, "space:review", "space text").await;
    let worker_prompt_id = format!("worker:{}", worker.as_str());
    put_prompt(&store, &worker_prompt_id, "worker text").await;
    put_prompt(&store, "orphan-key", "needs no resource target").await;
    let list = store.list_prompts().await.unwrap();
    let ids: Vec<&str> = list
        .prompts
        .iter()
        .map(|prompt| prompt.id.as_str())
        .collect();
    assert_eq!(ids.len(), 5);
    assert_eq!(&ids[..4], ["hub", "orphan-key", "review", "space:review"]);
    assert_eq!(ids[4], worker_prompt_id.as_str());
    let summary = list
        .prompts
        .iter()
        .find(|prompt| prompt.id == "review")
        .unwrap();
    assert_eq!(summary.name, "review");
    assert_eq!(summary.byte_length, text.len() as u64);
    assert!(!summary.is_default);
    let serialized = serde_json::to_value(&list).unwrap();
    let review = serialized["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|prompt| prompt["id"] == "review")
        .unwrap();
    assert!(review.get("text").is_none());

    // A replace keeps created_at, updates updated_at, and preserves the exact text.
    let replaced = store
        .put_prompt(
            "review".into(),
            PutPromptRequest {
                text: "# Review v2\n".into(),
            },
            T0 + 25,
        )
        .await
        .unwrap();
    assert_eq!(replaced.created_at_ms, T0);
    assert_eq!(replaced.updated_at_ms, T0 + 25);
    assert_eq!(
        store.get_prompt("review".into()).await.unwrap().text,
        "# Review v2\n"
    );

    // Invalid keys and invalid text leave the stored value untouched.
    let long_key = "k".repeat(protocol::MAX_PROMPT_KEY_CHARS + 1);
    for invalid in [
        "",
        "space",
        "worker",
        "Review",
        "-review",
        "review:x",
        "space:",
        "worker:not-a-worker",
        long_key.as_str(),
    ] {
        assert!(
            matches!(
                store
                    .put_prompt(invalid.into(), PutPromptRequest { text: "x".into() }, T0)
                    .await
                    .unwrap_err(),
                StoreError::InvalidInput(_)
            ),
            "{invalid:?}"
        );
    }
    for text in [
        "   ".to_string(),
        "bad\0text".to_string(),
        "a".repeat(65_537),
    ] {
        assert!(matches!(
            store
                .put_prompt("review".into(), PutPromptRequest { text }, T0 + 30)
                .await
                .unwrap_err(),
            StoreError::InvalidInput(_)
        ));
    }
    assert_eq!(
        store.get_prompt("review".into()).await.unwrap().text,
        "# Review v2\n"
    );

    let removed = store.delete_prompt("review".into()).await.unwrap();
    assert_eq!(
        removed,
        DeletePromptResponse {
            id: "review".into(),
            removed: true,
        }
    );
    assert!(matches!(
        store.get_prompt("review".into()).await.unwrap_err(),
        StoreError::NotFound
    ));
    assert!(matches!(
        store.delete_prompt("review".into()).await.unwrap_err(),
        StoreError::NotFound
    ));
}

#[tokio::test]
async fn named_prompt_key_and_text_bounds_are_exact_and_all_verbs_validate_ids() {
    let store = HubStore::open_in_memory().unwrap();
    let max_key = "k".repeat(protocol::MAX_PROMPT_KEY_CHARS);
    let exact_text = "é".repeat(protocol::MAX_PROMPT_TEXT_BYTES / "é".len());
    assert_eq!(exact_text.len(), protocol::MAX_PROMPT_TEXT_BYTES);

    let created = put_prompt(&store, &max_key, &exact_text).await;
    assert_eq!(created.id, max_key);
    assert_eq!(created.name, max_key);
    assert_eq!(created.text.len(), protocol::MAX_PROMPT_TEXT_BYTES);
    assert!(!created.is_default);
    let list = store.list_prompts().await.unwrap();
    assert_eq!(list.prompts.len(), 1);
    assert_eq!(list.prompts[0].id, max_key);
    assert_eq!(
        list.prompts[0].byte_length,
        protocol::MAX_PROMPT_TEXT_BYTES as u64
    );

    let oversized = format!("{exact_text}a");
    assert!(matches!(
        store
            .put_prompt(
                max_key.clone(),
                PutPromptRequest { text: oversized },
                T0 + 1
            )
            .await
            .unwrap_err(),
        StoreError::InvalidInput(_)
    ));
    assert_eq!(
        store.get_prompt(max_key.clone()).await.unwrap().text,
        exact_text
    );

    let too_long_key = format!("{max_key}k");
    for invalid in [
        too_long_key.as_str(),
        "space",
        "worker",
        ".review",
        "review/x",
        "review:extra",
        "space:",
    ] {
        assert!(
            matches!(
                store
                    .put_prompt(
                        invalid.into(),
                        PutPromptRequest { text: "x".into() },
                        T0 + 2
                    )
                    .await
                    .unwrap_err(),
                StoreError::InvalidInput(_)
            ),
            "put {invalid:?}"
        );
        assert!(
            matches!(
                store.get_prompt(invalid.into()).await.unwrap_err(),
                StoreError::InvalidInput(_)
            ),
            "get {invalid:?}"
        );
        assert!(
            matches!(
                store.delete_prompt(invalid.into()).await.unwrap_err(),
                StoreError::InvalidInput(_)
            ),
            "delete {invalid:?}"
        );
    }
    assert_eq!(store.list_prompts().await.unwrap().prompts, list.prompts);
}

#[tokio::test]
async fn named_prompts_never_enter_claims_and_explicit_use_stays_immutable() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker, _credential) = enrolled(&store).await;

    let named_text = "EXPLICIT NAMED PROMPT MARKER";
    put_prompt(&store, "review", named_text).await;
    put_prompt(&store, "hub", "hub only").await;

    // An unrelated Task does not capture any named Prompt, and editing or deleting the
    // named Prompt never changes the committed snapshot or its replay.
    let unrelated = submit(&store, "unrelated", definition("unrelated")).await;
    let (claimed, _) = store
        .claim_task(worker.clone(), claim(&unrelated), T0 + 10)
        .await
        .unwrap();
    assert_eq!(claimed.context.hub_prompt.as_deref(), Some("hub only"));
    assert!(claimed.context.space_prompt.is_none());
    assert!(claimed.context.worker_prompt.is_none());
    let snapshot_json = serde_json::to_string(&claimed.context).unwrap();
    assert!(!snapshot_json.contains(named_text), "{snapshot_json}");
    let rendered = protocol::TaskContext::new(
        unrelated.clone(),
        &claimed.context,
        claimed.task.clone(),
        protocol::TaskRuntimeFacts::new("/tasks/unrelated".into(), Some(1)),
    )
    .to_markdown();
    assert!(!rendered.contains(named_text), "{rendered}");

    put_prompt(&store, "review", "EDITED AFTER CLAIM").await;
    let (replay, _) = store
        .claim_task(worker.clone(), claim(&unrelated), T0 + 20)
        .await
        .unwrap();
    assert_eq!(replay.context, claimed.context);
    assert_eq!(replay.task, claimed.task);
    store.delete_prompt("review".into()).await.unwrap();
    let (replay_after_delete, _) = store
        .claim_task(worker.clone(), claim(&unrelated), T0 + 30)
        .await
        .unwrap();
    assert_eq!(replay_after_delete.context, claimed.context);
    store
        .report_lifecycle(
            worker.clone(),
            unrelated.clone(),
            protocol::LifecycleReport {
                seq: 1,
                observed_at_ms: T0 + 35,
                event: protocol::LifecycleEvent::Finish,
            },
            T0 + 35,
        )
        .await
        .unwrap();

    // Explicit use reads the named value first, then includes that text in the Task
    // definition. Later edits to the named Prompt do not rewrite the submitted input.
    put_prompt(&store, "review", named_text).await;
    let explicit_text = store.get_prompt("review".into()).await.unwrap().text;
    let mut explicit = definition("explicit");
    explicit.prompt = explicit_text.clone();
    let explicit_id = submit(&store, "explicit", explicit).await;
    let (explicit_claim, _) = store
        .claim_task(worker.clone(), claim(&explicit_id), T0 + 40)
        .await
        .unwrap();
    assert_eq!(explicit_claim.task.prompt, explicit_text);
    assert_eq!(
        explicit_claim.context.hub_prompt.as_deref(),
        Some("hub only")
    );
    assert!(explicit_claim.context.space_prompt.is_none());
    assert!(explicit_claim.context.worker_prompt.is_none());
    let rendered = protocol::TaskContext::new(
        explicit_id.clone(),
        &explicit_claim.context,
        explicit_claim.task.clone(),
        protocol::TaskRuntimeFacts::new("/tasks/explicit".into(), Some(1)),
    )
    .to_markdown();
    assert!(rendered.contains(explicit_text.as_str()));
    assert!(rendered.contains("# Hub\n\nhub only\n"));
    assert!(rendered.contains("_No Space Prompt is set for space:general._"));

    put_prompt(&store, "review", "CHANGED AFTER EXPLICIT SUBMIT").await;
    let (explicit_replay, _) = store
        .claim_task(worker, claim(&explicit_id), T0 + 50)
        .await
        .unwrap();
    assert_eq!(explicit_replay.task, explicit_claim.task);
    assert_eq!(explicit_replay.context, explicit_claim.context);
}

#[tokio::test]
async fn named_prompt_retries_keep_one_row_and_preserve_scoped_collision() {
    let store = HubStore::open_in_memory().unwrap();
    create_space(&store, "review").await;
    let text = "Named prompt retry text.";
    let created = put_prompt(&store, "review", text).await;
    let scoped = put_prompt(&store, "space:review", "Scoped review prompt.").await;

    // A retried same-payload PUT after a lost response keeps one row and exact text,
    // preserves created_at, and advances updated_at under the current upsert contract.
    let retried = store
        .put_prompt(
            "review".into(),
            PutPromptRequest { text: text.into() },
            T0 + 50,
        )
        .await
        .unwrap();
    assert_eq!(retried.id, "review");
    assert_eq!(retried.text, text);
    assert_eq!(retried.created_at_ms, created.created_at_ms);
    assert_eq!(retried.updated_at_ms, T0 + 50);
    let list = store.list_prompts().await.unwrap();
    assert_eq!(
        list.prompts
            .iter()
            .filter(|prompt| prompt.id == "review")
            .count(),
        1
    );
    assert_eq!(store.get_prompt("review".into()).await.unwrap().text, text);
    assert_eq!(
        store.get_prompt("space:review".into()).await.unwrap().text,
        "Scoped review prompt."
    );

    // A retry after a successful DELETE returns NotFound and never removes the colliding
    // scoped Prompt.
    assert!(store.delete_prompt("review".into()).await.unwrap().removed);
    assert!(matches!(
        store.delete_prompt("review".into()).await.unwrap_err(),
        StoreError::NotFound
    ));
    let retained = store.get_prompt("space:review".into()).await.unwrap();
    assert_eq!(retained.id, scoped.id);
    assert_eq!(retained.text, scoped.text);
    assert_eq!(retained.created_at_ms, scoped.created_at_ms);
}
