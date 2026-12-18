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
            "osFamily": detect_os_family(),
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
        },
        ExecutorConfig {
            kind: ExecutorKind::Codex,
            path: None,
            args: None,
            models: Vec::new(),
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

/// `myrlet check config` loads the same `WorkerConfig::validate` path, so the derived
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

#[test]
fn detected_os_family_maps_only_the_canonical_targets() {
    assert_eq!(
        detect_os_family(),
        match std::env::consts::OS {
            "linux" => Some(OsFamily::Linux),
            "macos" => Some(OsFamily::Macos),
            "windows" => Some(OsFamily::Windows),
            "android" => Some(OsFamily::Android),
            "ios" => Some(OsFamily::Ios),
            _ => None,
        }
    );
}

#[test]
fn reload_accepts_inventory_and_new_claim_executor_changes() {
    let current = config();
    let mut next = current.clone();
    next.slots = 2;
    next.capabilities = vec!["docker".into()];
    next.executors[0].models = vec!["claude-sonnet-5-5".into(), "group/grok".into()];
    next.executors.push(ExecutorConfig {
        kind: ExecutorKind::Process,
        path: Some("/bin/sh".into()),
        args: Some(vec!["-c".into(), "true".into()]),
        models: Vec::new(),
    });
    assert!(next.validate().is_ok());
    assert!(current.validate_reload_from(&next).is_ok());

    let mut changed_path = current.clone();
    changed_path.executors[0].path = Some("/usr/local/bin/claude".into());
    assert!(current.validate_reload_from(&changed_path).is_ok());
}

#[test]
fn reload_rejects_connection_and_process_lifetime_changes_atomically() {
    let current = config();

    let mut hub = current.clone();
    hub.hub = "http://127.0.0.1:4141".into();
    assert!(matches!(
        current.validate_reload_from(&hub),
        Err(ConfigError::NonReloadable { field: "hub" })
    ));

    let mut ca = current.clone();
    ca.hub_ca_file = Some("/etc/myrlet/hub-ca.pem".into());
    assert!(matches!(
        current.validate_reload_from(&ca),
        Err(ConfigError::NonReloadable { field: "hubCaFile" })
    ));

    let mut shutdown = current.clone();
    shutdown.shutdown_timeout_ms = Some(1_000);
    assert!(matches!(
        current.validate_reload_from(&shutdown),
        Err(ConfigError::NonReloadable {
            field: "shutdownTimeoutMs"
        })
    ));
}

#[test]
fn acp_executor_accepts_configured_path_args_and_models() {
    let mut config = config();
    config.executors = vec![ExecutorConfig {
        kind: ExecutorKind::Acp,
        path: Some("/usr/local/bin/dsh".into()),
        args: Some(vec!["--profile".into(), "acp".into()]),
        models: vec!["deepseek-chat".into()],
    }];
    assert!(config.validate().is_ok());
    let inventory = config.inventory();
    assert_eq!(
        inventory.executor_kinds().collect::<Vec<_>>(),
        vec![ExecutorKind::Acp]
    );
    assert_eq!(inventory.models_for(ExecutorKind::Acp), ["deepseek-chat"]);
    let wire = serde_json::to_value(inventory).unwrap();
    assert_eq!(
        wire["executors"][0],
        serde_json::json!({"kind": "acp", "models": ["deepseek-chat"]}),
        "path and args stay local"
    );
}

#[test]
fn args_stay_rejected_for_fixed_launch_harnesses() {
    let mut config = config();
    config.executors[0].args = Some(vec!["--extra".into()]);
    assert!(matches!(
        config.validate(),
        Err(ConfigError::UnexpectedArgs { kind: "claude" })
    ));
}
