//! Worker-reported scheduling inventory presented in `worker.hello` (`worker-protocol.md`).
//!
//! The inventory is flat and latest-only: a Slot count, capability names chosen from the
//! Hub [capability list](crate::capability), and the Worker's ordered Executor kinds. It
//! carries no revision, host telemetry, availability state, or advisory capacity.

use serde::{Deserialize, Serialize};

use crate::id::MAX_SLOTS;

/// Maximum accepted encoded `worker.hello` inventory size (256 KiB).
pub const MAX_INVENTORY_BYTES: usize = 256 * 1024;
/// Maximum capability names one Worker may report.
pub const MAX_WORKER_CAPABILITIES: usize = 16;
/// Maximum configured Executor kinds on one Worker.
pub const MAX_EXECUTOR_KINDS: usize = 4;

/// One configured Harness adapter kind; the plain `process` adapter is not a production Harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutorKind {
    Claude,
    Codex,
    Pi,
    Process,
}

impl ExecutorKind {
    /// Canonical wire token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Pi => "pi",
            Self::Process => "process",
        }
    }

    /// Parse the canonical wire token; anything else is refused.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "pi" => Some(Self::Pi),
            "process" => Some(Self::Process),
            _ => None,
        }
    }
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
    /// Ordered Executor kinds; the first configured kind is the default. Ordered, unique.
    pub executor_kinds: Vec<ExecutorKind>,
}

impl WorkerInventory {
    /// Enforce the flat inventory bounds and reject an unordered or duplicated kind list.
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
        if self.executor_kinds.is_empty() && self.slots > 0 {
            return Err(InventoryValidationError::NoExecutorKind);
        }
        if self.executor_kinds.len() > MAX_EXECUTOR_KINDS {
            return Err(InventoryValidationError::TooManyExecutorKinds {
                reported: self.executor_kinds.len(),
            });
        }
        let mut seen = std::collections::HashSet::with_capacity(self.executor_kinds.len());
        if self.executor_kinds.iter().any(|kind| !seen.insert(*kind)) {
            return Err(InventoryValidationError::DuplicateExecutorKind);
        }
        Ok(())
    }

    /// Parse a reported inventory, applying the 256 KiB byte cap and structural bounds.
    pub fn parse_bounded(bytes: &[u8]) -> Result<Self, InventoryValidationError> {
        if bytes.len() > MAX_INVENTORY_BYTES {
            return Err(InventoryValidationError::TooLarge {
                reported: bytes.len(),
            });
        }
        let inventory: Self =
            serde_json::from_slice(bytes).map_err(InventoryValidationError::InvalidJson)?;
        inventory.validate()?;
        Ok(inventory)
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
    #[error("inventory reports {reported} Executor kinds, maximum is {MAX_EXECUTOR_KINDS}")]
    TooManyExecutorKinds { reported: usize },
    #[error("inventory reports a duplicate Executor kind")]
    DuplicateExecutorKind,
    #[error("inventory is {reported} bytes, maximum is {MAX_INVENTORY_BYTES}")]
    TooLarge { reported: usize },
    #[error("inventory is not valid JSON")]
    InvalidJson(#[source] serde_json::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn inventory() -> WorkerInventory {
        WorkerInventory {
            slots: 4,
            capabilities: vec!["docker".into(), "homelab-net".into()],
            executor_kinds: vec![ExecutorKind::Claude, ExecutorKind::Process],
        }
    }

    #[test]
    fn inventory_round_trips_camel_case_and_closed_kinds() {
        let value = serde_json::to_value(inventory()).unwrap();
        assert_eq!(value["slots"], 4);
        assert_eq!(value["capabilities"][1], "homelab-net");
        assert_eq!(value["executorKinds"][0], "claude");
        assert_eq!(value["executorKinds"][1], "process");
        assert_eq!(
            serde_json::from_value::<WorkerInventory>(value).unwrap(),
            inventory()
        );
        for dead in ["Workflow", "claude-code", ""] {
            assert!(serde_json::from_value::<ExecutorKind>(json!(dead)).is_err());
        }
    }

    #[test]
    fn removed_inventory_fields_are_rejected() {
        let raw = r#"{"slots":1,"executorKinds":["claude"],"revision":2,
            "observedAtMs":0,"host":{"os":"linux","arch":"x86_64","deploymentMode":"native"}}"#;
        assert!(serde_json::from_str::<WorkerInventory>(raw).is_err());
        assert!(serde_json::from_str::<WorkerInventory>(
            r#"{"slots":1,"executorKinds":["claude"],"extra":true}"#
        )
        .is_err());
    }

    #[test]
    fn validate_enforces_slot_and_kind_bounds() {
        assert!(inventory().validate().is_ok());
        let mut too_many = inventory();
        too_many.slots = 257;
        assert!(too_many.validate().is_err());
        let mut no_executor = inventory();
        no_executor.executor_kinds.clear();
        assert!(no_executor.validate().is_err());
        let mut duplicate = inventory();
        duplicate.executor_kinds = vec![ExecutorKind::Pi, ExecutorKind::Pi];
        assert!(duplicate.validate().is_err());
        let empty = WorkerInventory {
            slots: 0,
            capabilities: Vec::new(),
            executor_kinds: Vec::new(),
        };
        assert!(empty.validate().is_ok());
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
    fn bounded_parse_enforces_the_byte_cap_before_parsing() {
        let valid = serde_json::to_vec(&inventory()).unwrap();
        assert_eq!(WorkerInventory::parse_bounded(&valid).unwrap(), inventory());
        let oversized = vec![b' '; MAX_INVENTORY_BYTES + 1];
        assert!(matches!(
            WorkerInventory::parse_bounded(&oversized),
            Err(InventoryValidationError::TooLarge { .. })
        ));
        assert!(
            WorkerInventory::parse_bounded(br#"{"slots":257,"executorKinds":["pi"]}"#).is_err()
        );
    }
}
