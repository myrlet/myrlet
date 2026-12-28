//! Tri-state update wire DTOs for unclaimed Task edits and routing/execution settings.

use serde::{Deserialize, Deserializer, Serialize};

use crate::id::{SpaceId, WorkerId};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskRoutingUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_capabilities: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "present_preferred_worker_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferred_worker_id: Option<Option<WorkerId>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferred_executor_kind: Option<Option<crate::ExecutorKind>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferred_executor_name: Option<Option<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskExecutionUpdate {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferred_model: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub timeout_seconds: Option<Option<u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_policy: Option<crate::CompletionPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Fields a principal with authority may still change while a Task is unclaimed: every
/// `TaskDefinition` field except `parentTaskId`, `sourceTaskId`, and `clientRef`, which are
/// immutable (`deny_unknown_fields` rejects them). An absent field is left unchanged;
/// `input` / `expectedOutput` distinguish absent from an explicit `null` that clears them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingTaskUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<Vec<crate::Dependency>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<SpaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<crate::TaskPriority>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub input: Option<Option<serde_json::Value>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_output: Option<Option<serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_references: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing: Option<TaskRoutingUpdate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<TaskExecutionUpdate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub handle: Option<Option<crate::TaskHandle>>,
}

/// A present field (even `null`) deserializes to `Some(..)`, so an explicit `null` stays
/// distinguishable from an omitted field. Shared by every optional tri-state wire field.
pub(crate) fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Parse one wire `preferredWorkerId`, keeping the wire field name in its error.
pub(crate) fn parse_preferred_worker_id(raw: String) -> Result<WorkerId, String> {
    WorkerId::new(raw).map_err(|error| format!("invalid `preferredWorkerId`: {error}"))
}

/// The tri-state `preferredWorkerId` update keeps the body field name in its error.
pub(crate) fn present_preferred_worker_id<'de, D>(
    deserializer: D,
) -> Result<Option<Option<WorkerId>>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<String>::deserialize(deserializer)? {
        None => Ok(Some(None)),
        Some(raw) => parse_preferred_worker_id(raw)
            .map(|id| Some(Some(id)))
            .map_err(serde::de::Error::custom),
    }
}
