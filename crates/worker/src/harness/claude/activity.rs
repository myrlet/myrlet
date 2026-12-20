//! Claude Code bidirectional `stream-json` events.
//!
//! `system/init` supplies the session and model once per turn; the first one opens the session.
//! Assistant text, thinking and tool-use blocks each seed their own item. `tool_use`,
//! `tool_result` and `tool_progress` pair by tool ID. Tool names are native. Background task
//! starts, progress, updates, notifications and live-set snapshots reconcile by task ID, while
//! explicitly foreground task lifecycle records are excluded from Activity, and
//! `system/code_change_published` is a standalone notification. Each `result` closes one turn
//! (so a multi-turn process has several). Its `result` text is not Activity: the Round Result
//! is the last complete `result.result` field. An error `result` emits an error item.
//!
//! `control_request` and `control_response` are protocol exchanges, and
//! `system/session_state_changed` is a connection-state notice: none produce Activity and none
//! are counted as `unknown`. Replayed `user` records (`--replay-user-messages`) echo what the
//! Worker sent: the first is the startup prompt, which is excluded from Activity, while later
//! ones are genuine input and each becomes one `user` message.
//!
//! Only top-level and previously unseen nested events are projected. Non-redacted `thinking`
//! text is bounded Activity data; signatures, redacted/encrypted blocks, file contents and
//! stream deltas stay only in the raw archive.

use std::collections::HashMap;

use serde_json::{Map, Value};

use protocol as p;

use crate::activity::{
    bool_field, bounded, error_event, first_string, first_u64, lifecycle_event, message_event,
    notification_event, reasoning_event, string_field, ActivityEvent, ActivityStatus,
    RunEndOutcome, RunFacts,
};

mod background;
mod tools;
use tools::PendingTool;

/// Top-level event types that are known but never produce an Activity item.
const IGNORED_TYPES: &[&str] = &[
    "stream_event",
    "status",
    "hook_started",
    "hook_progress",
    "hook_response",
    "control_request",
    "control_response",
    "command_lifecycle",
    "rate_limit_event",
    "auth_status",
    "tool_use_summary",
];
/// System subtypes that are known but never produce an Activity item.
const IGNORED_SYSTEM: &[&str] = &[
    "hook_started",
    "hook_progress",
    "hook_response",
    "status",
    "session_state_changed",
    "api_retry",
    "compact_boundary",
    "commands_changed",
    "informational",
    "instruction_size_warning",
    "local_command",
    "memory_recall",
    "microcompact_boundary",
    "model_consent_fallback",
    "model_fallback",
    "model_refusal_fallback",
    "model_refusal_no_fallback",
    "permission_check_status",
    "permission_denied",
    "permission_retry",
    "per_turn_effort_changed",
    "post_turn_summary",
    "scheduled_task_fire",
    "stop_hook_summary",
    "task_list_status",
    "task_summary",
    "turn_duration",
];

/// Claude sometimes emits very large thinking blocks. Keep the live Activity projection
/// bounded; the exact stdout remains in the raw archive.
const THINKING_TEXT_LIMIT: usize = 64 * 1024;

#[derive(Default)]
pub struct ClaudeParser {
    tools: HashMap<String, PendingTool>,
    unknown: HashMap<String, u64>,
    /// Replayed user inputs seen: the first is the echoed startup prompt, which is excluded.
    replayed_user_messages: u64,
    session_started: bool,
    /// A native turn is open (a Turn Start was emitted and its Turn End not yet).
    turn_open: bool,
    background: background::BackgroundActivity,
}

impl ClaudeParser {
    pub(crate) fn new() -> Self {
        Self::default()
    }
    pub(crate) fn push(
        &mut self,
        value: &Value,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(obj) = value.as_object() else {
            return;
        };
        // The session identity is fixed by the first `system/init`; a later record must not
        // move the run onto a different session (an interrupt capture can carry another id).
        if facts.session_id.is_none() {
            if let Some(session) = string_field(obj, "session_id") {
                facts.session_id = Some(session.to_owned());
            }
        }
        let timestamp = claude_timestamp(obj);
        let parent = nested_parent(obj);
        match string_field(obj, "type") {
            Some("system") => self.push_system(obj, facts, parent.as_deref(), timestamp, out),
            Some("assistant") => self.push_assistant(obj, parent.as_deref(), timestamp, out),
            Some("user") => self.push_user(obj, parent.as_deref(), timestamp, out),
            Some("tool_progress") => self.push_progress(obj, timestamp, out),
            Some("result") => self.push_result(obj, facts, timestamp, out),
            Some(kind) if IGNORED_TYPES.contains(&kind) => {}
            Some(kind) => {
                let subtype = string_field(obj, "subtype");
                self.unknown_event(kind, subtype, parent.as_deref(), timestamp, out);
            }
            None => {}
        }
    }

    fn push_system(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(subtype) = string_field(obj, "subtype") else {
            return;
        };
        match subtype {
            "init" => {
                if let Some(model) = string_field(obj, "model") {
                    facts.model = Some(model.to_owned());
                }
                if let Some(session) = string_field(obj, "session_id") {
                    // The first init fixes the session; a re-emitted init keeps it.
                    facts.session_id.get_or_insert_with(|| session.to_owned());
                }
                // A bidirectional process re-emits `init` at each turn; the session boundary
                // is opened once, like `thread/started` for Codex.
                if !self.session_started {
                    self.session_started = true;
                    out.push(with_parent(
                        lifecycle_event(p::LifecycleScope::Session, p::LifecyclePhase::Start),
                        parent,
                        "system",
                        Some("init"),
                        None,
                        timestamp,
                    ));
                }
                // The bidirectional process opens a native turn per `init`; the Session stays
                // open across all of them. Opening a turn voids the previous turn's outcome
                // until this turn's own terminal record arrives.
                if !self.turn_open {
                    self.turn_open = true;
                    facts.end_outcome = None;
                    out.push(with_parent(
                        lifecycle_event(p::LifecycleScope::Turn, p::LifecyclePhase::Start),
                        parent,
                        "system",
                        Some("init"),
                        None,
                        timestamp,
                    ));
                }
            }
            "task_started" => self.background.task_started(obj, parent, timestamp, out),
            "task_progress" => self.background.task_progress(obj, parent, timestamp, out),
            "task_updated" => self.background.task_updated(obj, parent, timestamp, out),
            "task_notification" => self
                .background
                .task_notification(obj, parent, timestamp, out),
            "background_tasks_changed" => self.background.snapshot(obj, parent, timestamp, out),
            "code_change_published" => {
                let provider = first_string(obj, &["provider"]);
                let identifier = first_string(obj, &["identifier", "change_id", "id"]);
                let action =
                    first_string(obj, &["action"]).unwrap_or_else(|| "published".to_owned());
                let url = first_string(obj, &["url"]);
                let text = match (&provider, &identifier) {
                    (Some(provider), Some(id)) => format!("{provider} {action} {id}"),
                    _ => format!("code change {action}"),
                };
                let mut event = notification_event(p::NotificationData {
                    text,
                    action: Some(action),
                    provider,
                    identifier,
                    url,
                });
                event.timestamp_ms = timestamp;
                tag(&mut event, "system", Some("code_change_published"), None);
                attach_parent(&mut event, parent);
                out.push(event);
            }
            "thinking_tokens" => {
                // Estimates are only attributable when the event names a block. Otherwise the
                // estimate stays run-scoped and the raw archive keeps it.
                if let Some(block) = first_string(obj, &["block_id", "thinking_id", "id"]) {
                    let tokens = first_u64(obj, &["estimated_tokens", "estimatedTokens"]);
                    if let Some(tokens) = tokens {
                        let mut event = reasoning_event(
                            Some(format!("think:{block}")),
                            p::ReasoningData {
                                status: ActivityStatus::Running,
                                text: None,
                                display_summary: None,
                                duration_ms: None,
                                estimated_tokens: Some(tokens),
                            },
                        );
                        event.timestamp_ms = timestamp;
                        tag(&mut event, "system", Some("thinking_tokens"), Some(block));
                        attach_parent(&mut event, parent);
                        out.push(event);
                    }
                }
            }
            other if IGNORED_SYSTEM.contains(&other) => {}
            other => self.unknown_event("system", Some(other), parent, timestamp, out),
        }
    }

    fn push_assistant(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let uuid = string_field(obj, "uuid").map(str::to_owned);
        let Some(blocks) = content_blocks(obj) else {
            return;
        };
        for (index, block) in blocks.iter().enumerate() {
            let Some(block) = block.as_object() else {
                continue;
            };
            let block_type = string_field(block, "type").unwrap_or("unknown");
            let key = uuid.as_ref().map(|uuid| format!("blk:{uuid}:{index}"));
            match block_type {
                "text" => {
                    if let Some(text) = string_field(block, "text") {
                        if !text.is_empty() {
                            let mut event =
                                message_event(key, p::MessageRole::Assistant, text.to_owned());
                            event.timestamp_ms = timestamp;
                            tag(&mut event, "assistant", Some("text"), None);
                            attach_parent(&mut event, parent);
                            out.push(event);
                        }
                    }
                }
                "thinking" => {
                    // A non-redacted `thinking` string is genuine emitted reasoning text. Keep it
                    // distinct from the provider's optional display summary, and never read the
                    // opaque signature.
                    let text = string_field(block, "thinking")
                        .filter(|text| !text.trim().is_empty())
                        .map(|text| bounded(text.to_owned(), THINKING_TEXT_LIMIT));
                    let display =
                        first_string(block, &["displaySummary", "display_summary", "summary"])
                            .filter(|text| !text.trim().is_empty())
                            .map(|text| bounded(text, 4096));
                    if text.is_none() && display.is_none() {
                        continue;
                    }
                    let duration = first_u64(block, &["durationMs", "duration_ms"]);
                    let estimated = first_u64(block, &["estimatedTokens", "estimated_tokens"]);
                    let mut event = reasoning_event(
                        key,
                        p::ReasoningData {
                            status: ActivityStatus::Completed,
                            text,
                            display_summary: display,
                            duration_ms: duration,
                            estimated_tokens: estimated,
                        },
                    );
                    event.timestamp_ms = timestamp;
                    tag(&mut event, "assistant", Some("thinking"), None);
                    attach_parent(&mut event, parent);
                    out.push(event);
                }
                // The encrypted block and its signature are hidden payloads, never Activity.
                "redacted_thinking" => {}
                "tool_use" => {
                    let (Some(id), Some(name)) =
                        (string_field(block, "id"), string_field(block, "name"))
                    else {
                        continue;
                    };
                    out.push(self.start_tool(id, name, block.get("input"), parent, timestamp));
                }
                other => {
                    self.unknown_event("assistant", Some(other), parent, timestamp, out);
                }
            }
        }
    }

    fn push_user(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let uuid = string_field(obj, "uuid").map(str::to_owned);
        // `--replay-user-messages` echoes each user message the Worker sent. The first is the
        // startup prompt (not an Activity item); every later one is genuine input.
        let replayed_prompt = if obj.get("isReplay").and_then(Value::as_bool) == Some(true) {
            self.replayed_user_messages += 1;
            self.replayed_user_messages == 1
        } else {
            false
        };
        let Some(blocks) = content_blocks(obj) else {
            return;
        };
        for (index, block) in blocks.iter().enumerate() {
            let Some(block) = block.as_object() else {
                continue;
            };
            match string_field(block, "type") {
                Some("tool_result") => {
                    self.finish_tool(block, timestamp, out);
                }
                Some("text") => {
                    let Some(text) = string_field(block, "text") else {
                        continue;
                    };
                    if text.is_empty() || replayed_prompt {
                        continue;
                    }
                    let key = uuid.as_ref().map(|uuid| format!("ublk:{uuid}:{index}"));
                    let mut event = message_event(key, p::MessageRole::User, text.to_owned());
                    event.timestamp_ms = timestamp;
                    if let p::ActivityData::Message(data) = &mut event.data {
                        data.is_synthetic = source_bool(block, obj, "isSynthetic", "is_synthetic");
                    }
                    tag(&mut event, "user", Some("text"), None);
                    attach_parent(&mut event, parent);
                    out.push(event);
                }
                Some(other) => {
                    self.unknown_event("user", Some(other), parent, timestamp, out);
                }
                None => {}
            }
        }
    }

    fn push_result(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        if is_empty_task_notification_result(obj) {
            return;
        }
        // The result of the initial `init` is the authoritative session id; an interrupted
        // turn's result must not move the run onto a different session.
        if facts.session_id.is_none() {
            if let Some(session) = string_field(obj, "session_id") {
                facts.session_id = Some(session.to_owned());
            }
        }
        let text = string_field(obj, "result").map(str::to_owned);
        let is_error = bool_field(obj, "is_error") == Some(true);
        let terminal_reason = string_field(obj, "terminal_reason").map(str::to_owned);
        let raw_stop_reason = first_string(obj, &["stop_reason", "terminal_reason", "subtype"]);
        // This turn is now the last one that ran, so its terminal state is the run outcome.
        // `terminal_reason` is authoritative; `subtype` is not (a provider failure still
        // reports `subtype: "success"` on 2.1.3xx). An unrecognized reason is logged: an
        // error flag still makes it a conclusive failure, otherwise it stays unknown.
        let outcome = classify_result(is_error, terminal_reason.as_deref());
        // The Turn End uses the same authoritative classification, so an explicitly failed
        // turn cannot look like a plain successful step even when `subtype`/`stop_reason`
        // says success. A completed turn still preserves a native non-success stop reason
        // (for example `max_tokens`), and an unknown outcome stays visible as `unknown`.
        let stop_reason = Some(match outcome {
            Some(RunEndOutcome::Completed) => raw_stop_reason
                .clone()
                .filter(|reason| !p::is_plain_step_stop_reason(reason))
                .unwrap_or_else(|| "completed".to_owned()),
            Some(RunEndOutcome::Failed) => "failed".to_owned(),
            Some(RunEndOutcome::Interrupted) => "interrupted".to_owned(),
            None => "unknown".to_owned(),
        });
        // A `result` closes one native turn; the Session stays open for later follow-ups and
        // Resume, and its boundary is not reported per turn.
        if self.turn_open {
            self.turn_open = false;
            let mut boundary = with_parent(
                lifecycle_event(p::LifecycleScope::Turn, p::LifecyclePhase::End),
                None,
                "result",
                stop_reason.as_deref(),
                None,
                timestamp,
            );
            if let p::ActivityData::Lifecycle(data) = &mut boundary.data {
                data.stop_reason = stop_reason.clone();
                data.will_retry = bool_field(obj, "will_retry");
                data.aborted = bool_field(obj, "aborted");
            }
            out.push(boundary);
        }
        facts.end_outcome = outcome;
        if is_error {
            let detail = text
                .filter(|text| !text.is_empty())
                .or_else(|| raw_stop_reason.clone())
                .unwrap_or_else(|| "the Harness reported an error".to_owned());
            let mut event = error_event(detail);
            event.timestamp_ms = timestamp;
            out.push(event);
        }
    }

    /// Group repeated occurrences of one unfamiliar native type/subtype into one `unknown`
    /// item whose `count` grows, at the first occurrence's `seq`.
    fn unknown_event(
        &mut self,
        source_type: &str,
        subtype: Option<&str>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let scope = parent.unwrap_or("-");
        let key = format!("unknown:{scope}:{source_type}:{}", subtype.unwrap_or("-"));
        let count = self.unknown.entry(key.clone()).or_insert(0);
        *count += 1;
        let mut event =
            ActivityEvent::new(p::ActivityData::Unknown(p::UnknownData { count: *count }));
        event.key = Some(key);
        event.timestamp_ms = timestamp;
        event.source_type = Some(source_type.to_owned());
        event.source_subtype = subtype.map(str::to_owned);
        attach_parent(&mut event, parent);
        out.push(event);
    }

    /// A turn still open at handling end proves no terminal behavior for the final turn, so
    /// any earlier turn's outcome must not stand.
    pub(crate) fn finish(&mut self, facts: &mut RunFacts) {
        if self.turn_open {
            facts.end_outcome = None;
        }
    }
}

/// A batched background-task notification emits one empty `result` before the real
/// foreground result. It is not a native turn end for either settlement or Activity.
pub(super) fn is_empty_task_notification_result(obj: &Map<String, Value>) -> bool {
    obj.get("origin")
        .and_then(Value::as_object)
        .and_then(|origin| string_field(origin, "kind"))
        == Some("task-notification")
        && obj.get("num_turns").and_then(Value::as_u64) == Some(0)
}

/// The final-turn outcome from one `result` record.
///
/// `terminal_reason` distinguishes ordinary completion from a provider failure or an abort.
/// `is_error` is authoritative when the two disagree (a provider failure in 2.1.3xx still
/// reports `subtype: "success"`, and an error flag on a `completed` reason is contradictory).
/// A missing reason falls back to `is_error` for older CLIs that omit it; a reason this
/// adapter does not know is logged, becomes `failed` only when the native error flag is set,
/// and is otherwise left unknown rather than guessed.
fn classify_result(is_error: bool, terminal_reason: Option<&str>) -> Option<RunEndOutcome> {
    match terminal_reason {
        Some(reason) if reason.starts_with("aborted") => Some(RunEndOutcome::Interrupted),
        Some("api_error") => Some(RunEndOutcome::Failed),
        Some("completed") if is_error => Some(RunEndOutcome::Failed),
        Some("completed") => Some(RunEndOutcome::Completed),
        Some(reason) => {
            tracing::warn!(reason, "unrecognized Claude result terminal_reason");
            is_error.then_some(RunEndOutcome::Failed)
        }
        None if is_error => Some(RunEndOutcome::Failed),
        None => Some(RunEndOutcome::Completed),
    }
}

fn claude_timestamp(obj: &Map<String, Value>) -> Option<i64> {
    obj.get("timestamp")
        .and_then(crate::activity::time::time_value)
        .or_else(|| {
            obj.get("written_at")
                .and_then(crate::activity::time::time_value)
        })
}

fn content_blocks(obj: &Map<String, Value>) -> Option<Vec<Value>> {
    crate::activity::content_blocks(obj)
}

/// The parent tool ID of a nested/subagent event, when the source reports one.
fn nested_parent(obj: &Map<String, Value>) -> Option<String> {
    obj.get("parent_tool_use_id")
        .and_then(Value::as_str)
        .map(|id| format!("tool:{id}"))
}

fn source_bool(
    block: &Map<String, Value>,
    event: &Map<String, Value>,
    a: &str,
    b: &str,
) -> Option<bool> {
    bool_field(block, a)
        .or_else(|| bool_field(block, b))
        .or_else(|| bool_field(event, a))
        .or_else(|| bool_field(event, b))
}

fn tag(
    event: &mut ActivityEvent,
    source_type: &str,
    subtype: Option<&str>,
    source_id: Option<String>,
) {
    event.source_type = Some(source_type.to_owned());
    event.source_subtype = subtype.map(str::to_owned);
    event.source_id = source_id;
}

fn attach_parent(event: &mut ActivityEvent, parent: Option<&str>) {
    event.parent_key = parent.map(str::to_owned);
}

#[allow(clippy::too_many_arguments)]
fn with_parent(
    mut event: ActivityEvent,
    parent: Option<&str>,
    source_type: &str,
    subtype: Option<&str>,
    source_id: Option<String>,
    timestamp: Option<i64>,
) -> ActivityEvent {
    event.parent_key = parent.map(str::to_owned);
    event.source_type = Some(source_type.to_owned());
    event.source_subtype = subtype.map(str::to_owned);
    event.source_id = source_id;
    event.timestamp_ms = timestamp;
    event
}
