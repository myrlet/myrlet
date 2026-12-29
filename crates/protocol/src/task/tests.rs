use super::*;
use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inventory::{ExecutorKind, WorkerInventory};

mod lifecycle;
mod routing;

fn definition() -> TaskDefinition {
    let raw = r#"{"title":"Verify the build","prompt":"Run the test suite."}"#;
    serde_json::from_str(raw).unwrap()
}

#[test]
fn execution_timeout_must_fit_the_recovery_clock() {
    let mut task = definition();
    task.execution.timeout_seconds = Some(i64::MAX as u64 / 1_000);
    task.validate().unwrap();
    for seconds in [i64::MAX as u64 / 1_000 + 1, u64::MAX] {
        task.execution.timeout_seconds = Some(seconds);
        let rejected = Err(TaskValidationError::TimeoutTooLong);
        assert_eq!(task.validate(), rejected);
        assert_eq!(task.validate_draft(), rejected);
        assert_eq!(task.validate_schedule(), rejected);
    }
}

#[test]
fn requirements_fit_a_single_inventory() {
    let mut def = definition();
    def.routing.required_capabilities = (0..crate::MAX_WORKER_CAPABILITIES)
        .map(|i| format!("cap-{i}"))
        .collect();
    def.validate().unwrap();
    def.routing.required_capabilities.push("extra".into());
    assert_eq!(
        def.validate(),
        Err(TaskValidationError::TooManyRequiredCapabilities)
    );
    def.routing.required_capabilities = vec!["BAD".into()];
    assert_eq!(def.validate(), Err(TaskValidationError::InvalidCapability));
}

#[test]
fn draft_definitions_accept_a_title_only_but_executable_ones_do_not() {
    let draft = TaskDefinition {
        title: "Center the empty canvas".into(),
        prompt: String::new(),
        client_ref: None,
        parent_task_id: None,
        source_task_id: None,
        dependencies: Vec::new(),
        space_id: default_space_id(),
        priority: TaskPriority::Normal,
        tags: Vec::new(),
        input: None,
        expected_output: None,
        external_references: Vec::new(),
        routing: TaskRouting::default(),
        execution: TaskExecution::default(),
        metadata: serde_json::Map::new(),
        role: None,
        handle: None,
        presence: Default::default(),
    };
    assert!(draft.validate_draft().is_ok());
    assert_eq!(draft.validate(), Err(TaskValidationError::EmptyPrompt));

    // An empty prompt is valid on the wire for a draft; the draft validator allows it.
    let decoded: TaskDefinition =
        serde_json::from_str(r#"{"title":"Center the empty canvas","prompt":""}"#).unwrap();
    assert_eq!(decoded.prompt, "");
    assert!(decoded.validate_draft().is_ok());
    let blank = TaskDefinition {
        title: "  ".into(),
        ..decoded
    };
    assert_eq!(blank.validate_draft(), Err(TaskValidationError::EmptyTitle));
}

#[test]
fn schedule_templates_require_a_complete_definition() {
    let execution = definition();
    assert_eq!(execution.validate_schedule(), Ok(()));
    let draft: TaskDefinition = serde_json::from_str(r#"{"title":"Group"}"#).unwrap();
    assert_eq!(
        draft.validate_schedule(),
        Err(TaskValidationError::EmptyPrompt)
    );
}

#[test]
fn a_retry_clears_submission_identity_and_links_its_source() {
    let mut source = definition();
    source.client_ref = Some("client-ref".into());
    source.role = Some(crate::role::RoleName::new("dev").unwrap());
    source.handle = Some(TaskHandle::new("repo-fix").unwrap());
    let source_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let retry = TaskDefinition::retry_from(source, source_id.clone()).unwrap();
    assert_eq!(retry.source_task_id, Some(source_id));
    assert_eq!(retry.client_ref, None);
    assert_eq!(retry.role, None);
    assert_eq!(retry.handle, None);
    assert_eq!(retry.title, "Verify the build");
    assert_eq!(retry.prompt, "Run the test suite.");
}

#[test]
fn removed_coordination_kind_is_rejected_on_the_wire() {
    for raw in [
        r#"{"kind":"execution","title":"t","prompt":"p"}"#,
        r#"{"kind":"coordination","title":"t","prompt":"p"}"#,
    ] {
        assert!(
            serde_json::from_str::<TaskDefinition>(raw).is_err(),
            "{raw}"
        );
    }
}

#[test]
fn retired_schedule_fields_are_rejected_on_the_wire() {
    for raw in [
        r#"{"title":"t","prompt":"p","triggerAtMs":1000}"#,
        r#"{"title":"t","prompt":"p","repeatEverySeconds":60}"#,
        r#"{"title":"t","prompt":"p","repeat":true}"#,
    ] {
        assert!(
            serde_json::from_str::<TaskDefinition>(raw).is_err(),
            "{raw}"
        );
    }
}

#[test]
fn definitions_default_validate_and_reject_bad_values() {
    let task = definition();
    assert_eq!(task.space_id.as_str(), "general");
    assert!(task.validate().is_ok());
    let unknown =
        serde_json::from_str::<TaskDefinition>(r#"{"title":"t","prompt":"p","unknownField":7}"#);
    assert!(unknown.is_err());
    let mut task = definition();
    task.title = "  ".into();
    assert_eq!(task.validate(), Err(TaskValidationError::EmptyTitle));
    let mut task = definition();
    task.space_id = SpaceId::new("not valid");
    assert_eq!(task.validate(), Err(TaskValidationError::InvalidSpace));
    let mut task = definition();
    task.dependencies = vec![
        Dependency::finished(TaskId::new("ABCDEFGHJKMNPQRS").unwrap()),
        Dependency::idle(TaskId::new("ABCDEFGHJKMNPQRS").unwrap()),
    ];
    let duplicate = task.validate();
    assert_eq!(duplicate, Err(TaskValidationError::DuplicateDependency));
    let mut task = definition();
    task.dependencies = vec![Dependency {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        condition: DependencyCondition::Finished,
    }];
    assert!(task.validate().is_ok());
    let omitted: Dependency = serde_json::from_str(r#"{"taskId":"ABCDEFGHJKMNPQRS"}"#).unwrap();
    assert_eq!(omitted.condition, DependencyCondition::Finished);
    let structured =
        serde_json::to_value(Dependency::idle(TaskId::new("ABCDEFGHJKMNPQRS").unwrap())).unwrap();
    assert_eq!(structured["taskId"], "ABCDEFGHJKMNPQRS");
    assert_eq!(structured["condition"], "idle");
    assert!(serde_json::from_str::<Dependency>(r#""ABCDEFGHJKMNPQRS""#).is_err());
}

#[test]
fn title_counts_characters_and_prompt_counts_utf8_bytes() {
    let mut task = definition();
    task.title = "界".repeat(MAX_TITLE_CHARS);
    task.prompt = "é".repeat(MAX_PROMPT_BYTES / 2);
    assert_eq!(task.validate(), Ok(()));

    task.title.push('x');
    assert_eq!(task.validate(), Err(TaskValidationError::TitleTooLong));
    task.title.pop();
    task.prompt.push('x');
    assert_eq!(task.validate(), Err(TaskValidationError::PromptTooLong));
    assert_eq!(
        task.validate_draft(),
        Err(TaskValidationError::PromptTooLong)
    );

    task.prompt = "\u{3000}".into();
    assert_eq!(task.validate(), Err(TaskValidationError::EmptyPrompt));
    assert_eq!(task.validate_draft(), Ok(()));
}

#[test]
fn priority_round_trips_only_the_canonical_wire_names() {
    for (priority, name) in [
        (TaskPriority::Low, "low"),
        (TaskPriority::Normal, "normal"),
        (TaskPriority::High, "high"),
    ] {
        let wire = serde_json::to_value(priority).unwrap();
        assert_eq!(wire, name);
        assert_eq!(
            serde_json::from_value::<TaskPriority>(wire).unwrap(),
            priority
        );
    }
    for invalid in ["", "High", "urgent"] {
        assert!(serde_json::from_value::<TaskPriority>(invalid.into()).is_err());
    }
}

#[test]
fn client_ref_and_soft_preferences_are_bounded() {
    let mut task = definition();
    task.client_ref = Some("c".repeat(MAX_CLIENT_REF_BYTES));
    assert!(task.validate().is_ok());
    task.client_ref = Some("c".repeat(MAX_CLIENT_REF_BYTES + 1));
    assert_eq!(task.validate(), Err(TaskValidationError::ClientRefTooLong));
    task.client_ref = Some(String::new());
    assert_eq!(task.validate(), Err(TaskValidationError::EmptyClientRef));
    task.client_ref = None;

    task.execution.preferred_model = Some("m".repeat(MAX_PREFERRED_MODEL_BYTES));
    assert!(task.validate().is_ok());
    task.execution.preferred_model = Some("m".repeat(MAX_PREFERRED_MODEL_BYTES + 1));
    assert_eq!(
        task.validate(),
        Err(TaskValidationError::PreferredModelTooLong)
    );
    task.execution.preferred_model = None;
    assert!(task.validate().is_ok());
}

#[test]
fn readable_handles_validate_and_reject_reserved_names() {
    for valid in ["a", "review-a", "pr-reviewer-1", "a-b-c"] {
        assert!(is_task_handle(valid), "{valid}");
        assert_eq!(TaskHandle::new(valid).unwrap().as_str(), valid);
    }
    for invalid in [
        "", "-a", "a-", "a--", "Review", "a_b", "a.b", "a/b", "owner", "admin", "all", "task",
    ] {
        assert!(!is_task_handle(invalid), "{invalid}");
        assert!(TaskHandle::new(invalid).is_err(), "{invalid}");
    }
    let too_long = "a".repeat(MAX_TASK_HANDLE_CHARS + 1);
    assert!(TaskHandle::new(&too_long).is_err());
    let error =
        serde_json::from_str::<TaskDefinition>(r#"{"title":"t","prompt":"p","handle":"owner"}"#)
            .unwrap_err()
            .to_string();
    assert!(error.contains("invalid `handle`"), "{error}");
}

#[test]
fn definition_presence_tracks_explicit_fields_without_wire_output() {
    let omitted: TaskDefinition =
        serde_json::from_str(r#"{"title":"t","prompt":"p","role":"reviewer"}"#).unwrap();
    assert!(!omitted.presence.space_id);
    assert!(!omitted.presence.routing_preferred_executor_kind);
    assert!(!omitted.presence.execution_completion_policy);
    let encoded = serde_json::to_value(&omitted).unwrap();
    assert!(encoded.get("presence").is_none());
    assert!(encoded.get("handle").is_none());
    assert_eq!(encoded["role"], "reviewer");

    let explicit: TaskDefinition = serde_json::from_str(
        r#"{"title":"t","prompt":"p","spaceId":"general",
            "routing":{"requiredCapabilities":[],"preferredExecutorKind":null},
            "execution":{"completionPolicy":"auto","timeoutSeconds":null}}"#,
    )
    .unwrap();
    assert!(explicit.presence.space_id);
    assert!(explicit.presence.routing_required_capabilities);
    assert!(explicit.presence.routing_preferred_executor_kind);
    assert!(explicit.presence.execution_completion_policy);
    assert!(explicit.presence.execution_timeout_seconds);
}

#[test]
fn non_null_role_fields_reject_explicit_null() {
    for raw in [
        r#"{"title":"t","prompt":"p","spaceId":null}"#,
        r#"{"title":"t","prompt":"p","routing":null}"#,
        r#"{"title":"t","prompt":"p","execution":null}"#,
        r#"{"title":"t","prompt":"p","routing":{"requiredCapabilities":null}}"#,
        r#"{"title":"t","prompt":"p","execution":{"completionPolicy":null}}"#,
        r#"{"title":"t","prompt":"p","execution":{"parameters":null}}"#,
    ] {
        assert!(
            serde_json::from_str::<TaskDefinition>(raw).is_err(),
            "{raw}"
        );
    }
}

#[test]
fn submission_json_keeps_only_explicit_role_fields() {
    let sparse: TaskDefinition = serde_json::from_str(
        r#"{"title":"t","prompt":"p","role":"reviewer","spaceId":"general",
            "routing":{"preferredExecutorKind":null,"preferredExecutorName":null},
            "execution":{"completionPolicy":"auto","preferredModel":null}}"#,
    )
    .unwrap();
    let value = sparse.submission_json();
    assert_eq!(value["spaceId"], "general");
    assert_eq!(
        value["routing"]["preferredExecutorKind"],
        serde_json::Value::Null
    );
    assert_eq!(
        value["routing"]["preferredExecutorName"],
        serde_json::Value::Null
    );
    assert!(value["routing"].get("requiredCapabilities").is_none());
    assert_eq!(value["execution"]["completionPolicy"], "auto");
    assert_eq!(
        value["execution"]["preferredModel"],
        serde_json::Value::Null
    );
    assert!(value["execution"].get("timeoutSeconds").is_none());

    let omitted: TaskDefinition =
        serde_json::from_str(r#"{"title":"t","prompt":"p","role":"reviewer"}"#).unwrap();
    let value = omitted.submission_json();
    assert!(value.get("spaceId").is_none());
    assert!(value.get("routing").is_none());
    assert!(value.get("execution").is_none());
}

#[test]
fn owner_changed_event_has_the_contract_shape() {
    let payload = TaskOwnerChangedPayload {
        task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
        previous_owner_worker_id: None,
        owner_worker_id: Some(WorkerId::new("0000000000000000").unwrap()),
        by_admin: true,
    };
    assert_eq!(
        serde_json::to_value(&payload).unwrap(),
        serde_json::json!({
            "taskId": "ABCDEFGHJKMNPQRS",
            "previousOwnerWorkerId": null,
            "ownerWorkerId": "0000000000000000",
            "byAdmin": true
        })
    );
}
