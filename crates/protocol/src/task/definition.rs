use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use super::{Dependency, TaskExecution, TaskHandle, TaskPriority, TaskRouting};
use crate::id::{SpaceId, TaskId};
use crate::inventory::WorkerInventory;

/// Wire-presence facts needed only by submit-time Role resolution.
///
/// These are never serialized and compare equal so a stored definition reconstructed from
/// JSON equals the submitted definition it came from.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TaskDefinitionPresence {
    pub space_id: bool,
    pub priority: bool,
    pub routing_required_capabilities: bool,
    pub routing_preferred_worker_id: bool,
    pub routing_preferred_executor_kind: bool,
    pub routing_preferred_executor_name: bool,
    pub execution_preferred_model: bool,
    pub execution_timeout_seconds: bool,
    pub execution_completion_policy: bool,
    pub execution_parameters: bool,
}

impl PartialEq for TaskDefinitionPresence {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for TaskDefinitionPresence {}

impl TaskDefinitionPresence {
    /// Mark every Role-resolvable field as explicitly present, as on a resolved snapshot.
    pub fn all_present() -> Self {
        Self {
            space_id: true,
            priority: true,
            routing_required_capabilities: true,
            routing_preferred_worker_id: true,
            routing_preferred_executor_kind: true,
            routing_preferred_executor_name: true,
            execution_preferred_model: true,
            execution_timeout_seconds: true,
            execution_completion_policy: true,
            execution_parameters: true,
        }
    }
}

/// A concrete wire definition; field presence is captured separately from the raw JSON keys.
#[derive(Deserialize)]
#[serde(
    rename_all = "camelCase",
    deny_unknown_fields,
    bound(deserialize = "R: serde::de::DeserializeOwned")
)]
struct TaskDefinitionSeed<R> {
    client_ref: Option<String>,
    parent_task_id: Option<R>,
    source_task_id: Option<TaskId>,
    #[serde(default)]
    dependencies: Vec<Dependency<R>>,
    #[serde(default = "default_space_id")]
    space_id: SpaceId,
    #[serde(default)]
    priority: Option<TaskPriority>,
    #[serde(default)]
    tags: Vec<String>,
    title: String,
    #[serde(default)]
    prompt: String,
    input: Option<serde_json::Value>,
    expected_output: Option<serde_json::Value>,
    #[serde(default)]
    external_references: Vec<String>,
    #[serde(default)]
    routing: TaskRouting,
    #[serde(default)]
    execution: TaskExecution,
    #[serde(default)]
    metadata: serde_json::Map<String, serde_json::Value>,
    role: Option<String>,
    handle: Option<TaskHandle>,
}

fn presence_from_value(value: &serde_json::Value) -> TaskDefinitionPresence {
    let field = |key| value.get(key).is_some();
    let nested = |parent, key| value.get(parent).and_then(|value| value.get(key)).is_some();
    TaskDefinitionPresence {
        space_id: field("spaceId"),
        priority: value.get("priority").is_some_and(|value| !value.is_null()),
        routing_required_capabilities: nested("routing", "requiredCapabilities"),
        routing_preferred_worker_id: nested("routing", "preferredWorkerId"),
        routing_preferred_executor_kind: nested("routing", "preferredExecutorKind"),
        routing_preferred_executor_name: nested("routing", "preferredExecutorName"),
        execution_preferred_model: nested("execution", "preferredModel"),
        execution_timeout_seconds: nested("execution", "timeoutSeconds"),
        execution_completion_policy: nested("execution", "completionPolicy"),
        execution_parameters: nested("execution", "parameters"),
    }
}

impl<R> TaskDefinitionSeed<R> {
    fn resolve(self, presence: TaskDefinitionPresence) -> Result<TaskDefinition<R>, String> {
        let role = self
            .role
            .map(|raw| {
                crate::role::RoleName::new(raw).map_err(|error| format!("invalid `role`: {error}"))
            })
            .transpose()?;
        Ok(TaskDefinition {
            client_ref: self.client_ref,
            parent_task_id: self.parent_task_id,
            source_task_id: self.source_task_id,
            dependencies: self.dependencies,
            space_id: self.space_id,
            priority: self.priority.unwrap_or_default(),
            tags: self.tags,
            title: self.title,
            prompt: self.prompt,
            input: self.input,
            expected_output: self.expected_output,
            external_references: self.external_references,
            routing: self.routing,
            execution: self.execution,
            metadata: self.metadata,
            role,
            handle: self.handle,
            presence,
        })
    }
}

/// Immutable client-supplied fields; Hub owns identity, status, and timestamps.
///
/// The reference parameter is `TaskId` for submitted definitions and `TaskReference` for
/// raw bundle entries, whose parent and dependency fields may name a bundle-local `clientRef`.
#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", bound(serialize = "R: Serialize"))]
pub struct TaskDefinition<R = TaskId> {
    pub client_ref: Option<String>,
    pub parent_task_id: Option<R>,
    pub source_task_id: Option<TaskId>,
    #[serde(default)]
    pub dependencies: Vec<Dependency<R>>,
    #[serde(default = "default_space_id")]
    pub space_id: SpaceId,
    /// Claim ordering priority; omitted means `normal`.
    #[serde(default, skip_serializing_if = "TaskPriority::is_normal")]
    pub priority: TaskPriority,
    #[serde(default)]
    pub tags: Vec<String>,
    pub title: String,
    /// May be omitted or the empty string while a `draft` has captured only its title; a
    /// released Task requires a non-blank prompt.
    #[serde(default)]
    pub prompt: String,
    pub input: Option<serde_json::Value>,
    pub expected_output: Option<serde_json::Value>,
    #[serde(default)]
    pub external_references: Vec<String>,
    #[serde(default)]
    pub routing: TaskRouting,
    #[serde(default)]
    pub execution: TaskExecution,
    #[serde(default)]
    pub metadata: serde_json::Map<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<crate::role::RoleName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<TaskHandle>,
    #[serde(skip)]
    pub presence: TaskDefinitionPresence,
}

impl<R: fmt::Debug> fmt::Debug for TaskDefinition<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskDefinition")
            .field("priority", &self.priority)
            .field("prompt_bytes", &self.prompt.len())
            .field("dependency_count", &self.dependencies.len())
            .finish_non_exhaustive()
    }
}

impl<'de, R> Deserialize<'de> for TaskDefinition<R>
where
    R: serde::de::DeserializeOwned,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let presence = presence_from_value(&value);
        let seed: TaskDefinitionSeed<R> =
            serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        seed.resolve(presence).map_err(serde::de::Error::custom)
    }
}

impl<R> TaskDefinition<R> {
    /// The configured eligibility predicate for this definition's routing and completion
    /// policy: configured Slot capacity, every required capability, and a compatible
    /// Executor kind. Shared by wakeup, claim admission, eligibility diagnostics and the
    /// Admin `claimableTaskIds` projection so they can never disagree.
    pub fn is_supported_by(&self, inventory: &WorkerInventory) -> bool {
        self.routing
            .is_supported_by(inventory, self.execution.completion_policy)
    }
}

impl<R: Serialize> TaskDefinition<R> {
    /// Serialize a Task submission request while preserving which Role-resolvable fields the
    /// caller actually sent. Omitted fields stay absent so Hub can resolve Role defaults;
    /// an explicitly supplied default (for example completionPolicy auto) stays present.
    pub fn submission_json(&self) -> serde_json::Value {
        let mut value = serde_json::to_value(self).expect("TaskDefinition always serializes");
        if self.role.is_none() {
            return value;
        }
        let Some(object) = value.as_object_mut() else {
            return value;
        };
        remove_absent(object, "spaceId", self.presence.space_id);
        if self.presence.priority {
            object.insert(
                "priority".into(),
                serde_json::Value::String(self.priority.as_str().to_string()),
            );
        } else {
            object.remove("priority");
        }
        let routing_empty = match object
            .get_mut("routing")
            .and_then(serde_json::Value::as_object_mut)
        {
            Some(routing) => {
                remove_absent(
                    routing,
                    "requiredCapabilities",
                    self.presence.routing_required_capabilities,
                );
                remove_absent(
                    routing,
                    "preferredWorkerId",
                    self.presence.routing_preferred_worker_id,
                );
                remove_absent(
                    routing,
                    "preferredExecutorKind",
                    self.presence.routing_preferred_executor_kind,
                );
                if self.presence.routing_preferred_executor_name {
                    if self.routing.preferred_executor_name.is_none() {
                        routing.insert("preferredExecutorName".into(), serde_json::Value::Null);
                    }
                } else {
                    routing.remove("preferredExecutorName");
                }
                routing.is_empty()
            }
            None => false,
        };
        if routing_empty {
            object.remove("routing");
        }
        let execution_empty = match object
            .get_mut("execution")
            .and_then(serde_json::Value::as_object_mut)
        {
            Some(execution) => {
                if self.presence.execution_preferred_model {
                    if self.execution.preferred_model.is_none() {
                        execution.insert("preferredModel".into(), serde_json::Value::Null);
                    }
                } else {
                    execution.remove("preferredModel");
                }
                if self.presence.execution_completion_policy {
                    execution.insert(
                        "completionPolicy".into(),
                        serde_json::Value::String(
                            self.execution.completion_policy.as_str().to_string(),
                        ),
                    );
                } else {
                    execution.remove("completionPolicy");
                }
                remove_absent(
                    execution,
                    "timeoutSeconds",
                    self.presence.execution_timeout_seconds,
                );
                remove_absent(execution, "parameters", self.presence.execution_parameters);
                execution.is_empty()
            }
            None => false,
        };
        if execution_empty {
            object.remove("execution");
        }
        value
    }
}

fn remove_absent(map: &mut serde_json::Map<String, serde_json::Value>, key: &str, present: bool) {
    if !present {
        map.remove(key);
    }
}

/// The default Space for a Task definition that omits `spaceId`.
pub fn default_space_id() -> SpaceId {
    SpaceId::new("general")
}
