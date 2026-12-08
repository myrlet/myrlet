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
    too_many.executors[0].models = (0..=myrlet_protocol::MAX_MODELS_PER_EXECUTOR)
        .map(|index| format!("model-{index}"))
        .collect();
    assert!(matches!(
        too_many.validate(),
        Err(ConfigError::Inventory(
            InventoryValidationError::TooManyModelNames { .. }
        ))
    ));

    let mut too_long = config();
    too_long.executors[0].models = vec!["m".repeat(myrlet_protocol::MAX_MODEL_NAME_BYTES + 1)];
    assert!(matches!(
        too_long.validate(),
        Err(ConfigError::Inventory(
            InventoryValidationError::ModelNameTooLong { .. }
        ))
    ));
}

#[test]
fn session_dir_accepts_absolute_and_home_relative_paths_only() {
    let mut config = config();
    config.executors[0].session_dir = Some("/var/lib/myrtlet/sessions".into());
    assert!(config.validate().is_ok());
    config.executors[0].session_dir = Some("~/.claude/projects".into());
    assert!(config.validate().is_ok());
    config.executors[0].session_dir = Some("~/".into());
    assert!(config.validate().is_ok());
    for relative in ["./sessions", "relative/path", "../escape", "sessions"] {
        config.executors[0].session_dir = Some(relative.into());
        assert!(
            config.validate().is_err(),
            "{relative:?} must not be accepted as an absolute or ~/ path"
        );
    }
}

#[test]
fn session_dir_is_rejected_on_the_process_executor() {
    let mut config = config();
    config.executors = vec![ExecutorConfig {
        kind: ExecutorKind::Process,
        path: Some("/bin/sh".into()),
        args: Some(vec!["-c".into(), "true".into()]),
        models: Vec::new(),
        session_dir: Some("/tmp/sessions".into()),
    }];
    assert!(matches!(
        config.validate(),
        Err(ConfigError::UnexpectedSessionDir { .. })
    ));
}

#[test]
fn session_root_expands_home_and_uses_native_defaults() {
    let home = Path::new("/home/operator");
    let mut config = config();
    config.executors[0].session_dir = Some("~/sessions".into());
    let root = config
        .session_root(ExecutorKind::Claude, Some(home))
        .expect("configured root");
    assert_eq!(root.path, PathBuf::from("/home/operator/sessions"));

    config.executors[0].session_dir = None;
    let root = config
        .session_root(ExecutorKind::Claude, Some(home))
        .expect("native default");
    assert_eq!(root.path, PathBuf::from("/home/operator/.claude/projects"));
    assert!(config
        .session_root(ExecutorKind::Codex, Some(home))
        .is_none());
    assert!(
        config.session_root(ExecutorKind::Claude, None).is_none(),
        "a ~/ path and a native default both need the execution user's home"
    );
}

#[test]
fn session_dir_never_appears_in_inventory() {
    let mut config = config();
    config.executors[0].session_dir = Some("/var/lib/myrtlet/sessions".into());
    let wire = serde_json::to_value(config.inventory()).unwrap();
    assert!(
        wire.get("sessionDir").is_none(),
        "the local Session locator is never reported"
    );
    assert!(!wire.to_string().contains("sessions"));
}
