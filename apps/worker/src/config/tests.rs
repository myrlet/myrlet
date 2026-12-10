use super::*;
fn config() -> WorkerConfig {
    WorkerConfig {
        hub: "http://127.0.0.1:4140".into(),
        hub_ca_file: None,
        shutdown_timeout_ms: None,
        slots: 1,
        capabilities: Vec::new(),
        executors: vec![ExecutorConfig {
            kind: ExecutorKind::Claude,
            path: Some("/bin/true".into()),
            args: None,
            models: vec!["claude-sonnet-5-5".into()],
            session_dir: None,
        }],
    }
}

#[test]
fn worker_inventory_never_reports_machine_local_settings() {
    let inventory = config().inventory();
    let wire = serde_json::to_value(inventory).unwrap();
    assert!(wire.get("prompt").is_none());
    assert_eq!(
        wire,
        serde_json::json!({
            "slots": 1,
            "capabilities": [],
            "executors": [
                {"kind": "claude", "models": ["claude-sonnet-5-5"]}
            ],
        })
    );
}

#[test]
fn inventory_preserves_each_executors_models_and_default_order() {
    let mut config = config();
    config.executors = vec![
        ExecutorConfig {
            kind: ExecutorKind::Claude,
            path: None,
            args: None,
            models: vec!["claude-sonnet-5-5".into(), "claude-opus-5-5".into()],
            session_dir: None,
        },
        ExecutorConfig {
            kind: ExecutorKind::Codex,
            path: None,
            args: None,
            models: Vec::new(),
            session_dir: None,
        },
    ];
    let inventory = config.inventory();
    assert_eq!(
        inventory.default_executor_kind(),
        Some(ExecutorKind::Claude)
    );
    assert_eq!(
        inventory.models_for(ExecutorKind::Claude),
        ["claude-sonnet-5-5", "claude-opus-5-5"]
    );
    assert!(inventory.models_for(ExecutorKind::Codex).is_empty());
    assert_eq!(
        inventory.executor_kinds().collect::<Vec<_>>(),
        vec![ExecutorKind::Claude, ExecutorKind::Codex]
    );
    assert!(config.validate().is_ok());
}

#[test]
fn validate_rejects_blank_and_duplicate_models() {
    let mut config = config();
    config.executors[0].models = vec!["  ".into()];
    assert!(config.validate().is_err());
    config.executors[0].models = vec!["same".into(), "same".into()];
    assert!(config.validate().is_err());
}

/// `worker check-config` loads the same `WorkerConfig::validate` path, so the derived
/// inventory must refuse the same model-count and model-name bounds the Hub enforces.
#[test]
fn validate_applies_the_inventory_model_bounds() {
    let mut too_many = config();
    too_many.executors[0].models = (0..=protocol::MAX_MODELS_PER_EXECUTOR)
        .map(|index| format!("model-{index}"))
        .collect();
    assert!(matches!(
        too_many.validate(),
        Err(ConfigError::Inventory(
            InventoryValidationError::TooManyModelNames { .. }
        ))
    ));

    let mut too_long = config();
    too_long.executors[0].models = vec!["m".repeat(protocol::MAX_MODEL_NAME_BYTES + 1)];
    assert!(matches!(
        too_long.validate(),
        Err(ConfigError::Inventory(
            InventoryValidationError::ModelNameTooLong { .. }
        ))
    ));
}

/// `sessionDir` is an optional, local-only Executor setting: it parses for a native Harness
/// kind, stays out of the reported inventory, and is rejected only where it cannot apply.
#[test]
fn session_dir_parses_for_a_harness_executor_and_stays_local() {
    let yaml = "hub: http://127.0.0.1:4140\nslots: 1\nexecutors:\n  - kind: claude\n    sessionDir: /var/lib/myrlet/sessions\n";
    let config: WorkerConfig = serde_saphyr::from_str(yaml).expect("sessionDir is accepted");
    assert_eq!(
        config.session_dir(ExecutorKind::Claude),
        Some(std::path::Path::new("/var/lib/myrlet/sessions"))
    );
    assert!(config.validate().is_ok());
    let wire = serde_json::to_value(config.inventory())
        .unwrap()
        .to_string();
    assert!(
        !wire.contains("sessionDir") && !wire.contains("/var/lib/myrlet/sessions"),
        "the local Session directory must never enter the inventory: {wire}"
    );
}

#[test]
fn session_dir_is_rejected_where_it_cannot_apply() {
    let process = "hub: http://127.0.0.1:4140\nslots: 1\nexecutors:\n  - kind: process\n    sessionDir: /sessions\n";
    let config: WorkerConfig = serde_saphyr::from_str(process).expect("parses structurally");
    assert!(matches!(
        config.validate(),
        Err(ConfigError::SessionDirForProcess)
    ));

    let relative = "hub: http://127.0.0.1:4140\nslots: 1\nexecutors:\n  - kind: pi\n    sessionDir: sessions\n";
    let config: WorkerConfig = serde_saphyr::from_str(relative).expect("parses structurally");
    assert!(matches!(
        config.validate(),
        Err(ConfigError::RelativeSessionDir { .. })
    ));

    let traversal = "hub: http://127.0.0.1:4140\nslots: 1\nexecutors:\n  - kind: pi\n    sessionDir: /srv/../sessions\n";
    let config: WorkerConfig = serde_saphyr::from_str(traversal).expect("parses structurally");
    assert!(matches!(
        config.validate(),
        Err(ConfigError::SessionDirTraversal { .. })
    ));

    let empty =
        "hub: http://127.0.0.1:4140\nslots: 1\nexecutors:\n  - kind: pi\n    sessionDir: ''\n";
    let config: WorkerConfig = serde_saphyr::from_str(empty).expect("parses structurally");
    assert!(matches!(
        config.validate(),
        Err(ConfigError::EmptySessionDir { .. })
    ));
}
