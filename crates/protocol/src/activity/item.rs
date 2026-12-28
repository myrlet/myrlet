//! Typed Activity item, discriminator, payload DTOs, and lifecycle boundaries.

use serde::{Deserialize, Serialize};

/// One Activity timeline item. `seq` is assigned in order of first observation.
///
/// The request path identifies the Task. `seq` and `kind` are always present; `data` is the
/// typed payload selected by `kind`. The remaining fields are optional provenance: absent and
/// null both mean unknown. `round_number` is the optional, immutable, evidence-backed Round
/// attribution; Activity remains one Task-global timeline with a single `seq` sequence.
/// `parent_seq` stays optional because a parent may be unknown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityItem {
    pub seq: u64,
    #[serde(flatten)]
    pub data: ActivityData,
    /// The Task-local source Round when the execution boundary proves it; absent means the
    /// origin is not established.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_subtype: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    /// The `seq` of a known logical parent item in this Task, when the source reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_seq: Option<u64>,
    /// Source time in Unix milliseconds; absent when the source provides none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp_ms: Option<i64>,
    /// Hub receipt time in Unix milliseconds, assigned on the first successful insert of
    /// this `(taskId, seq)` and immutable across updates, retries and restarts. Absent for
    /// historical rows and whenever the Hub has no receipt observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received_at_ms: Option<i64>,
}

impl ActivityItem {
    /// Build an item from its kind-selected payload and provenance.
    pub fn new(seq: u64, data: ActivityData) -> Self {
        Self {
            seq,
            data,
            round_number: None,
            source_type: None,
            source_subtype: None,
            source_id: None,
            parent_seq: None,
            timestamp_ms: None,
            received_at_ms: None,
        }
    }

    /// Reject a supplied zero Round; absence stays valid for unknown provenance.
    pub fn validate_round_number(&self) -> Result<(), String> {
        if self.round_number == Some(0) {
            return Err("activity roundNumber must be positive".to_owned());
        }
        Ok(())
    }

    /// `receivedAtMs` is Hub-assigned only; a Worker upload may never supply or override it.
    pub fn validate_received_at_ms(&self) -> Result<(), String> {
        if self.received_at_ms.is_some() {
            return Err("activity receivedAtMs is assigned by the Hub".to_owned());
        }
        Ok(())
    }

    /// The documented oversized-item placeholder: the same `seq` with only the
    /// encoded item size in place of its ordinary `data`.
    pub fn omitted(seq: u64, omitted_bytes: u64) -> Self {
        Self::new(seq, ActivityData::Omitted(OmittedData { omitted_bytes }))
    }

    /// Whether the payload is the oversized-item placeholder rather than an ordinary payload.
    pub fn is_omitted(&self) -> bool {
        matches!(self.data, ActivityData::Omitted(_))
    }
}

/// Lifecycle status of a logical item as observed from the Harness output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityStatus {
    Running,
    Completed,
    /// The observation ended before a completion arrived, or the evidence is ambiguous.
    Incomplete,
}

/// One discriminator owns the wire kind and payload together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "data",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum ActivityData {
    Lifecycle(LifecycleData),
    Message(MessageData),
    Reasoning(ReasoningData),
    ToolCall(ToolCallData),
    BackgroundTask(BackgroundTaskData),
    Notification(NotificationData),
    Error(ErrorData),
    /// The canonical final output of a Round: the complete assistant text or the
    /// non-Harness Worker's real final output. It is the one Activity kind a Round Result
    /// may reference; it is never fabricated for a Worker that produced no output.
    Output(OutputData),
    Unknown(UnknownData),
    /// The bounded placeholder for an individually oversized item.
    Omitted(OmittedData),
}

/// `lifecycle`: a session, agent, or turn boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleData {
    pub scope: LifecycleScope,
    pub phase: LifecyclePhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub will_retry: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aborted: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleScope {
    Session,
    Agent,
    Turn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecyclePhase {
    Start,
    End,
    Settled,
}

/// Whether `stop_reason` names an ordinary successful Turn ending that carries no lifecycle
/// state change and is omitted as a plain per-LLM-step boundary.
pub fn is_plain_step_stop_reason(reason: &str) -> bool {
    matches!(
        reason.trim().to_ascii_lowercase().as_str(),
        "completed" | "success" | "stop" | "end_turn"
    )
}

impl LifecycleData {
    /// Whether this is a plain per-LLM-step Turn start/end that carries no lifecycle state
    /// change. Session and Agent boundaries, settled observations, and Turn boundaries with
    /// an abnormal stop reason or retry/abort flags stay in Activity; plain Turn start/end
    /// pairs are per-step noise and are not persisted to `task_activity`.
    pub fn is_plain_step_boundary(&self) -> bool {
        if self.scope != LifecycleScope::Turn || self.phase == LifecyclePhase::Settled {
            return false;
        }
        if self.aborted == Some(true) || self.will_retry == Some(true) {
            return false;
        }
        self.stop_reason
            .as_deref()
            .is_none_or(is_plain_step_stop_reason)
    }
}

impl ActivityData {
    /// Whether this payload is a plain per-step Turn boundary omitted from persistence.
    pub fn is_plain_step_boundary(&self) -> bool {
        matches!(self, ActivityData::Lifecycle(data) if data.is_plain_step_boundary())
    }
}

/// `message`: genuine user, system, or assistant content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageData {
    pub role: MessageRole,
    pub status: ActivityStatus,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_synthetic: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    Assistant,
    User,
    System,
}

/// `reasoning`: an emitted reasoning block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReasoningData {
    pub status: ActivityStatus,
    /// Non-redacted reasoning text the provider emitted for display, when it did so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Provider-designated summary, distinct from emitted `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_tokens: Option<u64>,
}

/// Normalized category of a `toolCall`, independent of the Harness's native tool name.
///
/// `name` keeps the original Harness vocabulary; `category` is an optional, purely
/// observational classification that lets clients filter or group tool calls without
/// hardcoding per-Harness tool names. Absence means unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallCategory {
    /// Shell or command execution.
    Shell,
    /// Reading files or inspecting file trees.
    Read,
    /// Modifying existing files or paths.
    Edit,
    /// Writing file contents.
    Write,
    /// An MCP server or MCP resource tool.
    Mcp,
    /// Any other tool, including tools the adapter cannot classify.
    Other,
}

/// `toolCall`: a named tool without a specialized kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolCallData {
    pub status: ActivityStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    pub name: String,
    /// Optional normalized category derived from the native tool kind or name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<ToolCallCategory>,
    /// Structured tool input; file contents are removed before projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Set when `output` is a bounded preview of oversized tool output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// Original UTF-8 byte length of the tool output before preview truncation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_bytes: Option<u64>,
}

/// `backgroundTask`: a Harness-owned background task, scoped to this run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BackgroundTaskData {
    pub task_id: String,
    pub status: ActivityStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The Harness's own status vocabulary, verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// `notification`: a standalone notice, such as a published code change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotificationData {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// Absolute HTTP(S) destination only; the client re-validates before linking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `error`: an explicit Harness, stream, or turn error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ErrorData {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// `output`: the canonical final output of a Round.
///
/// For a Harness Worker this is the last complete assistant message of the Round; for a
/// non-Harness Worker it is that Worker's actual final output. It is captured at the
/// serialized lifecycle boundary, never resampled from a moving tail, and bounded by
/// [`MAX_OUTPUT_TEXT_BYTES`]. Only one such item per Round is canonical.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutputData {
    pub text: String,
}

/// `unknown`: a previously unseen native event or content subtype.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnknownData {
    /// Occurrences of this native type/subtype observed so far.
    pub count: u64,
}

/// The oversized-item placeholder: only the encoded item size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OmittedData {
    pub omitted_bytes: u64,
}
