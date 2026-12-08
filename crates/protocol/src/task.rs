//! Durable Task domain types: six-state lifecycle, immutable definition, and Hub record.
//!
//! A Task carries its own claim (Worker, Slot, Executor kind, cancel state) and its latest
//! Result, activity summary, and run record (`task-model.md`).

use crate::activity::RunRecord;
use crate::deliverable::Deliverable;
use crate::id::{is_space_id, SlotId, SpaceId, TaskId, WorkerId};
use crate::inventory::{ExecutorKind, WorkerInventory};
use crate::progress::ProgressStep;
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
pub const MAX_REQUIRED_CAPABILITIES: usize = 32;
/// Upper bound on the optional native Session preference string.
pub const MAX_PREFERRED_SESSION_ID_BYTES: usize = 128;
/// Upper bound on the optional immutable `clientRef` correlation string, in bytes.
pub const MAX_CLIENT_REF_BYTES: usize = 128;
/// Upper bound on the soft `routing.preferredRole` string, in characters; matches the
/// documented Worker role bound.
pub const MAX_PREFERRED_ROLE_CHARS: usize = 64;
/// Upper bound on the soft `execution.preferredModel` string, in bytes; matches the
/// reported model-name bound.
pub const MAX_PREFERRED_MODEL_BYTES: usize = 128;

/// The six Hub-owned Task states; no `running` and no success/failure verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Draft,
    Held,
    Queued,
    Dispatched,
    Finished,
    Cancelled,
}

impl TaskStatus {
    /// Canonical wire token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Held => "held",
            Self::Queued => "queued",
            Self::Dispatched => "dispatched",
            Self::Finished => "finished",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parse the canonical wire token; anything else is refused.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "draft" => Some(Self::Draft),
            "held" => Some(Self::Held),
            "queued" => Some(Self::Queued),
            "dispatched" => Some(Self::Dispatched),
            "finished" => Some(Self::Finished),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// `finished` and `cancelled` never change again.
    ///
    /// A `draft` is not terminal: it can be edited, triggered, or cancelled.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Finished | Self::Cancelled)
    }

    /// Whether Hub may move a Task directly from `self` to `next`.
    ///
    /// Submission moves a Task straight to `queued` when its prerequisites are already
    /// `finished`, and leaves it `held` otherwise. An explicit manual trigger releases a
    /// `draft` to `queued` or `held` by the same readiness rule. A committed claim moves a
    /// `queued` Task to `dispatched`. An unclaimed coordination-only Task may be finished
    /// directly from `held` or `queued`; the store enforces that it was never claimed. A
    /// `draft` is never finishable and is never claimed.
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
                | (Queued, Dispatched)
                | (Dispatched, Finished)
                | (Held | Queued, Finished)
        )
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

impl CancelState {
    /// Canonical wire token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "confirmed",
            Self::Failed => "failed",
            Self::Uncertain => "uncertain",
            Self::Unsupported => "unsupported",
        }
    }

    /// Parse the canonical wire token; anything else is refused.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "confirmed" => Some(Self::Confirmed),
            "failed" => Some(Self::Failed),
            "uncertain" => Some(Self::Uncertain),
            "unsupported" => Some(Self::Unsupported),
            _ => None,
        }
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
    /// Whether a Worker with this inventory can take the Task right now: it has a free
    /// Slot and reports every required capability. Soft preferences never affect this.
    pub fn is_supported_by(&self, inventory: &WorkerInventory) -> bool {
        inventory.slots > 0
            && self
                .required_capabilities
                .iter()
                .all(|required| inventory.capabilities.contains(required))
    }
}

/// Execution hints passed through to the Harness without Hub interpretation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskExecution {
    /// Absent means the Harness default; an explicit value passes through unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_model: Option<String>,
    /// Best-effort native Session preference for a new Task; never a routing constraint and
    /// never an authorization grant (`harness-integration.md#native-sessions`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_session_id: Option<String>,
    pub timeout_seconds: Option<u64>,
    #[serde(default)]
    pub parameters: serde_json::Map<String, serde_json::Value>,
}

/// Immutable client-supplied fields; Hub owns identity, status, and timestamps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskDefinition {
    pub client_ref: Option<String>,
    pub parent_task_id: Option<TaskId>,
    pub source_task_id: Option<TaskId>,
    #[serde(default)]
    pub dependencies: Vec<TaskId>,
    #[serde(default = "default_space_id")]
    pub space_id: SpaceId,
    #[serde(default)]
    pub tags: Vec<String>,
    pub title: String,
    /// May be the empty string while a `draft` has captured only its title; a released Task
    /// requires a non-blank prompt.
    pub prompt: String,
    pub input: Option<serde_json::Value>,
    pub expected_output: Option<serde_json::Value>,
    #[serde(default)]
    pub external_references: Vec<String>,
    #[serde(default)]
    pub routing: TaskRouting,
    #[serde(default)]
    pub execution: TaskExecution,
    /// Draft-only manual-repeat setting (`task-model.md#draft-trigger-and-repeat`).
    ///
    /// A `true` value makes an authorized manual trigger of this draft atomically create one
    /// successor draft. The Hub consults it only while the Task is a `draft`; `submit` and
    /// `import` carry it but never act on it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub repeat: bool,
    #[serde(default)]
    pub metadata: serde_json::Map<String, serde_json::Value>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl TaskDefinition {
    /// Validate an executable definition before the Hub authorizes execution.
    pub fn validate(&self) -> Result<(), TaskValidationError> {
        self.validate_common(true)
    }

    /// Validate a draft definition: every bound applies, but a blank prompt is allowed
    /// until the Task is triggered.
    pub fn validate_draft(&self) -> Result<(), TaskValidationError> {
        self.validate_common(false)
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
        if self.dependencies.iter().any(|dep| !seen.insert(dep)) {
            return Err(TaskValidationError::DuplicateDependency);
        }
        if self.external_references.len() > MAX_EXTERNAL_REFERENCES {
            return Err(TaskValidationError::TooManyExternalReferences);
        }
        if self.routing.required_capabilities.len() > MAX_REQUIRED_CAPABILITIES {
            return Err(TaskValidationError::TooManyRequiredCapabilities);
        }
        if let Some(role) = &self.routing.preferred_role {
            if role.chars().count() > MAX_PREFERRED_ROLE_CHARS {
                return Err(TaskValidationError::PreferredRoleTooLong);
            }
        }
        if let Some(model) = &self.execution.preferred_model {
            if model.len() > MAX_PREFERRED_MODEL_BYTES {
                return Err(TaskValidationError::PreferredModelTooLong);
            }
        }
        if let Some(session_id) = &self.execution.preferred_session_id {
            validate_preferred_session_id(session_id)?;
        }
        Ok(())
    }
}

/// Validate one optional native Session preference.
///
/// A Session ID is a hint, never a path or a credential, so it is strictly a bounded token:
/// ASCII `[A-Za-z0-9_-]`, 1..=128 bytes, and never beginning with `-` (so it can never be
/// mistaken for a CLI flag). The Worker re-runs this before any path lookup or argv use,
/// because run-record Session IDs originate in untrusted Harness output.
pub fn validate_preferred_session_id(raw: &str) -> Result<(), TaskValidationError> {
    if raw.is_empty() {
        return Err(TaskValidationError::EmptyPreferredSessionId);
    }
    if raw.len() > MAX_PREFERRED_SESSION_ID_BYTES {
        return Err(TaskValidationError::PreferredSessionIdTooLong);
    }
    if raw.starts_with('-') {
        return Err(TaskValidationError::PreferredSessionIdFlagLike);
    }
    if !raw
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err(TaskValidationError::PreferredSessionIdInvalidCharacter);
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
    #[error("routing.preferredRole exceeds the maximum length")]
    PreferredRoleTooLong,
    #[error("execution.preferredModel exceeds the maximum size")]
    PreferredModelTooLong,
    #[error("execution.preferredSessionId must not be empty")]
    EmptyPreferredSessionId,
    #[error("execution.preferredSessionId exceeds the maximum size")]
    PreferredSessionIdTooLong,
    #[error("execution.preferredSessionId must not start with '-'")]
    PreferredSessionIdFlagLike,
    #[error("execution.preferredSessionId may contain only ASCII letters, digits, '_' and '-'")]
    PreferredSessionIdInvalidCharacter,
}

/// Derived per-status counts for a Task subtree; never changes the Parent's status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeCounts {
    pub total: u64,
    pub draft: u64,
    pub held: u64,
    pub queued: u64,
    pub dispatched: u64,
    pub finished: u64,
    pub cancelled: u64,
}

/// One declared dependency that keeps a Task `held`, with its current status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockingDependency {
    pub task_id: TaskId,
    pub status: TaskStatus,
}

/// Authoritative Hub-owned Task record returned by Task reads.
///
/// The claim fields are written by the one committed claim; the one Deliverable holds the
/// Summary, Result, Artifact metadata, and Links; the activity fields hold the count and
/// one run record.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub id: TaskId,
    pub root_task_id: TaskId,
    pub depth: u8,
    pub status: TaskStatus,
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
    pub cancel_state: Option<CancelState>,
    pub cancel_reason: Option<String>,
    /// The Task's one Deliverable: Summary, Result, confirmed Artifacts, and Links.
    pub deliverable: Deliverable,
    /// Latest accepted Progress steps in index order; `null` before the first report,
    /// `[]` for an explicitly empty plan. Never derived from the estimate alone.
    pub progress: Option<Vec<ProgressStep>>,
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
    pub dependencies: Vec<TaskId>,
    #[serde(default)]
    pub blocked_by: Vec<BlockingDependency>,
    pub title: String,
    pub status: TaskStatus,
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
    fn draft_definitions_accept_a_title_only_but_executable_ones_do_not() {
        let draft = TaskDefinition {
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
        let json = serde_json::to_string(&TaskStatus::Dispatched).unwrap();
        assert_eq!(json, "\"dispatched\"");
        assert_eq!(TaskStatus::Draft.as_str(), "draft");
        assert_eq!(TaskStatus::Held.as_str(), "held");
        assert_eq!(TaskStatus::Queued.as_str(), "queued");
        assert_eq!(TaskStatus::Dispatched.as_str(), "dispatched");
        assert_eq!(TaskStatus::Finished.as_str(), "finished");
        assert_eq!(TaskStatus::Cancelled.as_str(), "cancelled");
        assert!(TaskStatus::Cancelled.is_terminal());
        assert!(!TaskStatus::Draft.is_terminal());
        assert!(!TaskStatus::Held.is_terminal());
        assert!(TaskStatus::Draft.can_transition_to(TaskStatus::Queued));
        assert!(TaskStatus::Draft.can_transition_to(TaskStatus::Held));
        assert!(TaskStatus::Draft.can_transition_to(TaskStatus::Cancelled));
        assert!(!TaskStatus::Draft.can_transition_to(TaskStatus::Dispatched));
        assert!(!TaskStatus::Draft.can_transition_to(TaskStatus::Finished));
        assert!(!TaskStatus::Held.can_transition_to(TaskStatus::Draft));
        assert!(TaskStatus::Held.can_transition_to(TaskStatus::Queued));
        assert!(!TaskStatus::Held.can_transition_to(TaskStatus::Dispatched));
        assert!(TaskStatus::Held.can_transition_to(TaskStatus::Finished));
        assert!(TaskStatus::Queued.can_transition_to(TaskStatus::Finished));
        assert!(TaskStatus::Queued.can_transition_to(TaskStatus::Dispatched));
        assert!(TaskStatus::Dispatched.can_transition_to(TaskStatus::Finished));
        assert!(TaskStatus::Dispatched.can_transition_to(TaskStatus::Cancelled));
        assert!(!TaskStatus::Finished.can_transition_to(TaskStatus::Cancelled));
        assert!(!TaskStatus::Cancelled.can_transition_to(TaskStatus::Queued));
    }

    #[test]
    fn status_and_cancel_state_tokens_round_trip() {
        for status in [
            TaskStatus::Draft,
            TaskStatus::Held,
            TaskStatus::Queued,
            TaskStatus::Dispatched,
            TaskStatus::Finished,
            TaskStatus::Cancelled,
        ] {
            assert_eq!(TaskStatus::parse(status.as_str()), Some(status));
        }
        assert_eq!(TaskStatus::parse("running"), None);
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
        task.dependencies = vec![TaskId::new("task_a"), TaskId::new("task_a")];
        let duplicate = task.validate();
        assert_eq!(duplicate, Err(TaskValidationError::DuplicateDependency));
    }

    #[test]
    fn preferred_session_id_must_be_a_bounded_nonblank_string() {
        let mut task = definition();
        task.execution.preferred_session_id = Some("01a24ec8-5108-72c3-b127-dcf5aca3d2ee".into());
        assert!(task.validate().is_ok());
        task.execution.preferred_session_id = Some("".into());
        assert_eq!(
            task.validate(),
            Err(TaskValidationError::EmptyPreferredSessionId)
        );
        assert_eq!(
            validate_preferred_session_id("  "),
            Err(TaskValidationError::PreferredSessionIdInvalidCharacter)
        );
        task.execution.preferred_session_id = Some("a".repeat(MAX_PREFERRED_SESSION_ID_BYTES + 1));
        assert_eq!(
            task.validate(),
            Err(TaskValidationError::PreferredSessionIdTooLong)
        );
        task.execution.preferred_session_id = Some("-resume".into());
        assert_eq!(
            task.validate(),
            Err(TaskValidationError::PreferredSessionIdFlagLike)
        );
        task.execution.preferred_session_id = Some("a/b".into());
        assert_eq!(
            task.validate(),
            Err(TaskValidationError::PreferredSessionIdInvalidCharacter)
        );
        task.execution.preferred_session_id = Some("..".into());
        assert_eq!(
            task.validate(),
            Err(TaskValidationError::PreferredSessionIdInvalidCharacter)
        );
        task.execution.preferred_session_id = None;
        assert!(task.validate().is_ok());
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

    /// Task routing is hard only for Slot availability and required capabilities.
    #[test]
    fn routing_requires_a_free_slot_and_every_capability() {
        let routing = TaskRouting {
            required_capabilities: vec!["shell".into(), "gpu".into()],
            ..Default::default()
        };
        let mut inventory = WorkerInventory {
            slots: 1,
            capabilities: vec!["shell".into()],
            executors: vec![ExecutorKind::Claude.into()],
        };
        assert!(!routing.is_supported_by(&inventory));
        inventory.capabilities.push("gpu".into());
        assert!(routing.is_supported_by(&inventory));
        inventory.slots = 0;
        assert!(!routing.is_supported_by(&inventory));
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
            task_id: TaskId::new("task_1"),
            previous_owner_worker_id: None,
            owner_worker_id: Some(WorkerId::new("wkr_000000000000")),
            by_admin: true,
        };
        assert_eq!(
            serde_json::to_value(&payload).unwrap(),
            serde_json::json!({
                "taskId": "task_1",
                "previousOwnerWorkerId": null,
                "ownerWorkerId": "wkr_000000000000",
                "byAdmin": true
            })
        );
    }
}
