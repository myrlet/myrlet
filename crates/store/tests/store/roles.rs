//! Role (Task Blueprint) CRUD, submit-time resolution, and readable Task handles.

use crate::support::*;

use protocol::{
    CancelTaskRequest, ExecutorKind, PutPromptRequest, PutRoleRequest, RoleName,
    UpdateScheduleRequest,
};

fn role_request(raw: serde_json::Value) -> PutRoleRequest {
    serde_json::from_value(raw).unwrap()
}

async fn create_reviews_space(store: &HubStore) {
    store
        .create_space(
            protocol::CreateSpaceRequest {
                id: protocol::SpaceId::new("reviews"),
                name: "Reviews".into(),
            },
            T0,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn role_crud_validates_references_and_preserves_creation_time() {
    let store = HubStore::open_in_memory().unwrap();
    store
        .put_prompt(
            "review".into(),
            PutPromptRequest {
                text: "# Review\n\nCheck every edge.".into(),
            },
            T0,
        )
        .await
        .unwrap();
    create_reviews_space(&store).await;
    let name = RoleName::new("reviewer").unwrap();
    let created = store
        .put_role(
            name.clone(),
            role_request(serde_json::json!({
                "description": "Reviews changes",
                "promptKey": "review",
                "spaceId": "reviews",
                "tags": ["review-team"],
                "routing": {"preferredExecutorKind": "codex"},
                "execution": {"completionPolicy": "manual", "timeoutSeconds": 900}
            })),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(created.name, name);
    assert_eq!(created.description, "Reviews changes");
    assert_eq!(created.prompt_key.as_deref(), Some("review"));
    assert_eq!(created.space_id.as_ref().unwrap().as_str(), "reviews");
    assert_eq!(created.tags, vec!["review-team"]);
    assert_eq!(created.created_at_ms, T0);
    assert_eq!(created.updated_at_ms, T0);

    let replaced = store
        .put_role(
            name.clone(),
            role_request(serde_json::json!({
                "description": "Reviews everything",
                "tags": ["updated"]
            })),
            T0 + 10,
        )
        .await
        .unwrap();
    assert_eq!(replaced.created_at_ms, T0);
    assert_eq!(replaced.updated_at_ms, T0 + 10);
    assert_eq!(replaced.description, "Reviews everything");
    assert!(replaced.prompt_key.is_none());
    let listed = store.list_roles().await.unwrap();
    assert_eq!(listed.roles.len(), 1);
    assert_eq!(listed.roles[0].name, name);
    assert_eq!(store.get_role(name.clone()).await.unwrap(), replaced);

    let missing_prompt = store
        .put_role(
            RoleName::new("missing-prompt").unwrap(),
            role_request(serde_json::json!({"promptKey": "absent"})),
            T0,
        )
        .await
        .unwrap_err();
    assert!(matches!(missing_prompt, StoreError::InvalidInput(_)));
    let too_long_key = "k".repeat(protocol::MAX_PROMPT_KEY_CHARS + 1);
    for key in [
        "Review",
        ".review",
        "review/x",
        "review:extra",
        "hub",
        "space",
        "worker",
        too_long_key.as_str(),
    ] {
        let invalid_prompt = store
            .put_role(
                RoleName::new("invalid-prompt").unwrap(),
                role_request(serde_json::json!({"promptKey": key})),
                T0,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(invalid_prompt, StoreError::InvalidInput(_)),
            "{key:?}: {invalid_prompt}"
        );
        assert!(matches!(
            store
                .get_role(RoleName::new("invalid-prompt").unwrap())
                .await,
            Err(StoreError::NotFound)
        ));
    }
    let missing_space = store
        .put_role(
            RoleName::new("missing-space").unwrap(),
            role_request(serde_json::json!({"spaceId": "absent"})),
            T0,
        )
        .await
        .unwrap_err();
    assert!(matches!(missing_space, StoreError::InvalidInput(_)));

    let removed = store.delete_role(name.clone()).await.unwrap();
    assert_eq!(removed.name, name);
    assert!(removed.removed);
    assert!(matches!(
        store.get_role(name).await,
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        store.delete_role(RoleName::new("reviewer").unwrap()).await,
        Err(StoreError::NotFound)
    ));
}

#[tokio::test]
async fn submit_resolves_role_defaults_into_an_immutable_task_snapshot() {
    let store = HubStore::open_in_memory().unwrap();
    create_reviews_space(&store).await;
    store
        .put_prompt(
            "review".into(),
            PutPromptRequest {
                text: "NAMED REVIEW INSTRUCTIONS".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let role_name = RoleName::new("reviewer").unwrap();
    store
        .put_role(
            role_name.clone(),
            role_request(serde_json::json!({
                "description": "Reviews changes",
                "promptKey": "review",
                "spaceId": "reviews",
                "tags": ["review-team"],
                "routing": {"preferredExecutorKind": "codex"},
                "execution": {
                    "preferredModel": "model-1",
                    "timeoutSeconds": 900,
                    "completionPolicy": "manual",
                    "parameters": {"checklist": "strict"}
                }
            })),
            T0,
        )
        .await
        .unwrap();
    let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Review the change",
        "prompt": "TASK SPECIFIC BODY",
        "tags": ["task-tag"],
        "role": "reviewer",
        "handle": "review-a"
    }))
    .unwrap();
    let record = store
        .create_task("role-submit".into(), definition, Coordinator::admin(), T0)
        .await
        .unwrap()
        .0
        .status;
    assert_eq!(record, TaskStatus::Queued);
    let task = store.list_tasks(list_limit(1)).await.unwrap().tasks;
    assert_eq!(task.len(), 1);
    let record = store.get_task(task[0].id.clone()).await.unwrap();
    assert_eq!(record.task.space_id.as_str(), "reviews");
    assert_eq!(
        record.task.prompt,
        "NAMED REVIEW INSTRUCTIONS\n\nTASK SPECIFIC BODY"
    );
    assert_eq!(
        record.task.tags,
        vec![
            "task-tag".to_string(),
            "review-team".to_string(),
            "role:reviewer".to_string(),
        ]
    );
    assert_eq!(
        record.task.routing.preferred_executor_kind,
        Some(ExecutorKind::Codex)
    );
    assert_eq!(
        record.task.execution.preferred_model.as_deref(),
        Some("model-1")
    );
    assert_eq!(record.task.execution.timeout_seconds, Some(900));
    assert_eq!(
        record.task.execution.completion_policy,
        protocol::CompletionPolicy::Manual
    );
    assert_eq!(
        record.task.execution.parameters.get("checklist"),
        Some(&serde_json::json!("strict"))
    );
    assert_eq!(record.task.handle.as_ref().unwrap().as_str(), "review-a");
    assert_eq!(record.task.role.as_ref().unwrap(), &role_name);

    // Editing or deleting the Role never changes the already-created Task.
    store
        .put_role(
            role_name.clone(),
            role_request(serde_json::json!({"description": "Edited", "promptKey": "review"})),
            T0 + 1,
        )
        .await
        .unwrap();
    assert_eq!(
        store.get_task(record.id.clone()).await.unwrap().task,
        record.task
    );
    store.delete_role(role_name.clone()).await.unwrap();
    assert_eq!(
        store.get_task(record.id.clone()).await.unwrap().task,
        record.task
    );

    // A new submit after Role deletion fails with invalid input.
    let missing_role: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Second review",
        "prompt": "body",
        "role": "reviewer"
    }))
    .unwrap();
    let error = store
        .create_task(
            "role-missing".into(),
            missing_role,
            Coordinator::admin(),
            T0 + 2,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)));
}

#[tokio::test]
async fn explicit_submit_fields_override_role_defaults() {
    let store = HubStore::open_in_memory().unwrap();
    create_reviews_space(&store).await;
    store
        .put_role(
            RoleName::new("reviewer").unwrap(),
            role_request(serde_json::json!({
                "spaceId": "reviews",
                "tags": ["role-tag"],
                "routing": {"requiredCapabilities": ["docker"]},
                "execution": {"completionPolicy": "manual", "timeoutSeconds": 900}
            })),
            T0,
        )
        .await
        .unwrap();
    let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Explicit",
        "prompt": "body",
        "spaceId": "general",
        "routing": {"requiredCapabilities": []},
        "execution": {"completionPolicy": "auto", "timeoutSeconds": 5},
        "role": "reviewer"
    }))
    .unwrap();
    let record = store
        .create_task(
            "explicit-role-submit".into(),
            definition,
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap()
        .0;
    let task = store.get_task(record.id).await.unwrap().task;
    assert_eq!(task.space_id.as_str(), "general");
    assert!(task.routing.required_capabilities.is_empty());
    assert_eq!(
        task.execution.completion_policy,
        protocol::CompletionPolicy::Auto
    );
    assert_eq!(task.execution.timeout_seconds, Some(5));
    assert!(task.tags.contains(&"role:reviewer".to_string()));
}

#[tokio::test]
async fn role_prompt_composes_or_stands_alone() {
    let store = HubStore::open_in_memory().unwrap();
    store
        .create_space(
            protocol::CreateSpaceRequest {
                id: protocol::SpaceId::new("review"),
                name: "Review".into(),
            },
            T0,
        )
        .await
        .unwrap();
    store
        .put_prompt(
            "review".into(),
            PutPromptRequest {
                text: "ROLE PROMPT".into(),
            },
            T0,
        )
        .await
        .unwrap();
    store
        .put_prompt(
            "space:review".into(),
            PutPromptRequest {
                text: "SCOPED REVIEW".into(),
            },
            T0,
        )
        .await
        .unwrap();
    store
        .put_role(
            RoleName::new("reviewer").unwrap(),
            role_request(serde_json::json!({
                "promptKey": "review",
                "spaceId": "review"
            })),
            T0,
        )
        .await
        .unwrap();

    let composed: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Composed prompt",
        "prompt": "TASK BODY",
        "role": "reviewer"
    }))
    .unwrap();
    let composed = submit(&store, "composed-prompt", composed).await;
    assert_eq!(composed.task.space_id.as_str(), "review");
    assert_eq!(composed.task.prompt, "ROLE PROMPT\n\nTASK BODY");

    let blank: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Blank prompt",
        "prompt": "  \n\t ",
        "role": "reviewer"
    }))
    .unwrap();
    assert_eq!(
        submit(&store, "blank-prompt", blank).await.task.prompt,
        "ROLE PROMPT",
        "a blank Task prompt leaves only the Role's Named Prompt"
    );

    store
        .put_prompt(
            "review".into(),
            PutPromptRequest {
                text: "ROLE PROMPT V2".into(),
            },
            T0 + 1,
        )
        .await
        .unwrap();
    let renewed: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Renewed prompt",
        "prompt": "TASK BODY",
        "role": "reviewer"
    }))
    .unwrap();
    assert_eq!(
        submit(&store, "renewed-prompt", renewed).await.task.prompt,
        "ROLE PROMPT V2\n\nTASK BODY"
    );
    assert_eq!(
        store.get_task(composed.id).await.unwrap().task.prompt,
        "ROLE PROMPT\n\nTASK BODY",
        "editing the Named Prompt must not rewrite an existing Task snapshot"
    );

    store
        .put_prompt(
            "audit".into(),
            PutPromptRequest {
                text: "AUDIT PROMPT".into(),
            },
            T0 + 2,
        )
        .await
        .unwrap();
    store
        .put_role(
            RoleName::new("reviewer").unwrap(),
            role_request(serde_json::json!({
                "promptKey": "audit",
                "spaceId": "review"
            })),
            T0 + 2,
        )
        .await
        .unwrap();
    let relinked: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Relinked prompt",
        "prompt": "TASK BODY",
        "role": "reviewer"
    }))
    .unwrap();
    assert_eq!(
        submit(&store, "relinked-prompt", relinked)
            .await
            .task
            .prompt,
        "AUDIT PROMPT\n\nTASK BODY"
    );

    store
        .put_role(
            RoleName::new("plain").unwrap(),
            role_request(serde_json::json!({})),
            T0,
        )
        .await
        .unwrap();
    let plain: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Plain Role",
        "prompt": "UNCHANGED BODY",
        "role": "plain"
    }))
    .unwrap();
    assert_eq!(
        submit(&store, "plain-role-prompt", plain).await.task.prompt,
        "UNCHANGED BODY",
        "a Role without promptKey does not change the Task prompt"
    );
}

#[tokio::test]
async fn role_named_prompt_composition_enforces_the_task_prompt_bound() {
    let store = HubStore::open_in_memory().unwrap();
    let full_prompt = "a".repeat(protocol::MAX_PROMPT_TEXT_BYTES);
    store
        .put_prompt(
            "review".into(),
            PutPromptRequest {
                text: full_prompt.clone(),
            },
            T0,
        )
        .await
        .unwrap();
    store
        .put_role(
            RoleName::new("reviewer").unwrap(),
            role_request(serde_json::json!({"promptKey": "review"})),
            T0,
        )
        .await
        .unwrap();

    let oversized: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Oversized composition",
        "prompt": "x",
        "role": "reviewer"
    }))
    .unwrap();
    let error = store
        .create_task(
            "oversized-role-prompt".into(),
            oversized,
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error}");
    assert_eq!(
        store.list_tasks(list_limit(10)).await.unwrap().total_tasks,
        0,
        "the rejected composition must not create a Task"
    );

    let blank: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Exact composition",
        "prompt": " \n\t ",
        "role": "reviewer"
    }))
    .unwrap();
    assert_eq!(
        submit(&store, "exact-role-prompt", blank).await.task.prompt,
        full_prompt
    );
}

#[tokio::test]
async fn role_defaults_respect_explicit_nulls_and_deduplicate_tags() {
    let store = HubStore::open_in_memory().unwrap();
    store
        .add_capability(
            protocol::CreateCapabilityRequest {
                name: "engineering".into(),
                description: "Engineering work".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let role_name = RoleName::new("reviewer").unwrap();
    store
        .put_role(
            role_name.clone(),
            role_request(serde_json::json!({
                "tags": ["shared", "role:reviewer"],
                "routing": {
                    "requiredCapabilities": ["engineering"],
                    "preferredWorkerId": "ABCDEFGHJKMNPQRT",
                    "preferredExecutorKind": "codex",
                    "preferredExecutorName": "codex-fast"
                },
                "execution": {
                    "preferredModel": "model-role",
                    "timeoutSeconds": 900,
                    "completionPolicy": "manual",
                    "parameters": {"checklist": "strict"}
                }
            })),
            T0,
        )
        .await
        .unwrap();

    let inherited: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Inherited",
        "prompt": "BODY",
        "tags": ["shared", "task-only"],
        "role": "reviewer"
    }))
    .unwrap();
    let inherited = submit(&store, "inherit-all-role-defaults", inherited)
        .await
        .task;
    assert_eq!(
        inherited.routing.required_capabilities,
        vec!["engineering".to_string()]
    );
    assert_eq!(
        inherited
            .routing
            .preferred_worker_id
            .as_ref()
            .map(protocol::WorkerId::as_str),
        Some("ABCDEFGHJKMNPQRT")
    );
    assert_eq!(
        inherited.routing.preferred_executor_kind,
        Some(ExecutorKind::Codex)
    );
    assert_eq!(
        inherited.routing.preferred_executor_name.as_deref(),
        Some("codex-fast")
    );
    assert_eq!(
        inherited.execution.preferred_model.as_deref(),
        Some("model-role")
    );
    assert_eq!(inherited.execution.timeout_seconds, Some(900));
    assert_eq!(
        inherited.execution.completion_policy,
        protocol::CompletionPolicy::Manual
    );
    assert_eq!(
        inherited.execution.parameters.get("checklist"),
        Some(&serde_json::json!("strict"))
    );
    assert_eq!(
        inherited.tags,
        vec![
            "shared".to_string(),
            "task-only".to_string(),
            "role:reviewer".to_string(),
        ],
        "Role tags merge once without duplicating Task or automatic role tags"
    );

    let explicit: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Explicit",
        "prompt": "BODY",
        "role": "reviewer",
        "routing": {
            "requiredCapabilities": [],
            "preferredWorkerId": null,
            "preferredExecutorKind": null,
            "preferredExecutorName": null
        },
        "execution": {
            "preferredModel": null,
            "timeoutSeconds": null,
            "completionPolicy": "auto",
            "parameters": {}
        }
    }))
    .unwrap();
    let explicit = submit(&store, "override-role-defaults", explicit)
        .await
        .task;
    assert!(explicit.routing.required_capabilities.is_empty());
    assert!(explicit.routing.preferred_worker_id.is_none());
    assert!(explicit.routing.preferred_executor_kind.is_none());
    assert!(explicit.routing.preferred_executor_name.is_none());
    assert!(explicit.execution.preferred_model.is_none());
    assert!(explicit.execution.timeout_seconds.is_none());
    assert_eq!(
        explicit.execution.completion_policy,
        protocol::CompletionPolicy::Auto
    );
    assert!(explicit.execution.parameters.is_empty());
    assert_eq!(
        explicit.tags,
        vec!["shared".to_string(), "role:reviewer".to_string()],
        "explicit routing/execution overrides do not suppress merged Role tags"
    );
}

#[tokio::test]
async fn deleting_referenced_named_prompt_blocks_role_submission_until_recreated() {
    let store = HubStore::open_in_memory().unwrap();
    store
        .put_prompt(
            "review".into(),
            PutPromptRequest {
                text: "OLD INSTRUCTIONS".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let role_name = RoleName::new("reviewer").unwrap();
    let created = store
        .put_role(
            role_name.clone(),
            role_request(serde_json::json!({
                "description": "Original",
                "promptKey": "review"
            })),
            T0,
        )
        .await
        .unwrap();

    let original: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Original",
        "prompt": "BODY",
        "role": "reviewer"
    }))
    .unwrap();
    let original = submit(&store, "before-prompt-delete", original).await;
    assert_eq!(original.task.prompt, "OLD INSTRUCTIONS\n\nBODY");

    store.delete_prompt("review".into()).await.unwrap();
    assert_eq!(store.get_role(role_name.clone()).await.unwrap(), created);

    let blocked: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Blocked",
        "prompt": "BODY",
        "role": "reviewer"
    }))
    .unwrap();
    let error = store
        .create_task(
            "after-prompt-delete".into(),
            blocked,
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error}");

    let failed_update = store
        .put_role(
            role_name.clone(),
            role_request(serde_json::json!({
                "description": "Should not apply",
                "promptKey": "review"
            })),
            T0 + 2,
        )
        .await
        .unwrap_err();
    assert!(matches!(failed_update, StoreError::InvalidInput(_)));
    assert_eq!(
        store.get_role(role_name.clone()).await.unwrap(),
        created,
        "a failed update leaves the stored Role unchanged"
    );

    store
        .put_prompt(
            "review".into(),
            PutPromptRequest {
                text: "NEW INSTRUCTIONS".into(),
            },
            T0 + 3,
        )
        .await
        .unwrap();
    let restored: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Restored",
        "prompt": "BODY",
        "role": "reviewer"
    }))
    .unwrap();
    assert_eq!(
        submit(&store, "after-prompt-recreate", restored)
            .await
            .task
            .prompt,
        "NEW INSTRUCTIONS\n\nBODY"
    );

    store.delete_role(role_name).await.unwrap();
    assert_eq!(
        store.get_prompt("review".into()).await.unwrap().text,
        "NEW INSTRUCTIONS",
        "deleting a Role never deletes its independent Named Prompt"
    );
    assert_eq!(
        store.get_task(original.id).await.unwrap().task,
        original.task,
        "prompt and Role deletion never mutate an existing Task snapshot"
    );
}

#[tokio::test]
async fn role_is_rejected_for_draft_and_schedule_capture() {
    let store = HubStore::open_in_memory().unwrap();
    store
        .put_role(
            RoleName::new("reviewer").unwrap(),
            role_request(serde_json::json!({})),
            T0,
        )
        .await
        .unwrap();
    let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Role-backed",
        "prompt": "BODY",
        "role": "reviewer"
    }))
    .unwrap();

    let draft_error = store
        .create_draft(
            "role-draft".into(),
            definition.clone(),
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(draft_error, StoreError::InvalidInput(_)),
        "{draft_error}"
    );

    let schedule: protocol::CreateScheduleRequest = serde_json::from_value(serde_json::json!({
        "name": "Role-backed schedule",
        "definition": definition,
        "nextTriggerAtMs": T0 + 60_000
    }))
    .unwrap();
    let schedule_error = store
        .create_schedule("role-schedule".into(), schedule, Coordinator::admin(), T0)
        .await
        .unwrap_err();
    assert!(
        matches!(schedule_error, StoreError::InvalidInput(_)),
        "{schedule_error}"
    );

    assert_eq!(
        store.list_tasks(list_limit(10)).await.unwrap().total_tasks,
        0
    );
    assert!(store
        .list_schedules(Coordinator::admin())
        .await
        .unwrap()
        .schedules
        .is_empty());

    let valid = store
        .create_schedule(
            "valid-schedule".into(),
            serde_json::from_value(serde_json::json!({
                "name": "Valid schedule",
                "definition": { "title": "Scheduled", "prompt": "BODY" },
                "nextTriggerAtMs": T0 + 60_000
            }))
            .unwrap(),
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap()
        .0;
    let update_error = store
        .update_schedule(
            "role-schedule-update".into(),
            valid.id.clone(),
            UpdateScheduleRequest {
                definition: Some(definition),
                ..Default::default()
            },
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(update_error, StoreError::InvalidInput(_)),
        "{update_error}"
    );
    assert_eq!(
        store
            .get_schedule(valid.id.clone(), Coordinator::admin())
            .await
            .unwrap(),
        valid
    );
}

#[tokio::test]
async fn readable_handles_are_unique_per_space_until_terminal() {
    let store = HubStore::open_in_memory().unwrap();
    let ops = {
        store
            .create_space(
                protocol::CreateSpaceRequest {
                    id: protocol::SpaceId::new("ops"),
                    name: "Ops".into(),
                },
                T0,
            )
            .await
            .unwrap();
        protocol::SpaceId::new("ops")
    };
    let first: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "First",
        "prompt": "p",
        "handle": "review-a"
    }))
    .unwrap();
    let first = store
        .create_task("handle-one".into(), first, Coordinator::admin(), T0)
        .await
        .unwrap()
        .0;
    let duplicate: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Duplicate",
        "prompt": "p",
        "handle": "review-a"
    }))
    .unwrap();
    let error = store
        .create_task("handle-dup".into(), duplicate, Coordinator::admin(), T0)
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)));

    // Same handle in another Space is independent.
    let mut other_space: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Other space",
        "prompt": "p",
        "spaceId": "ops",
        "handle": "review-a"
    }))
    .unwrap();
    other_space.tags.push("ops".into());
    let other = store
        .create_task("handle-ops".into(), other_space, Coordinator::admin(), T0)
        .await
        .unwrap()
        .0;
    assert_eq!(other.status, TaskStatus::Queued);

    // Cancellation frees the handle for reuse in the same Space.
    store
        .cancel_task(
            "cancel-first".into(),
            first.id.clone(),
            CancelTaskRequest { reason: None },
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    let reused: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Reused",
        "prompt": "p",
        "handle": "review-a"
    }))
    .unwrap();
    let reused = store
        .create_task("handle-reused".into(), reused, Coordinator::admin(), T0 + 2)
        .await
        .unwrap()
        .0;
    assert_eq!(reused.status, TaskStatus::Queued);
    let _ = ops;
}

#[tokio::test]
async fn role_name_and_tag_bounds_stay_submittable() {
    let store = HubStore::open_in_memory().unwrap();
    let max_name = "a".repeat(protocol::MAX_ROLE_NAME_CHARS);
    let max_role = RoleName::new(&max_name).unwrap();
    store
        .put_role(max_role.clone(), role_request(serde_json::json!({})), T0)
        .await
        .unwrap();
    let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Max role",
        "prompt": "p",
        "role": max_name.clone()
    }))
    .unwrap();
    let receipt = store
        .create_task("max-role".into(), definition, Coordinator::admin(), T0)
        .await
        .unwrap()
        .0;
    let task = store.get_task(receipt.id).await.unwrap().task;
    assert!(task.tags.contains(&format!("role:{max_name}")));
    assert!(task
        .tags
        .iter()
        .all(|tag| tag.chars().count() <= protocol::MAX_TAG_CHARS));

    let mut tags: Vec<String> = (0..protocol::MAX_TAGS)
        .map(|index| format!("tag-{index}"))
        .collect();
    let too_many = store
        .put_role(
            RoleName::new("too-many").unwrap(),
            role_request(serde_json::json!({"tags": tags})),
            T0,
        )
        .await
        .unwrap_err();
    assert!(matches!(too_many, StoreError::InvalidInput(_)));

    tags.pop();
    tags.push("role:too-many".to_string());
    store
        .put_role(
            RoleName::new("too-many").unwrap(),
            role_request(serde_json::json!({"tags": tags})),
            T0,
        )
        .await
        .unwrap();
    let definition: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Full tag budget",
        "prompt": "p",
        "role": "too-many"
    }))
    .unwrap();
    let receipt = store
        .create_task("full-tags".into(), definition, Coordinator::admin(), T0)
        .await
        .unwrap()
        .0;
    let task = store.get_task(receipt.id).await.unwrap().task;
    assert_eq!(task.tags.len(), protocol::MAX_TAGS);
    assert!(task.tags.contains(&"role:too-many".to_string()));
}

#[tokio::test]
async fn role_priority_default_applies_unless_the_submit_sets_one() {
    let store = HubStore::open_in_memory().unwrap();
    let name = RoleName::new("urgent-dev").unwrap();
    let stored = store
        .put_role(
            name.clone(),
            role_request(serde_json::json!({"priority": "high"})),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(stored.priority, protocol::TaskPriority::High);
    let plain = store
        .put_role(
            RoleName::new("plain").unwrap(),
            role_request(serde_json::json!({})),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(plain.priority, protocol::TaskPriority::Normal);

    let inherited: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Inherited priority",
        "prompt": "body",
        "role": "urgent-dev"
    }))
    .unwrap();
    let inherited = store
        .create_task("role-priority".into(), inherited, Coordinator::admin(), T0)
        .await
        .unwrap()
        .0;
    let task = store.get_task(inherited.id.clone()).await.unwrap();
    assert_eq!(task.task.priority, protocol::TaskPriority::High);
    let summary = store
        .list_tasks(list_limit(10))
        .await
        .unwrap()
        .tasks
        .into_iter()
        .find(|summary| summary.id == inherited.id)
        .unwrap();
    assert_eq!(summary.priority, protocol::TaskPriority::High);

    // An explicitly submitted priority wins over the Role default.
    let explicit: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Explicit priority",
        "prompt": "body",
        "role": "urgent-dev",
        "priority": "low"
    }))
    .unwrap();
    let explicit = store
        .create_task(
            "role-priority-explicit".into(),
            explicit,
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap()
        .0;
    assert_eq!(
        store.get_task(explicit.id).await.unwrap().task.priority,
        protocol::TaskPriority::Low
    );
}

#[tokio::test]
async fn bundle_import_resolves_roles_with_entry_overrides_and_idempotent_retry() {
    let store = HubStore::open_in_memory().unwrap();
    create_reviews_space(&store).await;
    store
        .add_capability(
            protocol::CreateCapabilityRequest {
                name: "docker".into(),
                description: "Container builds".into(),
            },
            T0,
        )
        .await
        .unwrap();
    store
        .put_prompt(
            "review".into(),
            PutPromptRequest {
                text: "NAMED REVIEW".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let role_name = RoleName::new("reviewer").unwrap();
    store
        .put_role(
            role_name.clone(),
            role_request(serde_json::json!({
                "promptKey": "review",
                "spaceId": "reviews",
                "priority": "high",
                "tags": ["review-team"],
                "routing": {
                    "requiredCapabilities": ["docker"],
                    "preferredExecutorKind": "codex"
                },
                "execution": {
                    "preferredModel": "model-1",
                    "timeoutSeconds": 900,
                    "completionPolicy": "manual",
                    "parameters": {"checklist": "strict"}
                }
            })),
            T0,
        )
        .await
        .unwrap();

    let make_request = || -> TaskBundleImportRequest {
        let request: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
            "tasks": [
                {
                    "clientRef": "inherited",
                    "role": "reviewer",
                    "handle": "review-1",
                    "title": "Inherited",
                    "prompt": "TASK BODY"
                },
                {
                    "clientRef": "override",
                    "role": "reviewer",
                    "handle": "review-2",
                    "title": "Override",
                    "spaceId": "general",
                    "priority": "normal",
                    "routing": {
                        "requiredCapabilities": [],
                        "preferredExecutorKind": null
                    },
                    "execution": {
                        "completionPolicy": "auto",
                        "timeoutSeconds": null
                    },
                    "prompt": "OVERRIDE BODY"
                }
            ]
        }))
        .unwrap();
        // Cross the same JSON wire serialization the HTTP client uses so Role-presence facts
        // must survive the trip.
        let wire = serde_json::to_value(&request).unwrap();
        serde_json::from_value(wire).unwrap()
    };

    let (response, _, replay) = store
        .import_bundle(
            "bundle-roles".into(),
            make_request(),
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(response.tasks.len(), 2);

    let inherited = store
        .get_task(response.client_ref_to_task_id["inherited"].clone())
        .await
        .unwrap();
    assert_eq!(inherited.task.space_id.as_str(), "reviews");
    assert_eq!(inherited.task.priority, protocol::TaskPriority::High);
    assert_eq!(inherited.task.prompt, "NAMED REVIEW\n\nTASK BODY");
    assert_eq!(
        inherited.task.tags,
        vec!["review-team".to_string(), "role:reviewer".to_string()]
    );
    assert_eq!(
        inherited.task.routing.required_capabilities,
        vec!["docker".to_string()]
    );
    assert_eq!(
        inherited.task.routing.preferred_executor_kind,
        Some(ExecutorKind::Codex)
    );
    assert_eq!(
        inherited.task.execution.preferred_model.as_deref(),
        Some("model-1")
    );
    assert_eq!(inherited.task.execution.timeout_seconds, Some(900));
    assert_eq!(
        inherited.task.execution.completion_policy,
        protocol::CompletionPolicy::Manual
    );
    assert_eq!(
        inherited.task.execution.parameters.get("checklist"),
        Some(&serde_json::json!("strict"))
    );
    assert_eq!(inherited.task.role.as_ref(), Some(&role_name));

    let overridden = store
        .get_task(response.client_ref_to_task_id["override"].clone())
        .await
        .unwrap();
    assert_eq!(overridden.task.space_id.as_str(), "general");
    assert_eq!(overridden.task.priority, protocol::TaskPriority::Normal);
    assert_eq!(overridden.task.prompt, "NAMED REVIEW\n\nOVERRIDE BODY");
    assert!(overridden.task.routing.required_capabilities.is_empty());
    assert_eq!(overridden.task.routing.preferred_executor_kind, None);
    assert_eq!(
        overridden.task.execution.completion_policy,
        protocol::CompletionPolicy::Auto
    );
    assert_eq!(overridden.task.execution.timeout_seconds, None);
    assert_eq!(
        overridden.task.execution.preferred_model.as_deref(),
        Some("model-1")
    );
    assert_eq!(
        overridden.task.execution.parameters.get("checklist"),
        Some(&serde_json::json!("strict"))
    );

    let (replayed, events, replay) = store
        .import_bundle(
            "bundle-roles".into(),
            make_request(),
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(replay);
    assert!(events.is_empty());
    assert_eq!(replayed.tasks.len(), 2);
    assert_eq!(
        replayed.client_ref_to_task_id,
        response.client_ref_to_task_id
    );
    let listed = store.list_tasks(list_limit(100)).await.unwrap();
    assert_eq!(
        listed.total_tasks, 2,
        "a retry never creates duplicate Tasks"
    );
}

#[tokio::test]
async fn bundle_import_rejects_cross_space_dependencies_after_role_resolution() {
    let store = HubStore::open_in_memory().unwrap();
    create_reviews_space(&store).await;
    store
        .put_role(
            RoleName::new("reviewer").unwrap(),
            role_request(serde_json::json!({"spaceId": "reviews"})),
            T0,
        )
        .await
        .unwrap();
    let request: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [
            { "clientRef": "review", "title": "Review", "prompt": "p", "role": "reviewer" },
            { "clientRef": "other", "title": "Other", "prompt": "p",
              "dependencies": [{"taskId": "review"}] }
        ]
    }))
    .unwrap();
    // The pre-resolution wire check defers because the Role's Space is Hub-owned.
    assert_eq!(request.validate(), Ok(()));
    let error = store
        .import_bundle("cross-space-role".into(), request, Coordinator::admin(), T0)
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error}");
    assert_eq!(
        store.list_tasks(list_limit(100)).await.unwrap().total_tasks,
        0,
        "the rejected bundle persisted nothing"
    );
}

#[tokio::test]
async fn task_summaries_expose_the_stored_role_and_never_infer_one() {
    let store = HubStore::open_in_memory().unwrap();
    let role_name = RoleName::new("reviewer").unwrap();
    store
        .put_role(role_name.clone(), role_request(serde_json::json!({})), T0)
        .await
        .unwrap();

    let (worker_id, _credential) = crate::common::worker::enrolled_with(&store, &[]).await;
    store
        .update_worker_attributes(
            worker_id.clone(),
            protocol::WorkerUpdateRequest {
                name: Some("reviewer".into()),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();

    let mut with_role = definition("With Role");
    with_role.role = Some(role_name.clone());
    let with_role_id = store
        .create_task(
            "summary-role".into(),
            with_role,
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap()
        .0
        .id;
    let plain_id = store
        .create_task(
            "summary-plain".into(),
            definition("Plain"),
            Coordinator::admin(),
            T0 + 2,
        )
        .await
        .unwrap()
        .0
        .id;
    store
        .claim_task(worker_id, claim(&plain_id), T0 + 3)
        .await
        .unwrap();

    let listed = store.list_tasks(list_limit(10)).await.unwrap().tasks;
    let snapshot = store
        .list_snapshot(HashSet::new(), Default::default(), 100, T0 + 4)
        .await
        .unwrap()
        .tasks;
    for summaries in [&listed, &snapshot] {
        let summary = summaries
            .iter()
            .find(|task| task.id == with_role_id)
            .expect("role Task is in the summary page");
        assert_eq!(summary.role.as_ref(), Some(&role_name));
        let plain = summaries
            .iter()
            .find(|task| task.id == plain_id)
            .expect("plain Task is in the summary page");
        assert_eq!(
            plain.role, None,
            "a Task without a Role never infers one from its Worker"
        );
    }
}
