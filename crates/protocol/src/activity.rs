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
use serde::{Deserialize, Serialize};

/// Upper bound on the `text` of one final output item (`ActivityData::Output`).
///
/// It matches the existing Activity message-text bound, so a captured canonical final
/// output never exceeds the size an ordinary assistant message already may.
pub const MAX_OUTPUT_TEXT_BYTES: usize = 64 * 1024;

/// Upper bound on a `toolCall` output preview (`ToolCallData::output`), in UTF-8 bytes.
///
/// Activity is a timeline preview; the exact stdout remains in the raw Task archive. An
/// oversized output keeps a UTF-8-safe head and tail around an explicit truncation marker,
/// and the item records `truncated: true` with `originalBytes`.
pub const MAX_TOOL_OUTPUT_PREVIEW_BYTES: usize = 4 * 1024;

/// Maximum serialized `payload_json` bytes for one persisted `toolCall` Activity item.
///
/// JSON escaping can make a 4 KiB raw preview larger on disk, so the Hub guardrail enforces
/// this whole-row byte budget and shrinks the preview (or stores the canonical `omitted`
/// placeholder when non-output fields alone exceed it).
pub const MAX_TOOL_CALL_PAYLOAD_BYTES: usize = 8 * 1024;

/// Upper bound on a `reasoning` text preview (`ReasoningData::text`), in UTF-8 bytes.
///
/// Activity is a timeline preview; exact emitted reasoning remains in the raw Task archive.
/// Oversized text keeps a UTF-8-safe head and tail around an explicit truncation marker.
pub const MAX_REASONING_TEXT_BYTES: usize = 8 * 1024;

/// Maximum serialized `payload_json` bytes for one persisted `reasoning` Activity item.
///
/// JSON escaping can make an 8 KiB raw preview larger on disk, so the Hub guardrail enforces
/// this whole-row byte budget and shrinks the text (or stores the canonical `omitted`
/// placeholder when non-text fields alone exceed it).
pub const MAX_REASONING_PAYLOAD_BYTES: usize = 8 * 1024;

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

impl ReasoningData {
    /// Bound `text` to [`MAX_REASONING_TEXT_BYTES`] with a UTF-8-safe head and tail.
    ///
    /// Text within the limit is untouched. Oversized text keeps roughly half the budget at
    /// each end around an explicit truncation marker. This is idempotent for an already-bounded
    /// preview.
    pub fn bound_text(&mut self) {
        let Some(text) = self.text.as_ref() else {
            return;
        };
        if text.len() <= MAX_REASONING_TEXT_BYTES {
            return;
        }
        self.text = Some(truncate_head_tail(text, MAX_REASONING_TEXT_BYTES));
    }

    /// Re-fit `text` to at most `raw_budget` UTF-8 bytes while preserving the original text's
    /// head and tail and a single truncation marker.
    ///
    /// Returns `false` when the budget cannot even hold the explicit marker. Try each
    /// budget on a fresh clone of the [`Self::bound_text`] result: only text that
    /// exceeded the Worker limit can carry a truncation marker at this point.
    pub fn fit_text(&mut self, raw_budget: usize) -> bool {
        let Some(current) = self.text.as_ref() else {
            return true;
        };
        if current.len() <= raw_budget {
            return true;
        }
        let (head_source, tail_source, original_len) = self.fit_sources(current);
        let Some(preview) =
            render_output_preview(head_source, tail_source, original_len, raw_budget)
        else {
            return false;
        };
        self.text = Some(preview);
        true
    }

    /// Smallest raw preview budget that can hold the explicit truncation marker for the
    /// current text. Budgets below this return `false` from [`Self::fit_text`]; the Hub
    /// searches only the feasible range above it.
    pub fn minimum_text_budget(&self) -> Option<usize> {
        let current = self.text.as_ref()?;
        let (_, _, original_len) = self.fit_sources(current);
        Some(format!("\n... [truncated {original_len} bytes] ...\n").len())
    }

    fn fit_sources<'a>(&'a self, current: &'a str) -> (&'a str, &'a str, u64) {
        match split_output_preview(current, None) {
            Some(preview) if preview.2 > MAX_REASONING_TEXT_BYTES as u64 => preview,
            _ => (current, current, current.len() as u64),
        }
    }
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

impl ToolCallData {
    /// Bound `output` to [`MAX_TOOL_OUTPUT_PREVIEW_BYTES`] with a UTF-8-safe head and tail.
    ///
    /// Outputs within the limit are untouched. An oversized output keeps roughly half the
    /// budget at each end and reports `truncated: true` with the original byte count. This is
    /// idempotent for an already-bounded preview.
    pub fn bound_output_preview(&mut self) {
        let Some(output) = self.output.as_ref() else {
            return;
        };
        if output.len() <= MAX_TOOL_OUTPUT_PREVIEW_BYTES {
            return;
        }
        let original = self.original_output_bytes().unwrap_or(output.len() as u64);
        self.output = Some(truncate_head_tail(output, MAX_TOOL_OUTPUT_PREVIEW_BYTES));
        self.truncated = Some(true);
        self.original_bytes = Some(original);
    }

    /// The true original output byte count when known, otherwise the current output length.
    pub fn original_output_bytes(&self) -> Option<u64> {
        self.output.as_ref().map(|output| {
            self.original_bytes
                .unwrap_or(output.len() as u64)
                .max(output.len() as u64)
        })
    }

    /// Re-fit `output` to at most `raw_budget` UTF-8 bytes while preserving the original
    /// output's head and tail and a single truncation marker.
    ///
    /// Returns `false` when the budget cannot even hold the explicit marker. An already
    /// bounded preview is split back into its retained head and tail before re-rendering, so
    /// repeated guardrail passes never double-mark and keep the true `originalBytes`.
    pub fn fit_output_preview(&mut self, raw_budget: usize) -> bool {
        let Some(current) = self.output.as_ref() else {
            return true;
        };
        if current.len() <= raw_budget {
            return true;
        }
        let (head_source, tail_source, original_len) = self.fit_sources(current);
        let Some(preview) =
            render_output_preview(head_source, tail_source, original_len, raw_budget)
        else {
            return false;
        };
        self.output = Some(preview);
        self.truncated = Some(true);
        self.original_bytes = Some(original_len);
        true
    }

    /// Smallest raw preview budget that can hold the explicit truncation marker for the
    /// current true original byte count. Budgets below this return `false` from
    /// [`Self::fit_output_preview`]; the Hub searches only the feasible range above it.
    pub fn minimum_output_preview_budget(&self) -> Option<usize> {
        let current = self.output.as_ref()?;
        let (_, _, original_len) = self.fit_sources(current);
        Some(format!("\n... [truncated {original_len} bytes] ...\n").len())
    }

    fn fit_sources<'a>(&'a self, current: &'a str) -> (&'a str, &'a str, u64) {
        let split = if self.truncated == Some(true) {
            split_output_preview(current, self.original_bytes)
        } else {
            None
        };
        match split {
            Some((head, tail, original)) => (head, tail, original),
            None => {
                let original = self
                    .original_bytes
                    .unwrap_or(current.len() as u64)
                    .max(current.len() as u64);
                (current, current, original)
            }
        }
    }
}

const PREVIEW_MARKER_PREFIX: &str = "\n... [truncated ";
const PREVIEW_MARKER_SUFFIX: &str = " bytes] ...\n";

/// Split a previously rendered head+tail preview back into its retained head, retained tail,
/// and true original byte count. The marker's omitted count must agree with the retained
/// content so incidental marker-like text in the original output is not mistaken for ours.
fn split_output_preview(output: &str, declared_original: Option<u64>) -> Option<(&str, &str, u64)> {
    let mut search = 0usize;
    while let Some(relative) = output[search..].find(PREVIEW_MARKER_PREFIX) {
        let start = search + relative;
        let count_start = start + PREVIEW_MARKER_PREFIX.len();
        if let Some(suffix_relative) = output[count_start..].find(PREVIEW_MARKER_SUFFIX) {
            let count_end = count_start + suffix_relative;
            let count = &output[count_start..count_end];
            if !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit()) {
                if let Ok(omitted) = count.parse::<u64>() {
                    let tail_start = count_end + PREVIEW_MARKER_SUFFIX.len();
                    let head = &output[..start];
                    let tail = &output[tail_start..];
                    let retained = (head.len() + tail.len()) as u64;
                    // Without an explicit original byte count (reasoning), only a
                    // centered marker can be ours. The odd byte goes to the tail and
                    // each end can lose up to three bytes at a UTF-8 boundary.
                    let centered = head.len() <= tail.len() + 3 && tail.len() <= head.len() + 4;
                    if let Some(original) = retained.checked_add(omitted) {
                        if declared_original.map_or(centered, |declared| original == declared) {
                            return Some((head, tail, original));
                        }
                    }
                }
            }
        }
        search = start + 1;
    }
    None
}

/// Render a UTF-8-safe head+tail preview no larger than `raw_budget` bytes from the retained
/// head and tail sources, reporting omitted bytes relative to `original_bytes`.
fn render_output_preview(
    head_source: &str,
    tail_source: &str,
    original_bytes: u64,
    raw_budget: usize,
) -> Option<String> {
    let marker_reserve = format!("\n... [truncated {original_bytes} bytes] ...\n");
    if raw_budget < marker_reserve.len() {
        return None;
    }
    let available = raw_budget - marker_reserve.len();
    let head_budget = available / 2;
    let tail_budget = available - head_budget;
    let mut head_end = head_budget.min(head_source.len());
    while head_end > 0 && !head_source.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = tail_source.len().saturating_sub(tail_budget);
    while tail_start < tail_source.len() && !tail_source.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if std::ptr::eq(head_source.as_ptr(), tail_source.as_ptr()) && head_end > tail_start {
        return None;
    }
    let retained = head_end + (tail_source.len() - tail_start);
    let omitted = original_bytes.saturating_sub(retained as u64);
    let preview = format!(
        "{}\n... [truncated {omitted} bytes] ...\n{}",
        &head_source[..head_end],
        &tail_source[tail_start..]
    );
    (preview.len() <= raw_budget).then_some(preview)
}

/// Truncate `text` to at most `limit` UTF-8 bytes, keeping a head and tail around an explicit
/// marker in the middle. The caller guarantees `text.len() > limit` and a sane limit.
fn truncate_head_tail(text: &str, limit: usize) -> String {
    // Reserve the widest marker this value can need; the actual omitted count has no more
    // digits, so the result can never exceed `limit`.
    let marker_reserve = format!("\n... [truncated {} bytes] ...\n", text.len());
    let available = limit.saturating_sub(marker_reserve.len());
    let head_budget = available / 2;
    let tail_budget = available - head_budget;
    let mut head_end = head_budget.min(text.len());
    while head_end > 0 && !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = text.len().saturating_sub(tail_budget);
    while tail_start < text.len() && !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    if head_end > tail_start {
        // Only possible for an extremely small limit; fall back to a valid prefix.
        let mut end = limit.min(text.len());
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_owned();
    }
    let omitted = text.len() - head_end - (text.len() - tail_start);
    format!(
        "{}\n... [truncated {omitted} bytes] ...\n{}",
        &text[..head_end],
        &text[tail_start..]
    )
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

wire_tokens! {
    RunEndOutcome {
        Completed => "completed",
        Failed => "failed",
        Interrupted => "interrupted",
    }
}

/// One per-Task run record: the Executor kind, observed model and session, and timings,
/// plus the final native turn outcome. Usage is normalized per Round, so it is never
/// repeated here.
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
    /// Codex `reasoningOutputTokens` or ACP `thoughtTokens`; a detail subset of
    /// `output_tokens`.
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

/// `POST /v1/worker/tasks/{taskId}/activity` request: the run record and Activity items.
///
/// `items` are upserted by `(taskId, seq)`; `run` merges field by field. Round settlement
/// and the canonical final output travel on the ordered lifecycle report, not here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityUploadRequest {
    pub run: Option<RunRecord>,
    #[serde(default)]
    pub items: Vec<ActivityItem>,
}

/// Acknowledgement of one Activity upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityUploadReceipt {
    pub task_id: TaskId,
    /// Items accepted for persistence by this upload (each replacing the row with its
    /// `seq`). Omitted plain per-step lifecycle items are not counted.
    pub stored: u64,
    /// Whether any stored Activity item row or run field changed.
    pub changed: bool,
}

/// `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` response: a `seq`-ordered
/// page of this Task. Activity is not filtered by Round.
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
