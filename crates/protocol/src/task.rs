//! Durable Task domain types: the ten-state lifecycle, immutable definition, and Hub record.
//!
//! A Task carries its own claim (Worker, Slot, Executor kind, cancel state), its derived
//! Round aggregates, its Result deliverable, and its run record (`task-model.md`). Rounds
//! themselves are owned by [`crate::round`]; the Task never stores a Task-level Progress,
//! Usage, or Round count.

use crate::activity::RunRecord;
use crate::deliverable::Deliverable;
use crate::id::{is_space_id, SlotId, SpaceId, TaskId, WorkerId};
use crate::inventory::{ExecutorKind, WorkerInventory};
use crate::round::RoundStats;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

/// How long a terminal Task stays unarchived before the Hub marks it Archived.
pub const TASK_ARCHIVE_AFTER_TERMINAL_MS: i64 = 24 * 60 * 60 * 1_000;
/// How long a Worker keeps its Task runtime directory after the Hub's archive stamp.
pub const TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS: i64 = 72 * 60 * 60 * 1_000;

pub const MAX_TITLE_CHARS: usize = 256;
pub const MAX_PROMPT_BYTES: usize = 64 * 1024;
pub const MAX_TAGS: usize = 64;
pub const MAX_TAG_CHARS: usize = 64;
pub const MAX_DEPENDENCIES: usize = 64;
pub const MAX_EXTERNAL_REFERENCES: usize = 32;
/// Upper bound on the optional immutable `clientRef` correlation string, in bytes.
pub const MAX_CLIENT_REF_BYTES: usize = 128;
/// Upper bound on the soft `execution.preferredModel` string, in bytes; matches the
/// reported model-name bound.
pub const MAX_PREFERRED_MODEL_BYTES: usize = 128;
pub const MAX_TASK_HANDLE_CHARS: usize = 32;
/// Handles that would shadow reserved Space Chat routing names.
pub const RESERVED_TASK_HANDLES: &[&str] = &["owner", "admin", "all", "task"];

/// Validation failure for a Task handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct InvalidTaskHandle(&'static str);

/// Whether `raw` is a syntactically valid Task handle, without checking reserved words.
pub fn is_task_handle_format(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    let Some(&last) = bytes.last() else {
        return false;
    };
    bytes.len() <= MAX_TASK_HANDLE_CHARS
        && first.is_ascii_alphanumeric()
        && last.is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

/// Whether `raw` is a valid, non-reserved readable Task handle.
pub fn is_task_handle(raw: &str) -> bool {
    is_task_handle_format(raw) && !RESERVED_TASK_HANDLES.contains(&raw)
}

/// A validated readable Task handle.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TaskHandle(String);

impl TaskHandle {
    pub fn new(value: impl AsRef<str>) -> Result<Self, InvalidTaskHandle> {
        let value = value.as_ref();
        if !is_task_handle_format(value) {
            return Err(InvalidTaskHandle(
                "task handle must be 1-32 lowercase ASCII letters, digits, or hyphens, starting and ending with a letter or digit",
            ));
        }
        if RESERVED_TASK_HANDLES.contains(&value) {
            return Err(InvalidTaskHandle("task handle is reserved"));
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TaskHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl AsRef<str> for TaskHandle {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for TaskHandle {
    type Err = InvalidTaskHandle;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for TaskHandle {
    type Error = InvalidTaskHandle;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl Serialize for TaskHandle {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for TaskHandle {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw)
            .map_err(|error| serde::de::Error::custom(format!("invalid `handle`: {error}")))
    }
}

/// Submission chooses the kind once. Parentage never determines it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskKind {
    #[default]
    Execution,
    Coordination,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CoordinationState {
    Pending,
    Active,
    Finished,
}

/// Flattened onto each read projection. Only executions have a lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "status", rename_all = "camelCase")]
pub enum TaskState {
    Execution(TaskStatus),
    Coordination(CoordinationState),
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Execution(status) => status.as_str(),
            Self::Coordination(CoordinationState::Pending) => "pending",
            Self::Coordination(CoordinationState::Active) => "active",
            Self::Coordination(CoordinationState::Finished) => "finished",
        }
    }
    pub fn is_terminal(self) -> bool {
        match self {
            Self::Execution(status) => status.is_terminal(),
            Self::Coordination(state) => state == CoordinationState::Finished,
        }
    }
}

/// The ten Hub-owned Task states. `finished` is ordinary completion, `failed` is an abnormal
/// termination, and `cancelled` is explicit cancellation; none is a success/failure verdict.
///
/// `draft | held | queued` are the unclaimed lifecycle; `starting | running | idle |
/// closing` are the claimed execution lifecycle, each backed by a serialized Worker
/// lifecycle report; `finished | failed | cancelled` are terminal. Coordination groups keep their
/// own derived state and never enter this enum's execution states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Draft,
    Held,
    Queued,
    Starting,
    Running,
    Idle,
    Closing,
    Finished,
    Failed,
    Cancelled,
}

impl TaskStatus {
    /// `finished`, `failed`, and `cancelled` never change again.
    ///
    /// A `draft` is not terminal: it can be edited, triggered, or cancelled.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Finished | Self::Failed | Self::Cancelled)
    }

    /// Whether this state holds the Task's one claim and Slot: `starting`, `running`,
    /// `idle`, or `closing`.
    pub fn is_claimed(&self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Running | Self::Idle | Self::Closing
        )
    }

    /// Whether Hub may move a Task directly from `self` to `next`.
    ///
    /// Submission moves a Task straight to `queued` when its prerequisites are already
    /// `finished`, and leaves it `held` otherwise. An explicit manual trigger releases a
    /// `draft` to `queued` or `held` by the same readiness rule. A committed claim moves a
    /// `queued` Task to `starting`; the serialized Worker lifecycle then opens a Round
    /// (`running`). A later Round, or Round 1 from a zero-Round `idle` Task with accepted
    /// idle input, begins directly from `idle`. An `idle` settlement returns a Manual Task
    /// to `idle` and moves an Auto Task to `closing`; an `interrupted` settlement returns
    /// either policy to `idle`, while a `terminated` settlement moves a `running` or
    /// `closing` Task to the terminal `failed` state. An edit
    /// that makes a `queued` Task wait on a non-`finished` dependency moves it back to
    /// `held`. A zero-round abnormal termination moves `starting`, `idle`, or `closing` to
    /// `failed`. Cancellation is allowed from every non-terminal state and is never
    /// overwritten. Finish is reachable only from `starting` (no launch happened), `idle`,
    /// or `closing`; a `running` Task must settle its open Round first.
    pub fn can_transition_to(&self, next: TaskStatus) -> bool {
        use TaskStatus::*;
        if next == Cancelled {
            return !self.is_terminal();
        }
        matches!(
            (self, next),
            (Draft, Held)
                | (Draft, Queued)
                | (Held, Queued)
                | (Queued, Held)
                | (Queued, Starting)
                | (Starting, Running)
                | (Starting, Idle)
                | (Starting, Closing)
                | (Starting, Finished)
                | (Starting, Failed)
                | (Running, Idle)
                | (Running, Closing)
                | (Running, Failed)
                | (Idle, Running)
                | (Idle, Closing)
                | (Idle, Finished)
                | (Idle, Failed)
                | (Closing, Failed)
                | (Closing, Finished)
        )
    }
}

wire_tokens! {
    TaskStatus {
        Draft => "draft",
        Held => "held",
        Queued => "queued",
        Starting => "starting",
        Running => "running",
        Idle => "idle",
        Closing => "closing",
        Finished => "finished",
        Failed => "failed",
        Cancelled => "cancelled",
    }
}

/// When a native Harness execution begins closing (`harness-integration.md#interactive-execution`).
///
/// `auto` (the default, including every definition that omits the field) closes on ordinary
/// native settlement. `manual` retains a usable live execution after each settled turn for
/// further Append input until an authorized graceful Close or an existing termination
/// condition. The policy is execution-level definition input; it never becomes a Task status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompletionPolicy {
    /// Close when the last native turn settles and no accepted work remains.
    #[default]
    Auto,
    /// Retain the live execution between turns for further input.
    Manual,
}

wire_tokens! {
    CompletionPolicy {
        Auto => "auto",
        Manual => "manual",
    }
}

/// Claim ordering priority (`task-model.md#task-priority`): a `high` Task is claimed before
/// a `normal` (default) one, and `normal` before `low`. Omitted on the wire means `normal`.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum TaskPriority {
    Low,
    #[default]
    Normal,
    High,
}

wire_tokens! {
    TaskPriority {
        Low => "low",
        Normal => "normal",
        High => "high",
    }
}

impl TaskPriority {
    /// Numeric rank stored in the `tasks.priority` column for claim ordering.
    pub fn rank(self) -> i64 {
        match self {
            Self::Low => 0,
            Self::Normal => 1,
            Self::High => 2,
        }
    }

    /// The priority for a stored numeric rank; an unknown rank is corrupt storage.
    pub fn from_rank(rank: i64) -> Option<Self> {
        match rank {
            0 => Some(Self::Low),
            1 => Some(Self::Normal),
            2 => Some(Self::High),
            _ => None,
        }
    }

    /// Whether `self` is the omitted/default token, so the wire omits it.
    pub(crate) fn is_normal(&self) -> bool {
        *self == Self::Normal
    }
}

impl CompletionPolicy {
    /// Whether this interactive Executor kind can honor the policy. Manual completion needs
    /// a native bidirectional interface; the plain `process` executor is non-interactive.
    pub fn supports_executor(self, kind: ExecutorKind) -> bool {
        match self {
            Self::Auto => true,
            Self::Manual => matches!(
                kind,
                ExecutorKind::Claude | ExecutorKind::Codex | ExecutorKind::Pi | ExecutorKind::Acp
            ),
        }
    }

    /// The configured Executor kinds of `inventory` that can honor this policy, in order.
    pub fn compatible_kinds(
        self,
        inventory: &WorkerInventory,
    ) -> impl Iterator<Item = ExecutorKind> + '_ {
        inventory
            .executor_kinds()
            .filter(move |kind| self.supports_executor(*kind))
    }

    /// Whether `self` is the omitted/default token, so the wire omits it.
    fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

/// Harness cancellation response relayed by a Worker; never a claim of physical termination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelState {
    Confirmed,
    Failed,
    Uncertain,
    Unsupported,
}

wire_tokens! {
    CancelState {
        Confirmed => "confirmed",
        Failed => "failed",
        Uncertain => "uncertain",
        Unsupported => "unsupported",
    }
}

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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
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

/// When a declared sibling dependency is satisfied (`task-model.md#submission-and-readiness`).
///
/// `finished` waits for the prerequisite Task to finish; `idle` waits for a durable Round
/// settled with reason `idle` or for the prerequisite to finish.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DependencyCondition {
    #[default]
    Finished,
    Idle,
}

wire_tokens! {
    DependencyCondition {
        Finished => "finished",
        Idle => "idle",
    }
}

/// One reference to a Task on the wire.
///
/// A submitted Task names a canonical Hub [`TaskId`]; inside a Task Bundle, parent and
/// sibling dependency references may instead name a bundle-local `clientRef`. Both use the
/// same JSON string shape and are resolved before persistence.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TaskReference {
    TaskId(TaskId),
    ClientRef(String),
}

impl TaskReference {
    pub fn as_str(&self) -> &str {
        match self {
            Self::TaskId(id) => id.as_str(),
            Self::ClientRef(reference) => reference,
        }
    }
}

impl Serialize for TaskReference {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for TaskReference {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(match TaskId::new(&raw) {
            Ok(id) => Self::TaskId(id),
            Err(_) => Self::ClientRef(raw),
        })
    }
}

impl std::fmt::Display for TaskReference {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl AsRef<str> for TaskReference {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

/// One declared sibling dependency and the condition that satisfies it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    deny_unknown_fields,
    bound(serialize = "R: Serialize", deserialize = "R: Deserialize<'de>")
)]
pub struct Dependency<R = TaskId> {
    pub task_id: R,
    /// Omitted means `finished`, preserving the original dependency contract.
    #[serde(default)]
    pub condition: DependencyCondition,
}

impl Dependency<TaskId> {
    pub fn finished(task_id: TaskId) -> Self {
        Self {
            task_id,
            condition: DependencyCondition::Finished,
        }
    }

    pub fn idle(task_id: TaskId) -> Self {
        Self {
            task_id,
            condition: DependencyCondition::Idle,
        }
    }
}

impl<R: std::fmt::Display> std::fmt::Display for Dependency<R> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.condition {
            DependencyCondition::Finished => write!(formatter, "{}", self.task_id),
            DependencyCondition::Idle => write!(formatter, "{} (idle)", self.task_id),
        }
    }
}

/// Wire-presence facts needed only by submit-time Role resolution.
///
/// These are never serialized and compare equal so a stored definition reconstructed from
/// JSON equals the submitted definition it came from.
#[derive(Debug, Clone, Default)]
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

/// Deserialize a present field as the non-null inner type; an explicit null is rejected.
fn present_non_null<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawTaskRouting {
    #[serde(default, deserialize_with = "present_non_null")]
    required_capabilities: Option<Vec<String>>,
    #[serde(default, deserialize_with = "crate::api::present_preferred_worker_id")]
    preferred_worker_id: Option<Option<WorkerId>>,
    #[serde(default, deserialize_with = "crate::api::present")]
    preferred_executor_kind: Option<Option<ExecutorKind>>,
    #[serde(default, deserialize_with = "crate::api::present")]
    preferred_executor_name: Option<Option<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawTaskExecution {
    #[serde(default, deserialize_with = "crate::api::present")]
    preferred_model: Option<Option<String>>,
    #[serde(default, deserialize_with = "crate::api::present")]
    timeout_seconds: Option<Option<u64>>,
    #[serde(default, deserialize_with = "present_non_null")]
    completion_policy: Option<CompletionPolicy>,
    #[serde(default, deserialize_with = "present_non_null")]
    parameters: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize)]
#[serde(
    rename_all = "camelCase",
    deny_unknown_fields,
    bound(deserialize = "R: Deserialize<'de>")
)]
struct TaskDefinitionWire<R> {
    #[serde(default)]
    kind: TaskKind,
    client_ref: Option<String>,
    parent_task_id: Option<R>,
    source_task_id: Option<TaskId>,
    #[serde(default)]
    dependencies: Vec<Dependency<R>>,
    #[serde(default, deserialize_with = "present_non_null")]
    space_id: Option<SpaceId>,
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
    #[serde(default, deserialize_with = "present_non_null")]
    routing: Option<RawTaskRouting>,
    #[serde(default, deserialize_with = "present_non_null")]
    execution: Option<RawTaskExecution>,
    #[serde(default)]
    metadata: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    handle: Option<TaskHandle>,
}

/// Immutable client-supplied fields; Hub owns identity, status, and timestamps.
///
/// The reference parameter is `TaskId` for submitted definitions and `TaskReference` for
/// raw bundle entries, whose parent and dependency fields may name a bundle-local `clientRef`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", bound(serialize = "R: Serialize"))]
pub struct TaskDefinition<R = TaskId> {
    #[serde(default)]
    pub kind: TaskKind,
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

impl<'de, R> Deserialize<'de> for TaskDefinition<R>
where
    R: Deserialize<'de>,
{
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = TaskDefinitionWire::<R>::deserialize(deserializer)?;
        let role = wire
            .role
            .map(|raw| {
                crate::role::RoleName::new(raw)
                    .map_err(|error| serde::de::Error::custom(format!("invalid `role`: {error}")))
            })
            .transpose()?;
        let mut presence = TaskDefinitionPresence {
            space_id: wire.space_id.is_some(),
            priority: wire.priority.is_some(),
            ..Default::default()
        };
        let mut routing = TaskRouting::default();
        if let Some(raw) = wire.routing {
            if let Some(value) = raw.required_capabilities {
                routing.required_capabilities = value;
                presence.routing_required_capabilities = true;
            }
            if let Some(value) = raw.preferred_worker_id {
                routing.preferred_worker_id = value;
                presence.routing_preferred_worker_id = true;
            }
            if let Some(value) = raw.preferred_executor_kind {
                routing.preferred_executor_kind = value;
                presence.routing_preferred_executor_kind = true;
            }
            if let Some(value) = raw.preferred_executor_name {
                routing.preferred_executor_name = value;
                presence.routing_preferred_executor_name = true;
            }
        }
        let mut execution = TaskExecution::default();
        if let Some(raw) = wire.execution {
            if let Some(value) = raw.preferred_model {
                execution.preferred_model = value;
                presence.execution_preferred_model = true;
            }
            if let Some(value) = raw.timeout_seconds {
                execution.timeout_seconds = value;
                presence.execution_timeout_seconds = true;
            }
            if let Some(value) = raw.completion_policy {
                execution.completion_policy = value;
                presence.execution_completion_policy = true;
            }
            if let Some(value) = raw.parameters {
                execution.parameters = value;
                presence.execution_parameters = true;
            }
        }
        Ok(Self {
            kind: wire.kind,
            client_ref: wire.client_ref,
            parent_task_id: wire.parent_task_id,
            source_task_id: wire.source_task_id,
            dependencies: wire.dependencies,
            space_id: wire.space_id.unwrap_or_else(default_space_id),
            priority: wire.priority.unwrap_or_default(),
            tags: wire.tags,
            title: wire.title,
            prompt: wire.prompt,
            input: wire.input,
            expected_output: wire.expected_output,
            external_references: wire.external_references,
            routing,
            execution,
            metadata: wire.metadata,
            role,
            handle: wire.handle,
            presence,
        })
    }
}

impl<R> TaskDefinition<R> {
    /// The configured eligibility predicate for this definition's routing and completion
    /// policy: configured Slot capacity, every required capability, and a compatible
    /// Executor kind. Shared by wakeup, claim admission, eligibility diagnostics and the
    /// Admin `claimableTaskIds` projection so they can never disagree.
    pub fn is_supported_by(&self, inventory: &WorkerInventory) -> bool {
        self.kind == TaskKind::Execution
            && self
                .routing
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
        if !self.presence.space_id {
            object.remove("spaceId");
        }
        if self.presence.priority {
            object.insert(
                "priority".to_string(),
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
                if !self.presence.routing_required_capabilities {
                    routing.remove("requiredCapabilities");
                }
                if !self.presence.routing_preferred_worker_id {
                    routing.remove("preferredWorkerId");
                }
                if !self.presence.routing_preferred_executor_kind {
                    routing.remove("preferredExecutorKind");
                }
                if !self.presence.routing_preferred_executor_name {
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
                    execution.insert(
                        "preferredModel".to_string(),
                        self.execution
                            .preferred_model
                            .as_ref()
                            .map_or(serde_json::Value::Null, |model| {
                                serde_json::Value::String(model.clone())
                            }),
                    );
                } else {
                    execution.remove("preferredModel");
                }
                if self.presence.execution_completion_policy {
                    execution.insert(
                        "completionPolicy".to_string(),
                        serde_json::Value::String(
                            self.execution.completion_policy.as_str().to_string(),
                        ),
                    );
                } else {
                    execution.remove("completionPolicy");
                }
                if !self.presence.execution_timeout_seconds {
                    execution.remove("timeoutSeconds");
                }
                if !self.presence.execution_parameters {
                    execution.remove("parameters");
                }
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

impl<R: AsRef<str>> TaskDefinition<R> {
    fn validate_executable(&self) -> Result<(), TaskValidationError> {
        if self.kind == TaskKind::Coordination
            && (!self.dependencies.is_empty()
                || self.priority != TaskPriority::Normal
                || self.execution != TaskExecution::default()
                || self.routing != TaskRouting::default()
                || self.role.is_some()
                || self.handle.is_some())
        {
            return Err(TaskValidationError::InvalidCoordination);
        }
        self.validate_common(self.kind == TaskKind::Execution)
    }

    fn validate_common(&self, require_prompt: bool) -> Result<(), TaskValidationError> {
        if self.title.trim().is_empty() {
            return Err(TaskValidationError::EmptyTitle);
        }
        if self.title.chars().count() > MAX_TITLE_CHARS {
            return Err(TaskValidationError::TitleTooLong);
        }
        if require_prompt && self.prompt.trim().is_empty() {
            return Err(TaskValidationError::EmptyPrompt);
        }
        if self.prompt.len() > MAX_PROMPT_BYTES {
            return Err(TaskValidationError::PromptTooLong);
        }
        if !is_space_id(self.space_id.as_str()) {
            return Err(TaskValidationError::InvalidSpace);
        }
        if let Some(client_ref) = &self.client_ref {
            if client_ref.is_empty() {
                return Err(TaskValidationError::EmptyClientRef);
            }
            if client_ref.len() > MAX_CLIENT_REF_BYTES {
                return Err(TaskValidationError::ClientRefTooLong);
            }
        }
        validate_tag_list(&self.tags)?;
        if self.dependencies.len() > MAX_DEPENDENCIES {
            return Err(TaskValidationError::TooManyDependencies);
        }
        let mut seen = HashSet::with_capacity(self.dependencies.len());
        if self
            .dependencies
            .iter()
            .any(|dep| !seen.insert(dep.task_id.as_ref()))
        {
            return Err(TaskValidationError::DuplicateDependency);
        }
        if self.external_references.len() > MAX_EXTERNAL_REFERENCES {
            return Err(TaskValidationError::TooManyExternalReferences);
        }
        if self.routing.required_capabilities.len() > crate::MAX_WORKER_CAPABILITIES {
            return Err(TaskValidationError::TooManyRequiredCapabilities);
        }
        if self
            .routing
            .required_capabilities
            .iter()
            .any(|name| !crate::is_capability_name(name))
        {
            return Err(TaskValidationError::InvalidCapability);
        }
        if let Some(name) = &self.routing.preferred_executor_name {
            if !crate::is_executor_name(name) {
                return Err(TaskValidationError::InvalidExecutorName);
            }
        }
        if let Some(model) = &self.execution.preferred_model {
            if model.len() > MAX_PREFERRED_MODEL_BYTES {
                return Err(TaskValidationError::PreferredModelTooLong);
            }
        }
        Ok(())
    }
}

impl TaskDefinition<TaskId> {
    /// The definition for a business retry: a brand-new Task repeating `source` without its
    /// submission-only `clientRef`, `role`, or `handle`, linked back through `sourceTaskId`.
    /// A Coordination Task is never retryable.
    pub fn retry_from(source: Self, source_task_id: TaskId) -> Result<Self, &'static str> {
        if source.kind == TaskKind::Coordination {
            return Err("retry requires an execution task");
        }
        Ok(Self {
            client_ref: None,
            source_task_id: Some(source_task_id),
            role: None,
            handle: None,
            ..source
        })
    }

    /// Validate an executable definition before the Hub authorizes execution.
    pub fn validate(&self) -> Result<(), TaskValidationError> {
        self.validate_executable()
    }

    /// Validate a draft definition: every bound applies, but a draft may keep a blank prompt
    /// until it is triggered. A triggered draft requires the complete executable definition.
    pub fn validate_draft(&self) -> Result<(), TaskValidationError> {
        if self.kind == TaskKind::Coordination {
            return Err(TaskValidationError::InvalidCoordination);
        }
        self.validate_common(false)
    }

    /// Validate a standalone Schedule template: a Schedule releases ordinary execution
    /// Tasks, so coordination definitions are not valid fireable templates.
    pub fn validate_schedule(&self) -> Result<(), TaskValidationError> {
        if self.kind != TaskKind::Execution {
            return Err(TaskValidationError::ScheduleRequiresExecution);
        }
        self.validate()
    }
}

impl TaskDefinition<TaskReference> {
    /// Validate one raw bundle task before local `clientRef` resolution.
    pub fn validate_bundle(&self) -> Result<(), TaskValidationError> {
        if self.role.is_some() && self.kind != TaskKind::Coordination {
            // Role resolution may compose the Named Prompt before the Hub validates the
            // resolved executable snapshot. Coordination Tasks still cannot use a Role.
            self.validate_common(false)
        } else {
            self.validate_executable()
        }
    }
}

/// Validate the shared Task/Role tag list bounds.
pub(crate) fn validate_tag_list(tags: &[String]) -> Result<(), TaskValidationError> {
    if tags.len() > MAX_TAGS {
        return Err(TaskValidationError::TooManyTags);
    }
    if tags.iter().any(|tag| tag.chars().count() > MAX_TAG_CHARS) {
        return Err(TaskValidationError::TagTooLong);
    }
    Ok(())
}

/// The default Space for a Task definition that omits `spaceId`.
pub fn default_space_id() -> SpaceId {
    SpaceId::new("general")
}

/// Rejection reasons for an invalid [`TaskDefinition`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TaskValidationError {
    #[error("coordination tasks cannot specify dependencies, routing, or execution")]
    InvalidCoordination,
    #[error("schedules require an execution task definition")]
    ScheduleRequiresExecution,
    #[error("title must not be empty")]
    EmptyTitle,
    #[error("title exceeds the maximum length")]
    TitleTooLong,
    #[error("prompt must not be empty")]
    EmptyPrompt,
    #[error("prompt exceeds the maximum size")]
    PromptTooLong,
    #[error("spaceId must match the ASCII token format")]
    InvalidSpace,
    #[error("clientRef must not be empty")]
    EmptyClientRef,
    #[error("clientRef exceeds the maximum size")]
    ClientRefTooLong,
    #[error("too many tags")]
    TooManyTags,
    #[error("tag exceeds the maximum length")]
    TagTooLong,
    #[error("too many dependencies")]
    TooManyDependencies,
    #[error("dependencies must be unique")]
    DuplicateDependency,
    #[error("too many external references")]
    TooManyExternalReferences,
    #[error("too many required capabilities")]
    TooManyRequiredCapabilities,
    #[error("invalid capability name")]
    InvalidCapability,
    #[error("routing.preferredExecutorName is not a valid lowercase Executor alias")]
    InvalidExecutorName,
    #[error("execution.preferredModel exceeds the maximum size")]
    PreferredModelTooLong,
}

/// Derived per-status counts for a Task subtree; never changes the Parent's status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeCounts {
    pub total: u64,
    pub draft: u64,
    pub held: u64,
    pub queued: u64,
    pub starting: u64,
    pub running: u64,
    pub idle: u64,
    pub closing: u64,
    pub finished: u64,
    pub failed: u64,
    pub cancelled: u64,
}

/// One declared dependency that is not yet satisfied, with its condition and current state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockingDependency {
    pub task_id: TaskId,
    pub status: TaskStatus,
    #[serde(default)]
    pub condition: DependencyCondition,
}

/// Authoritative Hub-owned Task record returned by Task reads.
///
/// The claim fields are written by the committed claim and released only when proven safe;
/// the one Deliverable holds the Task Result, Artifact metadata, and Links; the Round
/// aggregates are derived from durable Rounds; the run record holds the final native facts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub id: TaskId,
    pub root_task_id: TaskId,
    pub depth: u8,
    #[serde(flatten)]
    pub state: TaskState,
    /// Stored owner; `null` for a Task submitted by the Admin.
    pub owner_worker_id: Option<WorkerId>,
    /// Immutable audit provenance: the Worker that created the Task, or `null` for Admin.
    #[serde(default)]
    pub created_by_worker_id: Option<WorkerId>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// When the Hub first observed this Task terminal (`finished`, `failed`, or `cancelled`).
    ///
    /// `null` only for legacy rows that predate the lifecycle stamp; such a Task is never
    /// archived and never allows a Worker-local cleanup.
    #[serde(default)]
    pub terminal_at_ms: Option<i64>,
    /// When the Hub marked the terminal Task Archived, 24 hours after `terminal_at_ms`.
    ///
    /// Archived is a lifecycle attribute, not a `status`; `null` until the sweep marks it.
    #[serde(default)]
    pub archived_at_ms: Option<i64>,
    /// When the Hub stored `finished`; it never changes after the Task reaches `finished`,
    /// and it stays `null` for a Task that failed or was cancelled before it finished.
    pub finished_at_ms: Option<i64>,
    /// Readable abnormal-termination diagnostic captured from Worker stderr (at most
    /// [`crate::MAX_FAILURE_DIAGNOSTIC_BYTES`] UTF-8 bytes); absent unless a zero-round
    /// `terminated` report supplied one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_diagnostic: Option<String>,
    pub task: TaskDefinition,
    /// Dependencies that are not `finished`, with their status, in Task-ID order.
    #[serde(default)]
    pub blocked_by: Vec<BlockingDependency>,
    /// Claiming Worker; `null` while the Task is unclaimed.
    pub claimed_worker_id: Option<WorkerId>,
    /// Claiming Slot; `null` while the Task is unclaimed.
    pub slot_id: Option<SlotId>,
    /// Executor kind resolved by the claim.
    pub executor_kind: Option<ExecutorKind>,
    /// When the claim committed.
    pub claimed_at_ms: Option<i64>,
    /// When the Hub released the claim after confirmed Finish. It stays `null` while the
    /// claim is retained, including through `idle` and terminal cancellation of live work.
    #[serde(default)]
    pub claim_released_at_ms: Option<i64>,
    /// Whether the claiming Worker's current connection is live. Connectivity is exposed
    /// separately and never overrides the last confirmed lifecycle state.
    #[serde(default)]
    pub worker_online: bool,
    /// Whether the current connection proves a usable live native control channel for this
    /// Task. Derived from freshness data only, never from the stored status or Activity.
    #[serde(default)]
    pub control_available: bool,
    pub cancel_state: Option<CancelState>,
    pub cancel_reason: Option<String>,
    /// The last idle input the serialized driver conclusively rejected; used to correlate a
    /// pending `append` wait without inferring a start from a previous idle.
    #[serde(default)]
    pub last_rejected_request_id: Option<String>,
    /// The Task's one Deliverable: Result, confirmed Artifacts, and Links.
    pub deliverable: Deliverable,
    /// Derived Round aggregates: the open Round, observed/settled counts, known steps,
    /// active time, and attributed usage. Never stored at Task level.
    #[serde(default)]
    pub rounds: RoundStats,
    /// Number of stored Activity items; the Snapshot carries only this count.
    #[serde(default)]
    pub activity_count: u64,
    /// The Task's one run record, when the Worker reported one.
    pub run: Option<RunRecord>,
    pub subtree: SubtreeCounts,
}

/// Limited one-hop projection of a Task related to a Worker's assigned Task.
///
/// It carries only coordination identifiers, title, status, and hierarchy/dependency
/// relationships. A worker-tier read never receives the related Task's prompt, input,
/// metadata, claim, Progress, Result, Summary, run record, or Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelatedTaskSummary {
    pub id: TaskId,
    pub parent_task_id: Option<TaskId>,
    pub depth: u8,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    #[serde(default)]
    pub blocked_by: Vec<BlockingDependency>,
    pub title: String,
    #[serde(flatten)]
    pub state: TaskState,
}

/// `task.owner_changed` event payload, written on every takeover.
///
/// `previousOwnerWorkerId` is `null` when the Task had no owner. The event lives only
/// within the fixed retention window, so it is a bounded record, not a permanent audit trail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskOwnerChangedPayload {
    pub task_id: TaskId,
    pub previous_owner_worker_id: Option<WorkerId>,
    pub owner_worker_id: Option<WorkerId>,
    pub by_admin: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn definition() -> TaskDefinition {
        let raw = r#"{"title":"Verify the build","prompt":"Run the test suite."}"#;
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn requirements_fit_a_single_inventory() {
        let mut def = definition();
        def.routing.required_capabilities = (0..crate::MAX_WORKER_CAPABILITIES)
            .map(|i| format!("cap-{i}"))
            .collect();
        def.validate().unwrap();
        def.routing.required_capabilities.push("extra".into());
        assert_eq!(
            def.validate(),
            Err(TaskValidationError::TooManyRequiredCapabilities)
        );
        def.routing.required_capabilities = vec!["BAD".into()];
        assert_eq!(def.validate(), Err(TaskValidationError::InvalidCapability));
    }

    #[test]
    fn draft_definitions_accept_a_title_only_but_executable_ones_do_not() {
        let draft = TaskDefinition {
            kind: Default::default(),
            title: "Center the empty canvas".into(),
            prompt: String::new(),
            client_ref: None,
            parent_task_id: None,
            source_task_id: None,
            dependencies: Vec::new(),
            space_id: default_space_id(),
            priority: TaskPriority::Normal,
            tags: Vec::new(),
            input: None,
            expected_output: None,
            external_references: Vec::new(),
            routing: TaskRouting::default(),
            execution: TaskExecution::default(),
            metadata: serde_json::Map::new(),
            role: None,
            handle: None,
            presence: Default::default(),
        };
        assert!(draft.validate_draft().is_ok());
        assert_eq!(draft.validate(), Err(TaskValidationError::EmptyPrompt));

        // An empty prompt is valid on the wire for a draft; the draft validator allows it.
        let decoded: TaskDefinition =
            serde_json::from_str(r#"{"title":"Center the empty canvas","prompt":""}"#).unwrap();
        assert_eq!(decoded.prompt, "");
        assert!(decoded.validate_draft().is_ok());
        let blank = TaskDefinition {
            title: "  ".into(),
            ..decoded
        };
        assert_eq!(blank.validate_draft(), Err(TaskValidationError::EmptyTitle));
    }

    #[test]
    fn schedule_templates_require_an_execution_definition() {
        let execution = definition();
        assert_eq!(execution.validate_schedule(), Ok(()));
        let coordination: TaskDefinition =
            serde_json::from_str(r#"{"kind":"coordination","title":"Group"}"#).unwrap();
        assert_eq!(coordination.validate(), Ok(()));
        assert_eq!(
            coordination.validate_schedule(),
            Err(TaskValidationError::ScheduleRequiresExecution)
        );
    }

    #[test]
    fn a_retry_clears_submission_identity_and_links_its_source() {
        let mut source = definition();
        source.client_ref = Some("client-ref".into());
        source.role = Some(crate::role::RoleName::new("dev").unwrap());
        source.handle = Some(TaskHandle::new("repo-fix").unwrap());
        let source_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        let retry = TaskDefinition::retry_from(source, source_id.clone()).unwrap();
        assert_eq!(retry.source_task_id, Some(source_id));
        assert_eq!(retry.client_ref, None);
        assert_eq!(retry.role, None);
        assert_eq!(retry.handle, None);
        assert_eq!(retry.title, "Verify the build");
        assert_eq!(retry.prompt, "Run the test suite.");

        let coordination: TaskDefinition =
            serde_json::from_str(r#"{"title":"group","kind":"coordination"}"#).unwrap();
        let other = TaskId::new("ABCDEFGHJKMNPQRT").unwrap();
        assert_eq!(
            TaskDefinition::retry_from(coordination, other).unwrap_err(),
            "retry requires an execution task"
        );
    }

    #[test]
    fn retired_schedule_fields_are_rejected_on_the_wire() {
        for raw in [
            r#"{"title":"t","prompt":"p","triggerAtMs":1000}"#,
            r#"{"title":"t","prompt":"p","repeatEverySeconds":60}"#,
            r#"{"title":"t","prompt":"p","repeat":true}"#,
        ] {
            assert!(
                serde_json::from_str::<TaskDefinition>(raw).is_err(),
                "{raw}"
            );
        }
    }

    #[test]
    fn statuses_and_transitions_follow_the_contract() {
        let json = serde_json::to_string(&TaskStatus::Running).unwrap();
        assert_eq!(json, "\"running\"");
        assert_eq!(TaskStatus::Draft.as_str(), "draft");
        assert_eq!(TaskStatus::Held.as_str(), "held");
        assert_eq!(TaskStatus::Queued.as_str(), "queued");
        assert_eq!(TaskStatus::Starting.as_str(), "starting");
        assert_eq!(TaskStatus::Running.as_str(), "running");
        assert_eq!(TaskStatus::Idle.as_str(), "idle");
        assert_eq!(TaskStatus::Closing.as_str(), "closing");
        assert_eq!(TaskStatus::Finished.as_str(), "finished");
        assert_eq!(TaskStatus::Failed.as_str(), "failed");
        assert_eq!(TaskStatus::Cancelled.as_str(), "cancelled");
        assert!(TaskStatus::Finished.is_terminal());
        assert!(TaskStatus::Failed.is_terminal());
        assert!(TaskStatus::Cancelled.is_terminal());
        assert!(!TaskStatus::Draft.is_terminal());
        assert!(!TaskStatus::Held.is_terminal());
        assert!(TaskStatus::Draft.can_transition_to(TaskStatus::Queued));
        assert!(TaskStatus::Draft.can_transition_to(TaskStatus::Held));
        assert!(TaskStatus::Draft.can_transition_to(TaskStatus::Cancelled));
        assert!(!TaskStatus::Draft.can_transition_to(TaskStatus::Starting));
        assert!(!TaskStatus::Draft.can_transition_to(TaskStatus::Finished));
        assert!(!TaskStatus::Held.can_transition_to(TaskStatus::Draft));
        assert!(TaskStatus::Held.can_transition_to(TaskStatus::Queued));
        assert!(!TaskStatus::Held.can_transition_to(TaskStatus::Starting));
        assert!(!TaskStatus::Held.can_transition_to(TaskStatus::Finished));
        assert!(TaskStatus::Queued.can_transition_to(TaskStatus::Held));
        assert!(!TaskStatus::Queued.can_transition_to(TaskStatus::Finished));
        assert!(TaskStatus::Queued.can_transition_to(TaskStatus::Starting));
        assert!(!TaskStatus::Queued.can_transition_to(TaskStatus::Running));
        assert!(TaskStatus::Starting.can_transition_to(TaskStatus::Running));
        assert!(TaskStatus::Starting.can_transition_to(TaskStatus::Idle));
        assert!(TaskStatus::Starting.can_transition_to(TaskStatus::Closing));
        assert!(TaskStatus::Starting.can_transition_to(TaskStatus::Failed));
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::Idle));
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::Closing));
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::Failed));
        assert!(!TaskStatus::Running.can_transition_to(TaskStatus::Starting));
        assert!(
            !TaskStatus::Running.can_transition_to(TaskStatus::Finished),
            "an open Round must settle to idle or closing before Finish"
        );
        assert!(!TaskStatus::Idle.can_transition_to(TaskStatus::Starting));
        assert!(TaskStatus::Idle.can_transition_to(TaskStatus::Closing));
        assert!(TaskStatus::Idle.can_transition_to(TaskStatus::Running));
        assert!(TaskStatus::Idle.can_transition_to(TaskStatus::Failed));
        assert!(TaskStatus::Closing.can_transition_to(TaskStatus::Finished));
        assert!(TaskStatus::Closing.can_transition_to(TaskStatus::Failed));
        assert!(!TaskStatus::Closing.can_transition_to(TaskStatus::Idle));
        assert!(TaskStatus::Closing.can_transition_to(TaskStatus::Cancelled));
        assert!(!TaskStatus::Finished.can_transition_to(TaskStatus::Cancelled));
        assert!(!TaskStatus::Failed.can_transition_to(TaskStatus::Queued));
        assert!(!TaskStatus::Cancelled.can_transition_to(TaskStatus::Queued));
    }

    #[test]
    fn the_full_transition_matrix_matches_the_contract() {
        use TaskStatus::*;
        let statuses = [
            Draft, Held, Queued, Starting, Running, Idle, Closing, Finished, Failed, Cancelled,
        ];
        // The complete legal set: cancellation is allowed from every non-terminal state,
        // `queued -> held` covers an edit that reintroduces an unfinished dependency, and
        // Finish is reachable once the Worker proves the execution gone or that no launch
        // happened. A `running` Task cannot skip settlement and jump to Finish.
        let legal = [
            (Draft, Held),
            (Draft, Queued),
            (Draft, Cancelled),
            (Held, Queued),
            (Held, Cancelled),
            (Queued, Held),
            (Queued, Starting),
            (Queued, Cancelled),
            (Starting, Running),
            (Starting, Idle),
            (Starting, Closing),
            (Starting, Finished),
            (Starting, Failed),
            (Starting, Cancelled),
            (Running, Idle),
            (Running, Closing),
            (Running, Failed),
            (Running, Cancelled),
            (Idle, Running),
            (Idle, Closing),
            (Idle, Finished),
            (Idle, Failed),
            (Idle, Cancelled),
            (Closing, Finished),
            (Closing, Failed),
            (Closing, Cancelled),
        ];
        for from in statuses {
            for to in statuses {
                assert_eq!(
                    from.can_transition_to(to),
                    legal.contains(&(from, to)),
                    "{from:?} -> {to:?}"
                );
            }
        }
        // Terminal states are immutable in both directions.
        for terminal in [Finished, Failed, Cancelled] {
            for to in statuses {
                assert!(!terminal.can_transition_to(to), "{terminal:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn claim_lifecycle_states_are_exactly_starting_running_idle_closing() {
        use TaskStatus::*;
        for status in [
            Draft, Held, Queued, Starting, Running, Idle, Closing, Finished, Failed, Cancelled,
        ] {
            assert_eq!(
                status.is_claimed(),
                matches!(status, Starting | Running | Idle | Closing),
                "{status:?}"
            );
        }
    }

    #[test]
    fn status_and_cancel_state_tokens_round_trip() {
        for status in [
            TaskStatus::Draft,
            TaskStatus::Held,
            TaskStatus::Queued,
            TaskStatus::Starting,
            TaskStatus::Running,
            TaskStatus::Idle,
            TaskStatus::Closing,
            TaskStatus::Finished,
            TaskStatus::Failed,
            TaskStatus::Cancelled,
        ] {
            assert_eq!(TaskStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(TaskStatus::parse("dispatched"), None);
        for state in [
            CancelState::Confirmed,
            CancelState::Failed,
            CancelState::Uncertain,
            CancelState::Unsupported,
        ] {
            assert_eq!(CancelState::parse(state.as_str()), Some(state));
        }
        assert_eq!(CancelState::parse("running"), None);
    }

    #[test]
    fn definitions_default_validate_and_reject_bad_values() {
        let task = definition();
        assert_eq!(task.space_id.as_str(), "general");
        assert!(task.validate().is_ok());
        let unknown = serde_json::from_str::<TaskDefinition>(
            r#"{"title":"t","prompt":"p","unknownField":7}"#,
        );
        assert!(unknown.is_err());
        let mut task = definition();
        task.title = "  ".into();
        assert_eq!(task.validate(), Err(TaskValidationError::EmptyTitle));
        let mut task = definition();
        task.space_id = SpaceId::new("not valid");
        assert_eq!(task.validate(), Err(TaskValidationError::InvalidSpace));
        let mut task = definition();
        task.dependencies = vec![
            Dependency::finished(TaskId::new("ABCDEFGHJKMNPQRS").unwrap()),
            Dependency::idle(TaskId::new("ABCDEFGHJKMNPQRS").unwrap()),
        ];
        let duplicate = task.validate();
        assert_eq!(duplicate, Err(TaskValidationError::DuplicateDependency));
        let mut task = definition();
        task.dependencies = vec![Dependency {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            condition: DependencyCondition::Finished,
        }];
        assert!(task.validate().is_ok());
        let omitted: Dependency = serde_json::from_str(r#"{"taskId":"ABCDEFGHJKMNPQRS"}"#).unwrap();
        assert_eq!(omitted.condition, DependencyCondition::Finished);
        let structured =
            serde_json::to_value(Dependency::idle(TaskId::new("ABCDEFGHJKMNPQRS").unwrap()))
                .unwrap();
        assert_eq!(structured["taskId"], "ABCDEFGHJKMNPQRS");
        assert_eq!(structured["condition"], "idle");
        assert!(serde_json::from_str::<Dependency>(r#""ABCDEFGHJKMNPQRS""#).is_err());
    }

    #[test]
    fn client_ref_and_soft_preferences_are_bounded() {
        let mut task = definition();
        task.client_ref = Some("c".repeat(MAX_CLIENT_REF_BYTES));
        assert!(task.validate().is_ok());
        task.client_ref = Some("c".repeat(MAX_CLIENT_REF_BYTES + 1));
        assert_eq!(task.validate(), Err(TaskValidationError::ClientRefTooLong));
        task.client_ref = Some(String::new());
        assert_eq!(task.validate(), Err(TaskValidationError::EmptyClientRef));
        task.client_ref = None;

        task.execution.preferred_model = Some("m".repeat(MAX_PREFERRED_MODEL_BYTES));
        assert!(task.validate().is_ok());
        task.execution.preferred_model = Some("m".repeat(MAX_PREFERRED_MODEL_BYTES + 1));
        assert_eq!(
            task.validate(),
            Err(TaskValidationError::PreferredModelTooLong)
        );
        task.execution.preferred_model = None;
        assert!(task.validate().is_ok());
    }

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
        let routing: TaskRouting = serde_json::from_str(
            r#"{"preferredExecutorKind":"acp","preferredExecutorName":"dsh"}"#,
        )
        .unwrap();
        assert_eq!(routing.preferred_executor_kind, Some(ExecutorKind::Acp));
        assert_eq!(routing.preferred_executor_name.as_deref(), Some("dsh"));
        assert!(serde_json::from_str::<TaskRouting>(r#"{"preferredExecutorId":"x"}"#).is_err());
        assert!(serde_json::from_str::<TaskRouting>(r#"{"preferredRole":"builder"}"#).is_err());
        assert!(
            serde_json::from_str::<TaskRouting>(r#"{"preferredExecutorName":"Not An Alias"}"#)
                .is_ok(),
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

    #[test]
    fn readable_handles_validate_and_reject_reserved_names() {
        for valid in ["a", "review-a", "pr-reviewer-1", "a-b-c"] {
            assert!(is_task_handle(valid), "{valid}");
            assert_eq!(TaskHandle::new(valid).unwrap().as_str(), valid);
        }
        for invalid in [
            "", "-a", "a-", "a--", "Review", "a_b", "a.b", "a/b", "owner", "admin", "all", "task",
        ] {
            assert!(!is_task_handle(invalid), "{invalid}");
            assert!(TaskHandle::new(invalid).is_err(), "{invalid}");
        }
        let too_long = "a".repeat(MAX_TASK_HANDLE_CHARS + 1);
        assert!(TaskHandle::new(&too_long).is_err());
        let error = serde_json::from_str::<TaskDefinition>(
            r#"{"title":"t","prompt":"p","handle":"owner"}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("invalid `handle`"), "{error}");
    }

    #[test]
    fn definition_presence_tracks_explicit_fields_without_wire_output() {
        let omitted: TaskDefinition =
            serde_json::from_str(r#"{"title":"t","prompt":"p","role":"reviewer"}"#).unwrap();
        assert!(!omitted.presence.space_id);
        assert!(!omitted.presence.routing_preferred_executor_kind);
        assert!(!omitted.presence.execution_completion_policy);
        let encoded = serde_json::to_value(&omitted).unwrap();
        assert!(encoded.get("presence").is_none());
        assert!(encoded.get("handle").is_none());
        assert_eq!(encoded["role"], "reviewer");

        let explicit: TaskDefinition = serde_json::from_str(
            r#"{"title":"t","prompt":"p","spaceId":"general",
                "routing":{"requiredCapabilities":[],"preferredExecutorKind":null},
                "execution":{"completionPolicy":"auto","timeoutSeconds":null}}"#,
        )
        .unwrap();
        assert!(explicit.presence.space_id);
        assert!(explicit.presence.routing_required_capabilities);
        assert!(explicit.presence.routing_preferred_executor_kind);
        assert!(explicit.presence.execution_completion_policy);
        assert!(explicit.presence.execution_timeout_seconds);
    }

    #[test]
    fn submission_json_keeps_only_explicit_role_fields() {
        let sparse: TaskDefinition = serde_json::from_str(
            r#"{"title":"t","prompt":"p","role":"reviewer","spaceId":"general",
                "routing":{"preferredExecutorKind":null},
                "execution":{"completionPolicy":"auto","preferredModel":null}}"#,
        )
        .unwrap();
        let value = sparse.submission_json();
        assert_eq!(value["spaceId"], "general");
        assert_eq!(
            value["routing"]["preferredExecutorKind"],
            serde_json::Value::Null
        );
        assert!(value["routing"].get("requiredCapabilities").is_none());
        assert_eq!(value["execution"]["completionPolicy"], "auto");
        assert_eq!(
            value["execution"]["preferredModel"],
            serde_json::Value::Null
        );
        assert!(value["execution"].get("timeoutSeconds").is_none());

        let omitted: TaskDefinition =
            serde_json::from_str(r#"{"title":"t","prompt":"p","role":"reviewer"}"#).unwrap();
        let value = omitted.submission_json();
        assert!(value.get("spaceId").is_none());
        assert!(value.get("routing").is_none());
        assert!(value.get("execution").is_none());
    }

    #[test]
    fn cancel_states_are_snake_case() {
        assert_eq!(
            serde_json::to_string(&CancelState::Unsupported).unwrap(),
            "\"unsupported\""
        );
        assert!(serde_json::from_str::<CancelState>("\"running\"").is_err());
    }

    #[test]
    fn owner_changed_event_has_the_contract_shape() {
        let payload = TaskOwnerChangedPayload {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            previous_owner_worker_id: None,
            owner_worker_id: Some(WorkerId::new("0000000000000000").unwrap()),
            by_admin: true,
        };
        assert_eq!(
            serde_json::to_value(&payload).unwrap(),
            serde_json::json!({
                "taskId": "ABCDEFGHJKMNPQRS",
                "previousOwnerWorkerId": null,
                "ownerWorkerId": "0000000000000000",
                "byAdmin": true
            })
        );
    }
}
