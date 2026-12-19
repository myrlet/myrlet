//! Worker-reported scheduling inventory presented in `worker.hello` (`worker-protocol.md`).
//!
//! The inventory is flat and latest-only: a Slot count, capability names chosen from the
//! Hub [capability list](crate::capability), the Worker's ordered Executors, each
//! carrying the operator-maintained model strings for that Harness, and an optional
//! bounded OS family for display. It carries no revision, host telemetry, availability
//! state, or advisory capacity.

use serde::{Deserialize, Serialize};

use crate::id::MAX_SLOTS;

/// Maximum accepted encoded `worker.hello` inventory size (256 KiB).
pub const MAX_INVENTORY_BYTES: usize = 256 * 1024;
/// Maximum capability names one Worker may report.
pub const MAX_WORKER_CAPABILITIES: usize = 16;
/// Maximum distinct configured Executor kinds on one Worker.
pub const MAX_EXECUTOR_KINDS: usize = 5;
/// Maximum configured Executor entries on one Worker, including named ACP instances.
pub const MAX_EXECUTOR_INSTANCES: usize = 16;
/// Maximum model names one Executor may report.
pub const MAX_MODELS_PER_EXECUTOR: usize = 32;
/// Maximum size of one reported model name in bytes.
pub const MAX_MODEL_NAME_BYTES: usize = 128;

/// The bounded OS family of the environment running the Worker process.
///
/// This is self-reported display metadata only. It is never used for scheduling,
/// capability matching, permissions, or trust decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OsFamily {
    Linux,
    Macos,
    Windows,
    Android,
    Ios,
}

wire_tokens! {
    OsFamily {
        Linux => "linux",
        Macos => "macos",
        Windows => "windows",
        Android => "android",
        Ios => "ios",
    }
}

/// One configured Harness adapter kind; the plain `process` adapter is not a production Harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutorKind {
    Claude,
    Codex,
    Pi,
    Acp,
    Process,
}

wire_tokens! {
    ExecutorKind {
        Claude => "claude",
        Codex => "codex",
        Pi => "pi",
        Acp => "acp",
        Process => "process",
    }
}

/// One reported Executor: its kind, optional operator-configured ACP instance name, and
/// the operator-declared native model strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutorInventory {
    pub kind: ExecutorKind,
    /// Optional alias for a named `acp` instance; omitted for unnamed Executors and every
    /// non-ACP kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Advisory model names exactly as configured; empty means "Harness default".
    #[serde(default)]
    pub models: Vec<String>,
}

impl From<ExecutorKind> for ExecutorInventory {
    fn from(kind: ExecutorKind) -> Self {
        Self {
            kind,
            name: None,
            models: Vec::new(),
        }
    }
}

/// Whether `name` is an acceptable named ACP Executor alias: `[a-z0-9][a-z0-9-]*`,
/// at most 32 bytes.
pub fn is_executor_name(name: &str) -> bool {
    is_capability_name(name)
}

/// The effective identity name of an Executor entry: its configured `name` for an ACP
/// instance, otherwise the kind token (so an unnamed `acp` instance is named `acp`).
pub fn effective_executor_name(kind: ExecutorKind, name: Option<&str>) -> &str {
    name.unwrap_or_else(|| kind.as_str())
}

/// A Worker's reported scheduling inventory: its flat, latest-only scheduling facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerInventory {
    /// Slot count; the derived Slot IDs are `slot-1` … `slot-N`.
    pub slots: u16,
    /// Capability names chosen from the Hub list, each `[a-z0-9][a-z0-9-]*` (≤ 32 chars).
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Ordered Executors; the first configured kind is the default. Ordered, unique kinds.
    pub executors: Vec<ExecutorInventory>,
    /// Optional OS family of the environment running the Worker process; display metadata only.
    #[serde(default)]
    pub os_family: Option<OsFamily>,
}

impl WorkerInventory {
    /// Enforce the flat inventory bounds and reject duplicated Executor kinds or named
    /// ACP instances.
    pub fn validate(&self) -> Result<(), InventoryValidationError> {
        if self.slots > MAX_SLOTS {
            return Err(InventoryValidationError::TooManySlots {
                reported: self.slots,
            });
        }
        if self.capabilities.len() > MAX_WORKER_CAPABILITIES {
            return Err(InventoryValidationError::TooManyCapabilities {
                reported: self.capabilities.len(),
            });
        }
        if let Some(invalid) = self
            .capabilities
            .iter()
            .find(|name| !is_capability_name(name))
        {
            return Err(InventoryValidationError::InvalidCapabilityName(
                invalid.clone(),
            ));
        }
        if self.executors.is_empty() && self.slots > 0 {
            return Err(InventoryValidationError::NoExecutorKind);
        }
        if self.executors.len() > MAX_EXECUTOR_INSTANCES {
            return Err(InventoryValidationError::TooManyExecutors {
                reported: self.executors.len(),
            });
        }
        let mut kinds = std::collections::HashSet::with_capacity(self.executors.len());
        let mut acp_names = std::collections::HashSet::with_capacity(self.executors.len());
        for executor in &self.executors {
            if executor.kind == ExecutorKind::Acp {
                kinds.insert(executor.kind);
                if let Some(name) = &executor.name {
                    if !is_executor_name(name) {
                        return Err(InventoryValidationError::InvalidExecutorName {
                            name: name.clone(),
                        });
                    }
                }
                let effective = effective_executor_name(executor.kind, executor.name.as_deref());
                if !acp_names.insert(effective.to_owned()) {
                    return Err(InventoryValidationError::DuplicateExecutorName {
                        name: effective.to_owned(),
                    });
                }
            } else {
                if let Some(name) = &executor.name {
                    return Err(InventoryValidationError::UnexpectedExecutorName {
                        kind: executor.kind.as_str(),
                        name: name.clone(),
                    });
                }
                if !kinds.insert(executor.kind) {
                    return Err(InventoryValidationError::DuplicateExecutorKind);
                }
            }
        }
        if kinds.len() > MAX_EXECUTOR_KINDS {
            return Err(InventoryValidationError::TooManyExecutorKinds {
                reported: kinds.len(),
            });
        }
        for executor in &self.executors {
            if executor.models.len() > MAX_MODELS_PER_EXECUTOR {
                return Err(InventoryValidationError::TooManyModelNames {
                    kind: executor.kind.as_str(),
                    reported: executor.models.len(),
                });
            }
            let mut models = std::collections::HashSet::with_capacity(executor.models.len());
            for model in &executor.models {
                if model.trim().is_empty() {
                    return Err(InventoryValidationError::EmptyModelName {
                        kind: executor.kind.as_str(),
                    });
                }
                if model.len() > MAX_MODEL_NAME_BYTES {
                    return Err(InventoryValidationError::ModelNameTooLong {
                        kind: executor.kind.as_str(),
                        bytes: model.len(),
                    });
                }
                if !models.insert(model) {
                    return Err(InventoryValidationError::DuplicateModelName {
                        kind: executor.kind.as_str(),
                        model: model.clone(),
                    });
                }
            }
        }
        Ok(())
    }

    /// Ordered distinct Executor kinds; the first is the default. Named ACP instances
    /// share one kind, so repeated `acp` entries yield `acp` once.
    pub fn executor_kinds(&self) -> impl Iterator<Item = ExecutorKind> + '_ {
        let mut seen = std::collections::HashSet::new();
        self.executors
            .iter()
            .map(|executor| executor.kind)
            .filter(move |kind| seen.insert(*kind))
    }

    /// Whether this inventory configures `kind`.
    pub fn has_executor(&self, kind: ExecutorKind) -> bool {
        self.executors.iter().any(|executor| executor.kind == kind)
    }

    /// The ACP Executor kind when this inventory configures an ACP instance with the
    /// effective alias `name`; `None` for any other name or kind.
    pub fn named_acp_executor(&self, name: &str) -> Option<ExecutorKind> {
        self.executors
            .iter()
            .find(|executor| {
                executor.kind == ExecutorKind::Acp
                    && effective_executor_name(executor.kind, executor.name.as_deref()) == name
            })
            .map(|executor| executor.kind)
    }

    /// The first configured Executor kind, which is the default.
    pub fn default_executor_kind(&self) -> Option<ExecutorKind> {
        self.executors.first().map(|executor| executor.kind)
    }

    /// Operator-declared model strings for `kind`; empty when absent.
    pub fn models_for(&self, kind: ExecutorKind) -> &[String] {
        self.executors
            .iter()
            .find(|executor| executor.kind == kind)
            .map_or(&[], |executor| executor.models.as_slice())
    }

    /// Enforce the encoded 256 KiB cap and the structural bounds on a reported inventory,
    /// such as the one carried by a decoded `worker.hello` frame.
    ///
    /// The frame has no raw bytes for the inventory alone, so this re-encodes it in the
    /// canonical wire shape and measures that.
    pub fn validate_bounded(&self) -> Result<(), InventoryValidationError> {
        let encoded = serde_json::to_vec(self).map_err(InventoryValidationError::Encode)?;
        if encoded.len() > MAX_INVENTORY_BYTES {
            return Err(InventoryValidationError::TooLarge {
                reported: encoded.len(),
            });
        }
        self.validate()
    }
}

/// Whether `name` matches the capability name format `[a-z0-9][a-z0-9-]*` (≤ 32 chars).
pub fn is_capability_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some((first, rest)) = bytes.split_first() else {
        return false;
    };
    name.len() <= 32
        && (first.is_ascii_lowercase() || first.is_ascii_digit())
        && rest
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

#[derive(Debug, thiserror::Error)]
pub enum InventoryValidationError {
    #[error("inventory reports {reported} slots, maximum is {MAX_SLOTS}")]
    TooManySlots { reported: u16 },
    #[error("inventory reports {reported} capabilities, maximum is {MAX_WORKER_CAPABILITIES}")]
    TooManyCapabilities { reported: usize },
    #[error("inventory capability name {0:?} is not a valid capability name")]
    InvalidCapabilityName(String),
    #[error("inventory reports no Executor kind while it has Slots")]
    NoExecutorKind,
    #[error("inventory reports {reported} Executors, maximum is {MAX_EXECUTOR_INSTANCES}")]
    TooManyExecutors { reported: usize },
    #[error("inventory reports {reported} Executor kinds, maximum is {MAX_EXECUTOR_KINDS}")]
    TooManyExecutorKinds { reported: usize },
    #[error("inventory reports a duplicate Executor kind")]
    DuplicateExecutorKind,
    #[error("inventory names Executor {name:?} more than once")]
    DuplicateExecutorName { name: String },
    #[error("inventory Executor name {name:?} is not a valid lowercase alias")]
    InvalidExecutorName { name: String },
    #[error("inventory Executor kind {kind:?} must not declare a name ({name:?})")]
    UnexpectedExecutorName { kind: &'static str, name: String },
    #[error("inventory Executor {kind:?} declares an empty model name")]
    EmptyModelName { kind: &'static str },
    #[error("inventory Executor {kind:?} declares {reported} model names, maximum is {MAX_MODELS_PER_EXECUTOR}")]
    TooManyModelNames { kind: &'static str, reported: usize },
    #[error("inventory Executor {kind:?} declares a model name of {bytes} bytes, maximum is {MAX_MODEL_NAME_BYTES}")]
    ModelNameTooLong { kind: &'static str, bytes: usize },
    #[error("inventory Executor {kind:?} declares the model {model:?} more than once")]
    DuplicateModelName { kind: &'static str, model: String },
    #[error("inventory is {reported} bytes, maximum is {MAX_INVENTORY_BYTES}")]
    TooLarge { reported: usize },
    #[error("inventory could not be encoded")]
    Encode(#[source] serde_json::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn inventory() -> WorkerInventory {
        WorkerInventory {
            slots: 4,
            capabilities: vec!["docker".into(), "homelab-net".into()],
            os_family: Some(OsFamily::Linux),
            executors: vec![
                ExecutorInventory {
                    kind: ExecutorKind::Claude,
                    name: None,
                    models: vec!["claude-sonnet-5-5".into(), "claude-opus-5-5".into()],
                },
                ExecutorInventory {
                    kind: ExecutorKind::Codex,
                    name: None,
                    models: Vec::new(),
                },
                ExecutorInventory {
                    kind: ExecutorKind::Process,
                    name: None,
                    models: Vec::new(),
                },
            ],
        }
    }

    #[test]
    fn inventory_round_trips_camel_case_and_closed_kinds() {
        let value = serde_json::to_value(inventory()).unwrap();
        assert_eq!(value["slots"], 4);
        assert_eq!(value["osFamily"], "linux");
        assert_eq!(value["capabilities"][1], "homelab-net");
        assert_eq!(value["executors"][0]["kind"], "claude");
        assert_eq!(value["executors"][0]["models"][0], "claude-sonnet-5-5");
        assert_eq!(value["executors"][1]["kind"], "codex");
        assert_eq!(value["executors"][1]["models"], json!([]));
        assert_eq!(
            serde_json::from_value::<WorkerInventory>(value).unwrap(),
            inventory()
        );
        for dead in ["Workflow", "claude-code", ""] {
            assert!(serde_json::from_value::<ExecutorKind>(json!(dead)).is_err());
        }
        assert_eq!(
            serde_json::from_value::<ExecutorKind>(json!("acp")).unwrap(),
            ExecutorKind::Acp
        );
    }

    #[test]
    fn unknown_inventory_fields_are_rejected() {
        let raw = r#"{"slots":1,"executors":[{"kind":"claude"}],"unknownField":true}"#;
        assert!(serde_json::from_str::<WorkerInventory>(raw).is_err());
        let raw = r#"{"slots":1,"executors":[{"kind":"claude","unknownModel":[]}]}"#;
        assert!(serde_json::from_str::<WorkerInventory>(raw).is_err());
    }

    #[test]
    fn executor_helpers_preserve_order_and_association() {
        let inventory = inventory();
        assert_eq!(
            inventory.executor_kinds().collect::<Vec<_>>(),
            vec![
                ExecutorKind::Claude,
                ExecutorKind::Codex,
                ExecutorKind::Process
            ]
        );
        assert_eq!(
            inventory.default_executor_kind(),
            Some(ExecutorKind::Claude)
        );
        assert!(inventory.has_executor(ExecutorKind::Codex));
        assert!(!inventory.has_executor(ExecutorKind::Pi));
        assert_eq!(
            inventory.models_for(ExecutorKind::Claude),
            ["claude-sonnet-5-5", "claude-opus-5-5"]
        );
        assert!(inventory.models_for(ExecutorKind::Pi).is_empty());
    }

    #[test]
    fn validate_enforces_slot_and_kind_bounds() {
        assert!(inventory().validate().is_ok());
        let mut too_many = inventory();
        too_many.slots = 257;
        assert!(too_many.validate().is_err());
        let mut no_executor = inventory();
        no_executor.executors.clear();
        assert!(no_executor.validate().is_err());
        let mut duplicate = inventory();
        duplicate.executors = vec![
            ExecutorInventory {
                kind: ExecutorKind::Pi,
                name: None,
                models: Vec::new(),
            },
            ExecutorInventory {
                kind: ExecutorKind::Pi,
                name: None,
                models: Vec::new(),
            },
        ];
        assert!(duplicate.validate().is_err());
        let empty = WorkerInventory {
            slots: 0,
            capabilities: Vec::new(),
            executors: Vec::new(),
            os_family: None,
        };
        assert!(empty.validate().is_ok());
    }

    #[test]
    fn validate_rejects_empty_and_duplicate_model_names() {
        for bad in ["", "   "] {
            let mut invalid = inventory();
            invalid.executors[0].models = vec![bad.into()];
            assert!(invalid.validate().is_err(), "{bad:?} must be rejected");
        }
        let mut duplicate = inventory();
        duplicate.executors[0].models = vec!["same".into(), "same".into()];
        assert!(duplicate.validate().is_err());
        let mut empty_models = inventory();
        empty_models.executors[0].models.clear();
        assert!(empty_models.validate().is_ok());
    }

    #[test]
    fn validate_bounds_the_model_count_and_name_size() {
        let mut at_limit = inventory();
        at_limit.executors[0].models = (0..MAX_MODELS_PER_EXECUTOR)
            .map(|index| format!("m{index}"))
            .collect();
        assert!(at_limit.validate().is_ok());

        let mut too_many = at_limit.clone();
        too_many.executors[0].models.push("one-more".into());
        assert!(matches!(
            too_many.validate(),
            Err(InventoryValidationError::TooManyModelNames { reported: 33, .. })
        ));

        let mut longest = inventory();
        longest.executors[0].models = vec!["m".repeat(MAX_MODEL_NAME_BYTES)];
        assert!(longest.validate().is_ok());
        // The bound is byte length: one multi-byte character can be 2 bytes.
        longest.executors[0].models = vec!["é".repeat(MAX_MODEL_NAME_BYTES / 2)];
        assert!(longest.validate().is_ok());

        let mut too_long = inventory();
        too_long.executors[0].models = vec!["m".repeat(MAX_MODEL_NAME_BYTES + 1)];
        assert!(matches!(
            too_long.validate(),
            Err(InventoryValidationError::ModelNameTooLong { bytes: 129, .. })
        ));
        too_long.executors[0].models = vec!["é".repeat(MAX_MODEL_NAME_BYTES / 2 + 1)];
        assert!(matches!(
            too_long.validate(),
            Err(InventoryValidationError::ModelNameTooLong { bytes: 130, .. })
        ));
    }

    #[test]
    fn bounded_validation_rejects_an_over_cap_encoded_inventory() {
        let valid = inventory();
        assert!(valid.validate_bounded().is_ok());
        let mut oversized = inventory();
        oversized.executors[0].models = vec!["m".repeat(MAX_INVENTORY_BYTES)];
        assert!(matches!(
            oversized.validate_bounded(),
            Err(InventoryValidationError::TooLarge { .. })
        ));
        // Structural bounds still apply to a parsed inventory that fits the byte cap.
        let mut too_many = inventory();
        too_many.executors[0].models = (0..=MAX_MODELS_PER_EXECUTOR)
            .map(|index| format!("m{index}"))
            .collect();
        assert!(matches!(
            too_many.validate_bounded(),
            Err(InventoryValidationError::TooManyModelNames { .. })
        ));
    }

    #[test]
    fn validate_enforces_capability_count_and_name_format() {
        let mut too_many = inventory();
        too_many.capabilities = (0..17).map(|i| format!("cap-{i}")).collect();
        assert!(too_many.validate().is_err());
        for bad in ["Docker", "docker_net", "-leading", "a.b", ""] {
            let mut invalid = inventory();
            invalid.capabilities = vec![bad.into()];
            assert!(invalid.validate().is_err(), "{bad:?} must be rejected");
        }
        let mut long = inventory();
        long.capabilities = vec!["a".repeat(33)];
        assert!(long.validate().is_err());
    }

    #[test]
    fn os_family_is_optional_bounded_and_canonical() {
        let raw = r#"{"slots":0,"executors":[]}"#;
        let missing: WorkerInventory = serde_json::from_str(raw).unwrap();
        assert_eq!(missing.os_family, None);
        assert_eq!(
            serde_json::to_value(missing).unwrap()["osFamily"],
            serde_json::Value::Null
        );

        for (token, family) in [
            ("linux", OsFamily::Linux),
            ("macos", OsFamily::Macos),
            ("windows", OsFamily::Windows),
            ("android", OsFamily::Android),
            ("ios", OsFamily::Ios),
        ] {
            assert_eq!(OsFamily::parse(token), Some(family));
            assert_eq!(family.as_str(), token);
            let raw = format!(r#"{{"slots":0,"executors":[],"osFamily":"{}"}}"#, token);
            let decoded: WorkerInventory = serde_json::from_str(&raw).unwrap();
            assert_eq!(decoded.os_family, Some(family));
        }
        let unknown = r#"{"slots":0,"executors":[],"osFamily":"solaris"}"#;
        assert!(serde_json::from_str::<WorkerInventory>(unknown).is_err());
    }
    #[test]
    fn named_acp_instances_share_a_kind_and_require_unique_effective_names() {
        let mut named = inventory();
        named.executors = vec![
            ExecutorInventory {
                kind: ExecutorKind::Acp,
                name: Some("dsh".into()),
                models: vec!["deepseek-chat".into()],
            },
            ExecutorInventory {
                kind: ExecutorKind::Acp,
                name: Some("opencode".into()),
                models: vec!["anthropic/claude-sonnet-4".into()],
            },
        ];
        assert!(named.validate().is_ok());
        assert_eq!(
            named.executor_kinds().collect::<Vec<_>>(),
            vec![ExecutorKind::Acp]
        );
        assert_eq!(
            named.named_acp_executor("opencode"),
            Some(ExecutorKind::Acp)
        );
        assert_eq!(named.named_acp_executor("missing"), None);
        let value = serde_json::to_value(&named).unwrap();
        assert_eq!(value["executors"][0]["name"], "dsh");
        assert_eq!(
            serde_json::from_value::<WorkerInventory>(value).unwrap(),
            named
        );

        // An unnamed single acp and a named one with a distinct effective name coexist;
        // a second unnamed (or explicitly `acp`) instance collides.
        let mut compatible = inventory();
        compatible.executors = vec![
            ExecutorKind::Acp.into(),
            ExecutorInventory {
                kind: ExecutorKind::Acp,
                name: Some("dsh".into()),
                models: Vec::new(),
            },
        ];
        assert!(compatible.validate().is_ok());
        assert_eq!(
            compatible.named_acp_executor("acp"),
            Some(ExecutorKind::Acp)
        );
        let mut duplicate = compatible.clone();
        duplicate.executors.push(ExecutorInventory {
            kind: ExecutorKind::Acp,
            name: Some("acp".into()),
            models: Vec::new(),
        });
        assert!(matches!(
            duplicate.validate(),
            Err(InventoryValidationError::DuplicateExecutorName { .. })
        ));

        let mut non_acp_name = inventory();
        non_acp_name.executors[0].name = Some("named".into());
        assert!(matches!(
            non_acp_name.validate(),
            Err(InventoryValidationError::UnexpectedExecutorName { .. })
        ));
    }
}
