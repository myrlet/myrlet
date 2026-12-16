//! Durable Task domain types: the nine-state lifecycle, immutable definition, and Hub record.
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
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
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
/// Upper bound on the soft `routing.preferredRole` string, in characters; matches the
/// documented Worker role bound.
pub const MAX_PREFERRED_ROLE_CHARS: usize = 64;
/// Upper bound on the soft `execution.preferredModel` string, in bytes; matches the
/// reported model-name bound.
pub const MAX_PREFERRED_MODEL_BYTES: usize = 128;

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

/// The nine Hub-owned Task states; no success/failure verdict.
///
/// `draft | held | queued` are the unclaimed lifecycle; `starting | running | idle |
/// closing` are the claimed execution lifecycle, each backed by a serialized Worker
/// lifecycle report; `finished | cancelled` are terminal. Coordination groups keep their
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
    Cancelled,
}

impl TaskStatus {
    /// `finished` and `cancelled` never change again.
    ///
    /// A `draft` is not terminal: it can be edited, triggered, or cancelled.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Finished | Self::Cancelled)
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
    /// (`running`). A later Manual Round begins directly from `idle`. Settlement returns a
    /// Manual Task to `idle` or accepts a graceful Close (`closing`). An edit
    /// that makes a `queued` Task wait on a non-`finished` dependency moves it back to
    /// `held`. Cancellation is allowed from every non-terminal state and is never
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
                | (Running, Idle)
                | (Running, Closing)
                | (Idle, Running)
                | (Idle, Closing)
                | (Idle, Finished)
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

impl CompletionPolicy {
    /// Whether this interactive Executor kind can honor the policy. Manual completion needs
    /// a native bidirectional interface; the plain `process` executor is non-interactive.
    pub fn supports_executor(self, kind: ExecutorKind) -> bool {
        match self {
            Self::Auto => true,
            Self::Manual => matches!(
                kind,
                ExecutorKind::Claude | ExecutorKind::Codex | ExecutorKind::Pi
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
    pub preferred_worker_id: Option<WorkerId>,
    pub preferred_role: Option<String>,
    pub preferred_executor_kind: Option<ExecutorKind>,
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

/// One declared sibling dependency and the condition that satisfies it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Dependency {
    pub task_id: TaskId,
    /// Omitted means `finished`, preserving the original dependency contract.
    #[serde(default)]
    pub condition: DependencyCondition,
}

impl Dependency {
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

impl std::fmt::Display for Dependency {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.condition {
            DependencyCondition::Finished => write!(formatter, "{}", self.task_id),
            DependencyCondition::Idle => write!(formatter, "{} (idle)", self.task_id),
        }
    }
}

/// Immutable client-supplied fields; Hub owns identity, status, and timestamps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskDefinition {
    #[serde(default)]
    pub kind: TaskKind,
    pub client_ref: Option<String>,
    pub parent_task_id: Option<TaskId>,
    pub source_task_id: Option<TaskId>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    #[serde(default = "default_space_id")]
    pub space_id: SpaceId,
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
    /// A successful manual or scheduled release creates one successor when true.
    #[serde(default, skip_serializing_if = "is_false")]
    pub repeat: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_every_seconds: Option<i64>,
    #[serde(default)]
    pub metadata: serde_json::Map<String, serde_json::Value>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl TaskDefinition {
    /// Validate an executable definition before the Hub authorizes execution.
    pub fn validate(&self) -> Result<(), TaskValidationError> {
        if self.kind == TaskKind::Coordination
            && (!self.dependencies.is_empty()
                || self.repeat
                || self.trigger_at_ms.is_some()
                || self.repeat_every_seconds.is_some()
                || self.execution != TaskExecution::default()
                || self.routing != TaskRouting::default())
        {
            return Err(TaskValidationError::InvalidCoordination);
        }
        // A schedule is a draft-only grant: submission and import authorize immediately.
        if self.trigger_at_ms.is_some() || self.repeat_every_seconds.is_some() {
            return Err(TaskValidationError::ScheduleNotAllowed);
        }
        self.validate_common(self.kind == TaskKind::Execution)
    }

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

    /// Validate a draft definition: every bound applies, but only an unscheduled draft may
    /// keep a blank prompt. An armed schedule requires the complete executable definition.
    pub fn validate_draft(&self) -> Result<(), TaskValidationError> {
        if self.kind == TaskKind::Coordination {
            return Err(TaskValidationError::InvalidCoordination);
        }
        let scheduled = self.validate_schedule()?;
        self.validate_common(scheduled)
    }

    /// Validate the optional `triggerAtMs` / `repeatEverySeconds` grant, reporting whether
    /// an instant is armed. The interval is a positive whole number of seconds present only
    /// with `repeat` and an instant; the instant is a nonnegative UTC Unix millisecond value.
    pub fn validate_schedule(&self) -> Result<bool, TaskValidationError> {
        let Some(at) = self.trigger_at_ms else {
            if self.repeat_every_seconds.is_some() {
                return Err(TaskValidationError::InvalidSchedule);
            }
            return Ok(false);
        };
        if at < 0 {
            return Err(TaskValidationError::InvalidSchedule);
        }
        if let Some(seconds) = self.repeat_every_seconds {
            if !self.repeat || seconds <= 0 {
                return Err(TaskValidationError::InvalidSchedule);
            }
            // The first interval after the instant must be representable: arming rejects an
            // overflow instead of leaving a schedule that can never release.
            let interval_ms = seconds
                .checked_mul(1_000)
                .ok_or(TaskValidationError::InvalidSchedule)?;
            at.checked_add(interval_ms)
                .ok_or(TaskValidationError::InvalidSchedule)?;
        }
        Ok(true)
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
        if self.tags.len() > MAX_TAGS {
            return Err(TaskValidationError::TooManyTags);
        }
        if self
            .tags
            .iter()
            .any(|tag| tag.chars().count() > MAX_TAG_CHARS)
        {
            return Err(TaskValidationError::TagTooLong);
        }
        if self.dependencies.len() > MAX_DEPENDENCIES {
            return Err(TaskValidationError::TooManyDependencies);
        }
        let mut seen = HashSet::with_capacity(self.dependencies.len());
        if self
            .dependencies
            .iter()
            .any(|dep| !seen.insert(&dep.task_id))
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
        if let Some(role) = &self.routing.preferred_role {
            if role.chars().count() > MAX_PREFERRED_ROLE_CHARS {
                return Err(TaskValidationError::PreferredRoleTooLong);
            }
        }
        if let Some(worker_id) = &self.routing.preferred_worker_id {
            if !worker_id.is_canonical() {
                return Err(TaskValidationError::InvalidPreferredWorkerId);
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

/// The default Space for a Task definition that omits `spaceId`.
pub fn default_space_id() -> SpaceId {
    SpaceId::new("general")
}

/// Rejection reasons for an invalid [`TaskDefinition`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TaskValidationError {
    #[error(
        "coordination tasks cannot be drafts or specify dependencies, routing, execution or repeat"
    )]
    InvalidCoordination,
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
    #[error("routing.preferredRole exceeds the maximum length")]
    PreferredRoleTooLong,
    #[error("routing.preferredWorkerId must be a canonical Worker ID")]
    InvalidPreferredWorkerId,
    #[error("execution.preferredModel exceeds the maximum size")]
    PreferredModelTooLong,
    #[error("a trigger schedule is draft-only and cannot be submitted or imported")]
    ScheduleNotAllowed,
    #[error(
        "triggerAtMs must be a nonnegative UTC Unix millisecond instant and \
         repeatEverySeconds a positive whole number of seconds present only with repeat"
    )]
    InvalidSchedule,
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
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// When the Hub first observed this Task terminal (`finished` or `cancelled`).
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
    /// and it stays `null` for a Task cancelled before it finished.
    pub finished_at_ms: Option<i64>,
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
            tags: Vec::new(),
            input: None,
            expected_output: None,
            external_references: Vec::new(),
            routing: TaskRouting::default(),
            execution: TaskExecution::default(),
            trigger_at_ms: None,
            repeat_every_seconds: None,
            repeat: true,
            metadata: serde_json::Map::new(),
        };
        assert!(draft.validate_draft().is_ok());
        assert_eq!(draft.validate(), Err(TaskValidationError::EmptyPrompt));

        // An empty prompt is valid on the wire for a draft; the draft validator allows it.
        let decoded: TaskDefinition =
            serde_json::from_str(r#"{"title":"Center the empty canvas","prompt":""}"#).unwrap();
        assert_eq!(decoded.prompt, "");
        assert!(!decoded.repeat);
        assert!(decoded.validate_draft().is_ok());
        let blank = TaskDefinition {
            title: "  ".into(),
            ..decoded
        };
        assert_eq!(blank.validate_draft(), Err(TaskValidationError::EmptyTitle));
    }

    #[test]
    fn schedules_are_draft_only_and_checked_at_arming() {
        let mut draft = definition();
        // A schedule on a submitted definition is refused outright.
        draft.trigger_at_ms = Some(1_000);
        assert_eq!(
            draft.validate(),
            Err(TaskValidationError::ScheduleNotAllowed)
        );
        assert!(draft.validate_draft().is_ok());

        // An interval requires an instant, `repeat` and a positive whole number.
        let mut interval_only = definition();
        interval_only.repeat = true;
        interval_only.repeat_every_seconds = Some(60);
        assert_eq!(
            interval_only.validate_schedule(),
            Err(TaskValidationError::InvalidSchedule)
        );
        interval_only.trigger_at_ms = Some(1_000);
        assert_eq!(interval_only.validate_schedule(), Ok(true));
        interval_only.repeat = false;
        assert_eq!(
            interval_only.validate_schedule(),
            Err(TaskValidationError::InvalidSchedule)
        );

        // Arithmetic is checked at arming; there is no silent downgrade.
        let mut overflow = definition();
        overflow.trigger_at_ms = Some(i64::MAX - 1);
        overflow.repeat_every_seconds = Some(1_000_000);
        assert_eq!(
            overflow.validate_schedule(),
            Err(TaskValidationError::InvalidSchedule)
        );
        let mut negative = definition();
        negative.trigger_at_ms = Some(-1);
        assert_eq!(
            negative.validate_schedule(),
            Err(TaskValidationError::InvalidSchedule)
        );

        // Clearing the instant must clear the interval (an interval alone is invalid).
        let mut cleared = interval_only.clone();
        cleared.trigger_at_ms = None;
        cleared.repeat = true;
        assert_eq!(
            cleared.validate_schedule(),
            Err(TaskValidationError::InvalidSchedule)
        );
    }

    #[test]
    fn repeat_is_omitted_from_the_wire_when_false() {
        let task = definition();
        let value = serde_json::to_value(&task).unwrap();
        assert!(value.get("repeat").is_none());
        let mut repeated = task;
        repeated.repeat = true;
        assert_eq!(
            serde_json::to_value(&repeated).unwrap()["repeat"],
            serde_json::Value::Bool(true)
        );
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
        assert_eq!(TaskStatus::Cancelled.as_str(), "cancelled");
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
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::Idle));
        assert!(TaskStatus::Running.can_transition_to(TaskStatus::Closing));
        assert!(!TaskStatus::Running.can_transition_to(TaskStatus::Starting));
        assert!(
            !TaskStatus::Running.can_transition_to(TaskStatus::Finished),
            "an open Round must settle to idle or closing before Finish"
        );
        assert!(!TaskStatus::Idle.can_transition_to(TaskStatus::Starting));
        assert!(TaskStatus::Idle.can_transition_to(TaskStatus::Closing));
        assert!(TaskStatus::Idle.can_transition_to(TaskStatus::Running));
        assert!(TaskStatus::Closing.can_transition_to(TaskStatus::Finished));
        assert!(!TaskStatus::Closing.can_transition_to(TaskStatus::Idle));
        assert!(TaskStatus::Closing.can_transition_to(TaskStatus::Cancelled));
        assert!(!TaskStatus::Finished.can_transition_to(TaskStatus::Cancelled));
        assert!(!TaskStatus::Cancelled.can_transition_to(TaskStatus::Queued));
    }

    #[test]
    fn the_full_transition_matrix_matches_the_contract() {
        use TaskStatus::*;
        let statuses = [
            Draft, Held, Queued, Starting, Running, Idle, Closing, Finished, Cancelled,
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
            (Starting, Cancelled),
            (Running, Idle),
            (Running, Closing),
            (Running, Cancelled),
            (Idle, Running),
            (Idle, Closing),
            (Idle, Finished),
            (Idle, Cancelled),
            (Closing, Finished),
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
        for terminal in [Finished, Cancelled] {
            for to in statuses {
                assert!(!terminal.can_transition_to(to), "{terminal:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn claim_lifecycle_states_are_exactly_starting_running_idle_closing() {
        use TaskStatus::*;
        for status in [
            Draft, Held, Queued, Starting, Running, Idle, Closing, Finished, Cancelled,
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
            Dependency::finished(TaskId::new("task_a")),
            Dependency::idle(TaskId::new("task_a")),
        ];
        let duplicate = task.validate();
        assert_eq!(duplicate, Err(TaskValidationError::DuplicateDependency));
        let mut task = definition();
        task.dependencies = vec![Dependency {
            task_id: TaskId::new("task_a"),
            condition: DependencyCondition::Finished,
        }];
        assert!(task.validate().is_ok());
        let omitted: Dependency = serde_json::from_str(r#"{"taskId":"ABCDEFGHJKMNPQRS"}"#).unwrap();
        assert_eq!(omitted.condition, DependencyCondition::Finished);
        let structured =
            serde_json::to_value(Dependency::idle(TaskId::new("ABCDEFGHJKMNPQRS"))).unwrap();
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

        task.routing.preferred_role = Some("r".repeat(MAX_PREFERRED_ROLE_CHARS));
        assert!(task.validate().is_ok());
        // The role bound counts characters, not bytes.
        task.routing.preferred_role = Some("é".repeat(MAX_PREFERRED_ROLE_CHARS));
        assert!(task.validate().is_ok());
        task.routing.preferred_role = Some("r".repeat(MAX_PREFERRED_ROLE_CHARS + 1));
        assert_eq!(
            task.validate(),
            Err(TaskValidationError::PreferredRoleTooLong)
        );
        task.routing.preferred_role = None;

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
        let mut task = definition();
        for invalid in ["wkr_000000000000", "task_1", "not-a-worker-id", ""] {
            task.routing.preferred_worker_id = Some(WorkerId::new(invalid));
            assert_eq!(
                task.validate(),
                Err(TaskValidationError::InvalidPreferredWorkerId),
                "{invalid:?} must be rejected"
            );
            assert_eq!(
                task.validate_draft(),
                Err(TaskValidationError::InvalidPreferredWorkerId),
                "{invalid:?} must be rejected for a draft too"
            );
        }
        // A canonical but unregistered Worker remains a valid soft routing preference.
        task.routing.preferred_worker_id = Some(WorkerId::new("ABCDEFGHJKMNPQRT"));
        assert!(task.validate().is_ok());
        assert!(task.validate_draft().is_ok());
    }

    #[test]
    fn routing_uses_executor_kind_not_executor_id() {
        let routing: TaskRouting =
            serde_json::from_str(r#"{"preferredExecutorKind":"codex"}"#).unwrap();
        assert_eq!(routing.preferred_executor_kind, Some(ExecutorKind::Codex));
        assert!(serde_json::from_str::<TaskRouting>(r#"{"preferredExecutorId":"x"}"#).is_err());
        assert_eq!(
            serde_json::to_value(TaskRouting::default()).unwrap()["preferredExecutorKind"],
            serde_json::Value::Null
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
        };
        let mixed = WorkerInventory {
            slots: 2,
            capabilities: Vec::new(),
            executors: vec![ExecutorKind::Process.into(), ExecutorKind::Pi.into()],
        };
        let codex = WorkerInventory {
            slots: 1,
            capabilities: Vec::new(),
            executors: vec![ExecutorKind::Codex.into()],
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
            task_id: TaskId::new("ABCDEFGHJKMNPQRS"),
            previous_owner_worker_id: None,
            owner_worker_id: Some(WorkerId::new("0000000000000000")),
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
