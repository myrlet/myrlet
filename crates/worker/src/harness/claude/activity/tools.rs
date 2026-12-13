use super::{attach_parent, tag, ClaudeParser};
use crate::activity::{
    first_string, first_u64, input_value, string_field, text_content, tool_call_event,
    ActivityEvent, ActivityStatus, Projected,
};
use protocol::ToolCallData;
use serde_json::{Map, Value};

impl ClaudeParser {
    pub(super) fn start_tool(
        &mut self,
        id: &str,
        name: &str,
        input: Option<&Value>,
        parent: Option<&str>,
    ) -> ActivityEvent {
        let data = ToolCallData {
            status: ActivityStatus::Running,
            name: name.into(),
            input: input_value(input),
            output: None,
            duration_ms: None,
            is_error: None,
            progress: None,
        };
        self.tools.insert(id.to_owned(), data.clone());
        let mut event = tool_call_event(Some(format!("tool:{id}")), data);
        tag(&mut event, "tool_use", Some(name), Some(id.into()));
        attach_parent(&mut event, parent);
        event
    }
    pub(super) fn finish_tool(&mut self, block: &Map<String, Value>, out: &mut Vec<Projected>) {
        let Some(id) = string_field(block, "tool_use_id") else {
            return;
        };
        let mut data = self.tools.remove(id).unwrap_or_else(|| ToolCallData {
            status: ActivityStatus::Completed,
            name: first_string(block, &["tool_name", "name"]).unwrap_or_else(|| "unknown".into()),
            duration_ms: None,
            is_error: None,
            input: None,
            output: None,
            progress: None,
        });
        data.status = ActivityStatus::Completed;
        data.output = block.get("content").and_then(text_content);
        data.is_error = block.get("is_error").and_then(Value::as_bool);
        let mut event = tool_call_event(Some(format!("tool:{id}")), data);
        tag(&mut event, "user", Some("tool_result"), Some(id.into()));
        out.push(Projected::Item(event));
    }
    pub(super) fn push_progress(&mut self, obj: &Map<String, Value>, out: &mut Vec<Projected>) {
        let Some(id) = string_field(obj, "tool_use_id") else {
            return;
        };
        let Some(data) = self.tools.get_mut(id) else {
            return;
        };
        data.progress = Some(
            first_u64(obj, &["elapsed_time_seconds", "elapsedSeconds"]).map_or_else(
                || "progress reported".into(),
                |seconds| format!("elapsed {seconds}s"),
            ),
        );
        let mut event = tool_call_event(Some(format!("tool:{id}")), data.clone());
        tag(
            &mut event,
            "tool_progress",
            Some(&data.name),
            Some(id.into()),
        );
        out.push(Projected::Item(event));
    }
}
