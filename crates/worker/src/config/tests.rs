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
            name: None,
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
            name: None,
            path: None,
            args: None,
            models: vec!["claude-sonnet-5-5".into(), "claude-opus-5-5".into()],
        },
        ExecutorConfig {
            kind: ExecutorKind::Codex,
            name: None,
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
        name: None,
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
        name: None,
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

#[test]
fn multiple_named_acp_instances_are_valid_and_reported() {
    let mut config = config();
    config.executors = vec![
        ExecutorConfig {
            kind: ExecutorKind::Acp,
            name: Some("dsh".into()),
            path: Some("/usr/local/bin/dsh".into()),
            args: Some(vec!["--profile".into(), "acp".into()]),
            models: vec!["deepseek-chat".into()],
        },
        ExecutorConfig {
            kind: ExecutorKind::Acp,
            name: Some("opencode".into()),
            path: Some("/usr/local/bin/opencode".into()),
            args: Some(vec!["acp".into()]),
            models: vec!["anthropic/claude-sonnet-4".into()],
        },
    ];
    assert!(config.validate().is_ok());
    let inventory = config.inventory();
    assert_eq!(
        inventory.executor_kinds().collect::<Vec<_>>(),
        vec![ExecutorKind::Acp],
        "named ACP instances share one kind"
    );
    assert_eq!(inventory.executors.len(), 2);
    assert_eq!(inventory.executors[0].name.as_deref(), Some("dsh"));
    assert_eq!(inventory.executors[1].name.as_deref(), Some("opencode"));
    let wire = serde_json::to_value(&inventory).unwrap();
    assert_eq!(wire["executors"][0]["name"], "dsh");
    assert_eq!(wire["executors"][1]["kind"], "acp");
}

#[test]
fn named_acp_instances_validate_names_and_remain_optional() {
    let mut single = config();
    single.executors = vec![ExecutorConfig {
        kind: ExecutorKind::Acp,
        name: None,
        path: None,
        args: Some(vec!["--profile".into(), "acp".into()]),
        models: Vec::new(),
    }];
    assert!(single.validate().is_ok());
    let wire = serde_json::to_value(single.inventory()).unwrap();
    assert!(wire["executors"][0].get("name").is_none());

    for bad in ["", "  ", "Dsh", "-dsh", "dsh_more", "a".repeat(33).as_str()] {
        let mut invalid = single.clone();
        invalid.executors[0].name = Some(bad.to_owned());
        assert!(invalid.validate().is_err(), "{bad:?} must be rejected");
    }

    let mut duplicate = single.clone();
    duplicate.executors.push(single.executors[0].clone());
    assert!(matches!(
        duplicate.validate(),
        Err(ConfigError::DuplicateExecutorName { .. })
    ));

    let mut non_acp = config();
    non_acp.executors[0].name = Some("named".into());
    assert!(matches!(
        non_acp.validate(),
        Err(ConfigError::UnexpectedName { kind: "claude", .. })
    ));

    let mut too_many = single.clone();
    too_many.executors = (0..=protocol::MAX_EXECUTOR_INSTANCES)
        .map(|index| ExecutorConfig {
            kind: ExecutorKind::Acp,
            name: Some(format!("acp-{index}")),
            path: None,
            args: None,
            models: Vec::new(),
        })
        .collect();
    assert!(matches!(
        too_many.validate(),
        Err(ConfigError::TooManyExecutors { reported: 17 })
    ));
}

#[test]
fn select_executor_uses_soft_name_then_model_then_config_order() {
    let mut config = config();
    config.executors = vec![
        ExecutorConfig {
            kind: ExecutorKind::Acp,
            name: Some("dsh".into()),
            path: None,
            args: None,
            models: vec!["deepseek-chat".into()],
        },
        ExecutorConfig {
            kind: ExecutorKind::Acp,
            name: Some("opencode".into()),
            path: None,
            args: None,
            models: vec!["anthropic/claude-sonnet-4".into()],
        },
    ];
    assert_eq!(
        config
            .select_executor(ExecutorKind::Acp, Some("opencode"), None)
            .and_then(|executor| executor.name.as_deref()),
        Some("opencode")
    );
    assert_eq!(
        config
            .select_executor(ExecutorKind::Acp, None, Some("deepseek-chat"))
            .and_then(|executor| executor.name.as_deref()),
        Some("dsh")
    );
    assert_eq!(
        config
            .select_executor(ExecutorKind::Acp, Some("missing"), Some("unknown"))
            .and_then(|executor| executor.name.as_deref()),
        Some("dsh")
    );
}

#[cfg(unix)]
#[test]
fn check_executables_rejects_missing_directories_and_non_executable_files() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let executable = directory.path().join("agent");
    std::fs::write(&executable, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let non_executable = directory.path().join("plain");
    std::fs::write(&non_executable, "text").unwrap();
    std::fs::set_permissions(&non_executable, std::fs::Permissions::from_mode(0o600)).unwrap();
    let missing = directory.path().join("missing");

    let mut config = config();
    config.executors = vec![ExecutorConfig {
        kind: ExecutorKind::Acp,
        name: Some("dsh".into()),
        path: Some(executable),
        args: None,
        models: Vec::new(),
    }];
    assert!(config.check_executables().is_ok());

    config.executors[0].path = Some(missing);
    assert!(matches!(
        config.check_executables(),
        Err(ConfigError::ExecutableNotFound { .. })
    ));

    config.executors[0].path = Some(non_executable);
    assert!(matches!(
        config.check_executables(),
        Err(ConfigError::ExecutableNotExecutable { .. })
    ));

    config.executors[0].path = Some(directory.path().to_path_buf());
    assert!(matches!(
        config.check_executables(),
        Err(ConfigError::ExecutableNotFile { .. })
    ));
}

#[test]
fn relative_executor_paths_with_separators_are_rejected_but_bare_names_stay_path_resolved() {
    let mut config = config();
    config.executors[0].path = Some("./agent".into());
    assert!(matches!(
        config.validate(),
        Err(ConfigError::RelativeExecutorPath { .. })
    ));
    assert!(matches!(
        config.check_executables(),
        Err(ConfigError::RelativeExecutorPath { .. })
    ));
    config.executors[0].path = Some("subdir/agent".into());
    assert!(matches!(
        config.validate(),
        Err(ConfigError::RelativeExecutorPath { .. })
    ));
    // A bare executable name is still allowed and resolved on PATH at preflight.
    config.executors[0].path = Some("claude".into());
    assert!(config.validate().is_ok());
    config.executors[0].path = Some("/usr/bin/claude".into());
    assert!(config.validate().is_ok());
}

fn private_worker_config_path() -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let worker = directory.path().join("worker");
    protocol::ensure_private_dir(&worker).unwrap();
    (directory, worker.join("worker.yaml"))
}

#[test]
fn serialize_round_trips_every_configuration_field_without_yaml_nulls() {
    let mut config = config();
    config.hub_ca_file = Some("/etc/myrlet/ca.pem".into());
    config.shutdown_timeout_ms = Some(12_500);
    config.slots = 4;
    config.capabilities = vec!["docker".into(), "homelab-net".into()];
    config.executors = vec![
        ExecutorConfig {
            kind: ExecutorKind::Claude,
            name: None,
            path: Some("/usr/local/bin/claude".into()),
            args: None,
            models: vec!["claude-sonnet-5-5".into(), "group/grok".into()],
        },
        ExecutorConfig {
            kind: ExecutorKind::Acp,
            name: Some("dsh".into()),
            path: Some("/usr/local/bin/dsh".into()),
            args: Some(vec!["--profile".into(), "acp".into()]),
            models: vec!["deepseek-chat".into()],
        },
    ];
    assert!(config.validate().is_ok());
    let yaml = config.to_yaml().unwrap();
    assert!(yaml.ends_with('\n'), "{yaml:?}");
    assert!(yaml.contains("hubCaFile: /etc/myrlet/ca.pem"), "{yaml}");
    assert!(yaml.contains("shutdownTimeoutMs: 12500"), "{yaml}");
    assert!(yaml.contains("name: dsh"), "{yaml}");
    assert!(!yaml.contains("null") && !yaml.contains('~'), "{yaml}");
    let decoded: WorkerConfig = serde_saphyr::from_str(&yaml).unwrap();
    assert_eq!(decoded, config);
}

#[test]
fn write_atomic_replaces_worker_yaml_with_mode_0600_and_preserves_connection_fields() {
    let (_directory, path) = private_worker_config_path();
    let mut original = config();
    original.hub = "https://hub.example.test".into();
    original.hub_ca_file = Some("/etc/myrlet/ca.pem".into());
    original.shutdown_timeout_ms = Some(45_000);
    original.slots = 1;
    original.write_atomic(&path).unwrap();

    let mut updated = original.clone();
    updated.slots = 3;
    updated.capabilities = vec!["docker".into()];
    updated.executors[0].models = vec!["group/deepseek".into()];
    updated.write_atomic(&path).unwrap();

    let loaded = WorkerConfig::load(&path).unwrap();
    assert_eq!(loaded, updated);
    assert_eq!(loaded.hub, original.hub);
    assert_eq!(loaded.hub_ca_file, original.hub_ca_file);
    assert_eq!(loaded.shutdown_timeout_ms, original.shutdown_timeout_ms);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let entries: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![std::ffi::OsString::from("worker.yaml")]);
}

#[test]
fn write_atomic_rejects_invalid_configuration_without_touching_the_existing_file() {
    let (_directory, path) = private_worker_config_path();
    let original = config();
    original.write_atomic(&path).unwrap();
    let before = std::fs::read(&path).unwrap();

    let mut invalid = original.clone();
    invalid.slots = MAX_SLOTS + 1;
    assert!(matches!(
        invalid.write_atomic(&path),
        Err(ConfigError::TooManySlots { .. })
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);

    let mut no_executor = original.clone();
    no_executor.executors.clear();
    assert!(matches!(
        no_executor.write_atomic(&path),
        Err(ConfigError::NoExecutor)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}
