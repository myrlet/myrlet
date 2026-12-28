use super::*;

#[test]
fn preferred_worker_ids_must_be_canonical_without_requiring_existence() {
    for invalid in ["wkr_000000000000", "task_1", "not-a-worker-id", ""] {
        let parsed = serde_json::from_value::<TaskDefinition>(serde_json::json!({
            "title": "Route",
            "prompt": "Do it.",
            "routing": { "preferredWorkerId": invalid },
        }));
        assert!(
            parsed.is_err(),
            "{invalid:?} must be rejected at the DTO boundary"
        );
    }
    // A canonical but unregistered Worker remains a valid soft routing preference.
    let mut task = definition();
    task.routing.preferred_worker_id = Some(WorkerId::new("ABCDEFGHJKMNPQRT").unwrap());
    assert!(task.validate().is_ok());
    assert!(task.validate_draft().is_ok());
}

#[test]
fn routing_uses_executor_kind_and_named_acp_alias() {
    let routing: TaskRouting =
        serde_json::from_str(r#"{"preferredExecutorKind":"acp","preferredExecutorName":"dsh"}"#)
            .unwrap();
    assert_eq!(routing.preferred_executor_kind, Some(ExecutorKind::Acp));
    assert_eq!(routing.preferred_executor_name.as_deref(), Some("dsh"));
    assert!(serde_json::from_str::<TaskRouting>(r#"{"preferredExecutorId":"x"}"#).is_err());
    assert!(serde_json::from_str::<TaskRouting>(r#"{"preferredRole":"builder"}"#).is_err());
    assert!(
        serde_json::from_str::<TaskRouting>(r#"{"preferredExecutorName":"Not An Alias"}"#).is_ok(),
        "format is validated at TaskDefinition validate, not raw routing parse"
    );
    assert_eq!(
        serde_json::to_value(TaskRouting::default()).unwrap()["preferredExecutorKind"],
        serde_json::Value::Null
    );
    assert!(serde_json::to_value(TaskRouting::default())
        .unwrap()
        .get("preferredExecutorName")
        .is_none());

    let mut task = definition();
    task.routing.preferred_executor_name = Some("dsh".into());
    assert!(task.validate().is_ok());
    task.routing.preferred_executor_name = Some("Not An Alias".into());
    assert_eq!(
        task.validate(),
        Err(TaskValidationError::InvalidExecutorName)
    );
}

/// Task routing is hard only for Slot availability, required capabilities, and a
/// completion-policy-compatible Executor kind.
#[test]
fn routing_requires_a_free_slot_every_capability_and_a_compatible_executor() {
    let routing = TaskRouting {
        required_capabilities: vec!["shell".into(), "gpu".into()],
        ..Default::default()
    };
    let mut inventory = WorkerInventory {
        slots: 1,
        capabilities: vec!["shell".into()],
        executors: vec![ExecutorKind::Claude.into()],
        os_family: None,
    };
    assert!(!routing.is_supported_by(&inventory, CompletionPolicy::Auto));
    inventory.capabilities.push("gpu".into());
    assert!(routing.is_supported_by(&inventory, CompletionPolicy::Auto));
    inventory.slots = 0;
    assert!(!routing.is_supported_by(&inventory, CompletionPolicy::Auto));
}

#[test]
fn completion_policy_defaults_to_auto_and_round_trips_its_tokens() {
    assert_eq!(CompletionPolicy::default(), CompletionPolicy::Auto);
    assert_eq!(CompletionPolicy::Auto.as_str(), "auto");
    assert_eq!(CompletionPolicy::Manual.as_str(), "manual");
    for policy in [CompletionPolicy::Auto, CompletionPolicy::Manual] {
        assert_eq!(CompletionPolicy::parse(policy.as_str()), Some(policy));
    }
    assert_eq!(CompletionPolicy::parse("hold"), None);
    let value = serde_json::to_value(CompletionPolicy::Manual).unwrap();
    assert_eq!(value, serde_json::json!("manual"));
    assert_eq!(
        serde_json::from_value::<CompletionPolicy>(value).unwrap(),
        CompletionPolicy::Manual
    );
}

#[test]
fn a_definition_omitting_the_policy_is_auto_and_an_unknown_policy_is_rejected() {
    let task = definition();
    assert_eq!(
        task.execution.completion_policy,
        CompletionPolicy::Auto,
        "an omitted policy defaults to auto"
    );
    let value = serde_json::to_value(&task).unwrap();
    assert!(
        value["execution"].get("completionPolicy").is_none(),
        "the default is omitted from the wire"
    );
    let manual: TaskDefinition = serde_json::from_str(
        r#"{"title":"t","prompt":"p","execution":{"completionPolicy":"manual"}}"#,
    )
    .unwrap();
    assert_eq!(manual.execution.completion_policy, CompletionPolicy::Manual);
    assert_eq!(
        serde_json::to_value(&manual).unwrap()["execution"]["completionPolicy"],
        serde_json::json!("manual")
    );
    assert!(serde_json::from_str::<TaskDefinition>(
        r#"{"title":"t","prompt":"p","execution":{"completionPolicy":"sometimes"}}"#
    )
    .is_err());
}

/// Manual completion filters the configured Executor kinds before any preference, so a
/// `process`-containing Worker is eligible only through an interactive kind, and a
/// `process`-only Worker is ineligible; `auto` keeps existing behavior.
#[test]
fn manual_eligibility_requires_an_interactive_configured_executor() {
    let process = WorkerInventory {
        slots: 2,
        capabilities: Vec::new(),
        executors: vec![ExecutorKind::Process.into()],
        os_family: None,
    };
    let mixed = WorkerInventory {
        slots: 2,
        capabilities: Vec::new(),
        executors: vec![ExecutorKind::Process.into(), ExecutorKind::Pi.into()],
        os_family: None,
    };
    let codex = WorkerInventory {
        slots: 1,
        capabilities: Vec::new(),
        executors: vec![ExecutorKind::Codex.into()],
        os_family: None,
    };
    let definition = |policy| {
        serde_json::from_value::<TaskDefinition>(serde_json::json!({
            "title": "t",
            "prompt": "p",
            "execution": {"completionPolicy": policy},
        }))
        .unwrap()
    };
    let auto = definition("auto");
    let manual = definition("manual");
    assert!(
        auto.is_supported_by(&process),
        "auto keeps process eligibility"
    );
    assert!(
        !manual.is_supported_by(&process),
        "a process-only Worker is manual-ineligible"
    );
    assert!(
        manual.is_supported_by(&mixed),
        "the Pi kind makes it eligible"
    );
    assert!(manual.is_supported_by(&codex), "Codex alone is eligible");
    assert_eq!(
        manual
            .execution
            .completion_policy
            .compatible_kinds(&mixed)
            .collect::<Vec<_>>(),
        vec![ExecutorKind::Pi],
        "the incompatible process kind is filtered out"
    );
}
