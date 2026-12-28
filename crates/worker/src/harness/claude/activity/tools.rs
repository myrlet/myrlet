use protocol::ToolCallData;
use serde_json::{Map, Value};

use super::{attach_parent, tag, ClaudeParser};
use crate::activity::{
    category, first_string, first_u64, input_value, string_field, text_content, tool_call_event,
    ActivityEvent, ActivityStatus,
};

/// A started tool retained until its result arrives, with the native start timestamp and
/// parent attribution so a completion keeps the logical item's original source facts.
pub(super) struct PendingTool {
    data: ToolCallData,
    timestamp_ms: Option<i64>,
    parent: Option<String>,
}

impl ClaudeParser {
    pub(super) fn start_tool(
        &mut self,
        id: &str,
        name: &str,
        input: Option<&Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
    ) -> ActivityEvent {
        let data = ToolCallData {
            status: ActivityStatus::Running,
            name: name.into(),
            category: Some(category::from_name(name)),
            input: input_value(input),
            output: None,
            truncated: None,
            original_bytes: None,
            duration_ms: None,
            is_error: None,
            progress: None,
        };
        self.tools.insert(
            id.to_owned(),
            PendingTool {
                data: data.clone(),
                timestamp_ms: timestamp,
                parent: parent.map(str::to_owned),
            },
        );
        let mut event = tool_call_event(Some(format!("tool:{id}")), data);
        event.timestamp_ms = timestamp;
        tag(&mut event, "tool_use", Some(name), Some(id.into()));
        attach_parent(&mut event, parent);
        event
    }

    pub(super) fn finish_tool(
        &mut self,
        block: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(id) = string_field(block, "tool_use_id") else {
            return;
        };
        let pending = self.tools.remove(id);
        let parent = parent
            .map(str::to_owned)
            .or_else(|| pending.as_ref().and_then(|pending| pending.parent.clone()));
        let started_ms = pending.as_ref().and_then(|pending| pending.timestamp_ms);
        let timestamp_ms = started_ms.or(timestamp);
        let mut data = pending.map(|pending| pending.data).unwrap_or_else(|| {
            let name =
                first_string(block, &["tool_name", "name"]).unwrap_or_else(|| "unknown".into());
            ToolCallData {
                status: ActivityStatus::Completed,
                category: Some(category::from_name(&name)),
                name,
                duration_ms: None,
                is_error: None,
                input: None,
                output: None,
                truncated: None,
                original_bytes: None,
                progress: None,
            }
        });
        data.status = ActivityStatus::Completed;
        data.output = block.get("content").and_then(text_content);
        data.truncated = None;
        data.original_bytes = None;
        data.is_error = block.get("is_error").and_then(Value::as_bool);
        if data.duration_ms.is_none() {
            data.duration_ms = crate::activity::elapsed_ms(started_ms, timestamp);
        }
        let mut event = tool_call_event(Some(format!("tool:{id}")), data);
        event.timestamp_ms = timestamp_ms;
        tag(&mut event, "user", Some("tool_result"), Some(id.into()));
        attach_parent(&mut event, parent.as_deref());
        out.push(event);
    }

    pub(super) fn push_progress(
        &mut self,
        obj: &Map<String, Value>,
        parent: Option<&str>,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(id) = string_field(obj, "tool_use_id") else {
            return;
        };
        let Some(pending) = self.tools.get_mut(id) else {
            return;
        };
        pending.data.progress = Some(
            first_u64(obj, &["elapsed_time_seconds", "elapsedSeconds"]).map_or_else(
                || "progress reported".into(),
                |seconds| format!("elapsed {seconds}s"),
            ),
        );
        if pending.timestamp_ms.is_none() {
            pending.timestamp_ms = timestamp;
        }
        let parent = parent.map(str::to_owned).or_else(|| pending.parent.clone());
        let data = pending.data.clone();
        let timestamp_ms = pending.timestamp_ms;
        let mut event = tool_call_event(Some(format!("tool:{id}")), data.clone());
        event.timestamp_ms = timestamp_ms;
        tag(
            &mut event,
            "tool_progress",
            Some(&data.name),
            Some(id.into()),
        );
        attach_parent(&mut event, parent.as_deref());
        out.push(event);
    }
}
