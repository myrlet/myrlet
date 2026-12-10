//! Harness activity timeline, run record, and the upload/read wire DTOs
//! (`harness-integration.md#activity-capture`, `hub-api.md#activity-item`).
//!
//! Activity is parsed by the claiming Worker from the Harness's own structured stdout and
//! uploaded over Hub HTTP. It is upserted by `(taskId, seq)`, never changes Task status,
//! and is not a verdict. The synthetic startup prompt is not an Activity item: the
//! submitted Task prompt lives on the Task and the exact raw stdout lives in the archive.
//!
//! One canonical `ActivityItem` is shared by Worker uploads, Hub storage, and Web reads.
//! `kind` selects the typed `data` payload; the common optional fields carry source
//! provenance only for diagnostics and never select the renderer.

use crate::id::TaskId;
use crate::inventory::ExecutorKind;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// One Activity timeline item. `seq` is assigned in order of first observation.
///
/// The request path identifies the Task. `seq` and `kind` are always present; `data` is the
/// typed payload selected by `kind`. The remaining fields are optional provenance: absent and
/// null both mean unknown.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityItem {
    pub seq: u64,
    pub kind: ActivityKind,
    pub data: ActivityData,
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
}

impl ActivityItem {
    /// Build an item from its kind-selected payload and provenance.
    pub fn new(seq: u64, kind: ActivityKind, data: ActivityData) -> Self {
        Self {
            seq,
            kind,
            data,
            source_type: None,
            source_subtype: None,
            source_id: None,
            parent_seq: None,
            timestamp_ms: None,
        }
    }

    /// The documented oversized-item placeholder: the same `seq` and `kind` with only the
    /// encoded item size in place of its ordinary `data`.
    pub fn omitted(seq: u64, kind: ActivityKind, omitted_bytes: u64) -> Self {
        Self::new(
            seq,
            kind,
            ActivityData::Omitted(OmittedData { omitted_bytes }),
        )
    }

    /// Whether the payload is the oversized-item placeholder rather than an ordinary payload.
    pub fn is_omitted(&self) -> bool {
        matches!(self.data, ActivityData::Omitted(_))
    }
}

/// The eleven closed Activity kinds. Each selects exactly one payload shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ActivityKind {
    Lifecycle,
    Message,
    Reasoning,
    Command,
    FileRead,
    FileChange,
    ToolCall,
    BackgroundTask,
    Notification,
    Error,
    Unknown,
}

impl ActivityKind {
    /// Kind name as serialized on the wire (also used by the stored projection).
    pub fn as_str(self) -> &'static str {
        match self {
            ActivityKind::Lifecycle => "lifecycle",
            ActivityKind::Message => "message",
            ActivityKind::Reasoning => "reasoning",
            ActivityKind::Command => "command",
            ActivityKind::FileRead => "fileRead",
            ActivityKind::FileChange => "fileChange",
            ActivityKind::ToolCall => "toolCall",
            ActivityKind::BackgroundTask => "backgroundTask",
            ActivityKind::Notification => "notification",
            ActivityKind::Error => "error",
            ActivityKind::Unknown => "unknown",
        }
    }

    /// Parse a kind name, refusing anything outside the closed vocabulary.
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "lifecycle" => ActivityKind::Lifecycle,
            "message" => ActivityKind::Message,
            "reasoning" => ActivityKind::Reasoning,
            "command" => ActivityKind::Command,
            "fileRead" => ActivityKind::FileRead,
            "fileChange" => ActivityKind::FileChange,
            "toolCall" => ActivityKind::ToolCall,
            "backgroundTask" => ActivityKind::BackgroundTask,
            "notification" => ActivityKind::Notification,
            "error" => ActivityKind::Error,
            "unknown" => ActivityKind::Unknown,
            _ => return None,
        })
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

/// Typed payload selected by [`ActivityKind`].
#[derive(Debug, Clone, PartialEq)]
pub enum ActivityData {
    Lifecycle(LifecycleData),
    Message(MessageData),
    Reasoning(ReasoningData),
    Command(CommandData),
    FileRead(FileReadData),
    FileChange(FileChangeData),
    ToolCall(ToolCallData),
    BackgroundTask(BackgroundTaskData),
    Notification(NotificationData),
    Error(ErrorData),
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

/// Common facts carried by the four tool-shaped payloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToolFacts {
    pub status: ActivityStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    /// Bounded text describing the latest observed progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
}

/// `command`: a shell invocation and its observed output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandData {
    pub status: ActivityStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stderr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
}

/// `fileRead`: an explicit file-read tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileReadData {
    pub status: ActivityStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// One-based first requested line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u64>,
    /// Requested maximum number of lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_limit: Option<u64>,
}

/// `fileChange`: one file-changing operation with an ordered per-path list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileChangeData {
    pub status: ActivityStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    pub files: Vec<FileChange>,
}

/// One path in a `fileChange`, with evidence-based line counts when available.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileChange {
    pub path: String,
    pub action: FileAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_lines: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_lines: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileAction {
    Create,
    Modify,
    Delete,
    Rename,
    Unknown,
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
    /// Structured tool input; file contents are removed before projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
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

// ---------------------------------------------------------------------------
// Serialization: `data` is the bare payload object selected by `kind`.
// ---------------------------------------------------------------------------

impl Serialize for ActivityData {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            ActivityData::Lifecycle(data) => data.serialize(serializer),
            ActivityData::Message(data) => data.serialize(serializer),
            ActivityData::Reasoning(data) => data.serialize(serializer),
            ActivityData::Command(data) => data.serialize(serializer),
            ActivityData::FileRead(data) => data.serialize(serializer),
            ActivityData::FileChange(data) => data.serialize(serializer),
            ActivityData::ToolCall(data) => data.serialize(serializer),
            ActivityData::BackgroundTask(data) => data.serialize(serializer),
            ActivityData::Notification(data) => data.serialize(serializer),
            ActivityData::Error(data) => data.serialize(serializer),
            ActivityData::Unknown(data) => data.serialize(serializer),
            ActivityData::Omitted(data) => data.serialize(serializer),
        }
    }
}

// ---------------------------------------------------------------------------
// Deserialization: read `kind`, then decode `data` into its matching payload.
// ---------------------------------------------------------------------------

const KNOWN_FIELDS: &[&str] = &[
    "seq",
    "kind",
    "data",
    "sourceType",
    "sourceSubtype",
    "sourceId",
    "parentSeq",
    "timestampMs",
];

impl<'de> Deserialize<'de> for ActivityItem {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(ActivityItemVisitor)
    }
}

struct ActivityItemVisitor;

impl<'de> Visitor<'de> for ActivityItemVisitor {
    type Value = ActivityItem;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an ActivityItem object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ActivityItem, A::Error> {
        let mut seq: Option<u64> = None;
        let mut kind: Option<ActivityKind> = None;
        let mut data: Option<serde_json::Value> = None;
        let mut source_type = None;
        let mut source_subtype = None;
        let mut source_id = None;
        let mut parent_seq = None;
        let mut timestamp_ms = None;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "seq" => seq = Some(map.next_value()?),
                "kind" => kind = Some(map.next_value()?),
                "data" => data = Some(map.next_value()?),
                "sourceType" => source_type = map.next_value()?,
                "sourceSubtype" => source_subtype = map.next_value()?,
                "sourceId" => source_id = map.next_value()?,
                "parentSeq" => parent_seq = map.next_value()?,
                "timestampMs" => timestamp_ms = map.next_value()?,
                other => {
                    return Err(serde::de::Error::unknown_field(other, KNOWN_FIELDS));
                }
            }
        }
        let seq = seq.ok_or_else(|| serde::de::Error::missing_field("seq"))?;
        let kind = kind.ok_or_else(|| serde::de::Error::missing_field("kind"))?;
        let data = data.ok_or_else(|| serde::de::Error::missing_field("data"))?;
        if kind == ActivityKind::Unknown && source_type.is_none() {
            return Err(serde::de::Error::custom(
                "an unknown Activity item requires sourceType",
            ));
        }
        let data = decode_data(kind, data).map_err(serde::de::Error::custom)?;
        Ok(ActivityItem {
            seq,
            kind,
            data,
            source_type,
            source_subtype,
            source_id,
            parent_seq,
            timestamp_ms,
        })
    }
}

/// Decode a payload for `kind`, or the oversized placeholder.
fn decode_data(kind: ActivityKind, value: serde_json::Value) -> Result<ActivityData, String> {
    // The placeholder replaces `data` for any kind with one positive integer field.
    if let serde_json::Value::Object(map) = &value {
        if map.len() == 1 && map.contains_key("omittedBytes") {
            let omitted = serde_json::from_value::<OmittedData>(value)
                .map_err(|error| format!("invalid omittedBytes placeholder: {error}"))?;
            return Ok(ActivityData::Omitted(omitted));
        }
    }
    fn parse<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, String> {
        serde_json::from_value(value).map_err(|error| error.to_string())
    }
    Ok(match kind {
        ActivityKind::Lifecycle => ActivityData::Lifecycle(parse(value)?),
        ActivityKind::Message => ActivityData::Message(parse(value)?),
        ActivityKind::Reasoning => ActivityData::Reasoning(parse(value)?),
        ActivityKind::Command => ActivityData::Command(parse(value)?),
        ActivityKind::FileRead => ActivityData::FileRead(parse(value)?),
        ActivityKind::FileChange => ActivityData::FileChange(parse(value)?),
        ActivityKind::ToolCall => ActivityData::ToolCall(parse(value)?),
        ActivityKind::BackgroundTask => ActivityData::BackgroundTask(parse(value)?),
        ActivityKind::Notification => ActivityData::Notification(parse(value)?),
        ActivityKind::Error => ActivityData::Error(parse(value)?),
        ActivityKind::Unknown => ActivityData::Unknown(parse(value)?),
    })
}

/// How the final native Harness turn that ran ended
/// (`harness-integration.md#run-record-and-execution-outcome`).
///
/// It is an observation of the Harness's own terminal record only: `completed` never means
/// the work succeeded, a Deliverable exists, or the Owner accepted it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunEndOutcome {
    /// The final turn reached its ordinary native terminal state.
    Completed,
    /// The final turn conclusively failed natively (for example exhausted provider retries).
    Failed,
    /// The final turn ended through an explicit native interruption.
    Interrupted,
}

impl RunEndOutcome {
    /// The canonical stored form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }

    /// Parse a stored value; unknown text is a corrupt row, never a default.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }
}

/// One per-Task run record: the Executor kind, observed model and session, timings, the
/// final native turn outcome, and normalized token usage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunRecord {
    pub executor_kind: ExecutorKind,
    /// Model read from the Harness output only; `null` when not emitted.
    pub model: Option<String>,
    /// Harness session/thread id; observational only, never reused to resume.
    pub session_id: Option<String>,
    /// Harness process spawn time on the Worker clock.
    pub started_at_ms: Option<i64>,
    /// Harness process exit time on the Worker clock.
    pub ended_at_ms: Option<i64>,
    /// How the final native turn ended; `null` means no conclusive native ending was
    /// observed. Absent is not success. Historical records carry no value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_outcome: Option<RunEndOutcome>,
    pub usage: Option<Usage>,
}

/// Normalized token usage; any value a Harness does not emit stays `null`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Usage {
    /// Non-cached input tokens.
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    /// Codex only.
    pub reasoning_tokens: Option<u64>,
}

impl Usage {
    /// Add another observation, treating absent counters as unknown zero. A field absent from
    /// both sides stays `None`; a field observed in either becomes a concrete total.
    pub fn accumulate(&mut self, other: &Usage) {
        fn add(target: &mut Option<u64>, value: Option<u64>) {
            if let Some(amount) = value {
                *target = Some(target.unwrap_or(0).saturating_add(amount));
            }
        }
        add(&mut self.input_tokens, other.input_tokens);
        add(&mut self.output_tokens, other.output_tokens);
        add(&mut self.cache_read_tokens, other.cache_read_tokens);
        add(&mut self.cache_write_tokens, other.cache_write_tokens);
        add(&mut self.reasoning_tokens, other.reasoning_tokens);
    }
}

/// `POST /v1/worker/tasks/{taskId}/activity` request: the run record, Activity items, and
/// the optional Summary. `items` are upserted by `(taskId, seq)`; `run` merges field by
/// field; `summary` replaces the stored Summary when present.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityUploadRequest {
    pub run: Option<RunRecord>,
    #[serde(default)]
    pub items: Vec<ActivityItem>,
    pub summary: Option<String>,
}

/// Acknowledgement of one Activity upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityUploadReceipt {
    pub task_id: TaskId,
    /// Items accepted by this upload (each replacing the row with its `seq`).
    pub stored: u64,
    /// Whether any stored Activity item row or run field or the Summary changed.
    pub changed: bool,
}

/// `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` response: a `seq`-ordered page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPage {
    pub task_id: TaskId,
    pub items: Vec<ActivityItem>,
    /// Cursor for the next page: pass as `after`. Only present when more items exist.
    pub next_seq: Option<u64>,
    /// `true` when more Activity items exist beyond this page.
    pub truncated: bool,
}

#[cfg(test)]
mod tests;
