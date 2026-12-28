use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use super::CompletionPolicy;
use crate::id::WorkerId;
use crate::inventory::{ExecutorKind, WorkerInventory};

/// Routing constraints; capabilities and Slot choice are hard, the rest are soft.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskRouting {
    #[serde(default)]
    pub required_capabilities: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_optional_worker_id")]
    pub preferred_worker_id: Option<WorkerId>,
    pub preferred_executor_kind: Option<ExecutorKind>,
    /// Optional soft preference for a named `acp` Executor instance; never blocks a claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_executor_name: Option<String>,
}

fn deserialize_optional_worker_id<'de, D>(deserializer: D) -> Result<Option<WorkerId>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<String>::deserialize(deserializer)? {
        None => Ok(None),
        Some(raw) => crate::api::parse_preferred_worker_id(raw)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

impl TaskRouting {
    /// Whether a Worker with this inventory satisfies the configured eligibility predicate:
    /// it has configured Slot capacity (`slots > 0`), reports every required capability, and
    /// configures at least one Executor kind compatible with `policy`. This is not live free
    /// capacity; busy Slots are Worker-local, and no Slot is reserved. Soft preferences never
    /// affect this.
    pub fn is_supported_by(&self, inventory: &WorkerInventory, policy: CompletionPolicy) -> bool {
        inventory.slots > 0
            && self
                .required_capabilities
                .iter()
                .all(|required| inventory.capabilities.contains(required))
            && policy.compatible_kinds(inventory).next().is_some()
    }
}

/// Execution hints passed through to the Harness without Hub interpretation.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskExecution {
    /// Absent means the Harness default; an explicit value passes through unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_model: Option<String>,
    pub timeout_seconds: Option<u64>,
    /// When the Worker begins closing the live native execution. Omitted means `auto`.
    #[serde(default, skip_serializing_if = "CompletionPolicy::is_auto")]
    pub completion_policy: CompletionPolicy,
    #[serde(default)]
    pub parameters: serde_json::Map<String, serde_json::Value>,
}

impl fmt::Debug for TaskExecution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskExecution")
            .field("timeout_seconds", &self.timeout_seconds)
            .field("completion_policy", &self.completion_policy)
            .field("parameter_count", &self.parameters.len())
            .finish_non_exhaustive()
    }
}
