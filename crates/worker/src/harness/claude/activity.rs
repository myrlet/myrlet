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
//! `system/session_state_changed` and `system/vcs_state_changed` are connection/repository
//! metadata notices: none produce Activity and none are counted as `unknown`. Replayed `user`
//! records (`--replay-user-messages`) echo what the Worker sent: the first is the startup
//! prompt, which is excluded from Activity, while later ones are genuine input and each becomes
//! one `user` message.
//!
//! Only top-level and previously unseen nested events are projected. Non-redacted `thinking`
//! text is bounded Activity data; signatures, redacted/encrypted blocks, file contents and
//! stream deltas stay only in the raw archive.
//!
//! The parser is split by native record family: [`system`], [`messages`], [`result`], and the
//! background-task and tool correlation state in [`background`] and [`tools`].

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::activity::{bool_field, record_unknown, string_field, ActivityEvent, RunFacts};

mod background;
mod messages;
mod result;
mod system;
mod tools;
pub(crate) use result::is_empty_task_notification_result;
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
    "vcs_state_changed",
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
            Some("tool_progress") => self.push_progress(obj, parent.as_deref(), timestamp, out),
            Some("result") => self.push_result(obj, facts, timestamp, out),
            Some(kind) if IGNORED_TYPES.contains(&kind) => {}
            Some(kind) => {
                let subtype = string_field(obj, "subtype");
                self.unknown_event(kind, subtype, parent.as_deref(), timestamp, out);
            }
            None => {}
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
        let mut event = record_unknown(&mut self.unknown, key, source_type, subtype);
        event.timestamp_ms = timestamp;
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

fn claude_timestamp(obj: &Map<String, Value>) -> Option<i64> {
    obj.get("timestamp")
        .and_then(crate::activity::time::time_value)
        .or_else(|| {
            obj.get("written_at")
                .and_then(crate::activity::time::time_value)
        })
}

/// The parent tool ID of a nested/subagent event, when the source reports one.
fn nested_parent(obj: &Map<String, Value>) -> Option<String> {
    string_field(obj, "parent_tool_use_id")
        .filter(|id| !id.is_empty())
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn nested_tool_progress_and_completion_keep_their_parent_key() {
        let mut parser = ClaudeParser::new();
        let mut facts = RunFacts::default();
        let mut out = Vec::new();

        let start = json!({
            "type": "assistant",
            "uuid": "a1",
            "parent_tool_use_id": "toolu_parent",
            "message": {"content": [{
                "type": "tool_use", "id": "toolu_child", "name": "Read",
                "input": {"file_path": "/tmp/x"}
            }]}
        });
        parser.push(&start, &mut facts, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].parent_key.as_deref(), Some("tool:toolu_parent"));

        out.clear();
        let progress = json!({
            "type": "tool_progress",
            "tool_use_id": "toolu_child",
            "elapsed_time_seconds": 2
        });
        parser.push(&progress, &mut facts, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].source_type.as_deref(), Some("tool_progress"));
        assert_eq!(out[0].source_subtype.as_deref(), Some("Read"));
        assert_eq!(out[0].source_id.as_deref(), Some("toolu_child"));
        assert!(matches!(
            &out[0].data,
            protocol::ActivityData::ToolCall(data)
                if data.input == Some(json!({"file_path": "/tmp/x"}))
                    && data.progress.as_deref() == Some("elapsed 2s")
        ));
        assert_eq!(
            out[0].parent_key.as_deref(),
            Some("tool:toolu_parent"),
            "progress inherits the pending tool's parent when the record omits it"
        );

        out.clear();
        let result = json!({
            "type": "user",
            "uuid": "u1",
            "parent_tool_use_id": "toolu_parent",
            "message": {"content": [{
                "type": "tool_result", "tool_use_id": "toolu_child",
                "content": "ok", "is_error": false
            }]}
        });
        parser.push(&result, &mut facts, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out[0].parent_key.as_deref(),
            Some("tool:toolu_parent"),
            "a nested tool result keeps its parent attribution"
        );
    }

    #[test]
    fn empty_parent_tool_use_id_is_not_a_parent_key() {
        let obj = json!({"parent_tool_use_id": ""});
        assert_eq!(nested_parent(obj.as_object().unwrap()), None);
    }
}
